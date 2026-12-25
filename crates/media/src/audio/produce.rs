//! Makes new audio files. Every original is decoded or copied by a tool that can reach only
//! that file; see docs/decisions/0042-audiobook-tools.md.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::{AudioTools, DEMUXERS, LONG, MAX_ALLOC, Source, ran_out};
use crate::MediaError;
use crate::launcher::{Limits, NOT_STARTED, Reach, ToolChild};
use crate::text::clean;

/// Everything is decoded to this before it is encoded again.
pub const SAMPLE_RATE: u32 = 44_100;
/// Signed 16-bit.
pub const BYTES_PER_SAMPLE: u32 = 2;
/// Loudness for speech, with headroom for the lossy encoder.
const LOUDNESS: &str = "loudnorm=I=-18:TP=-2:LRA=11,aresample=44100";
/// Longer than any one file takes to check or to copy.
const WHOLE_FILE: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy)]
pub struct Encode {
    /// 1 or 2.
    pub channels: u8,
    pub bitrate_kbps: u32,
    pub normalise: bool,
    /// How long the whole book is, which the encoder's time limit grows with.
    pub length_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// MP4 with chapters and a cover, as `.m4b` and `.m4a` are.
    Mp4,
    Mp3,
    Flac,
    /// Vorbis or Opus. Takes no cover.
    Ogg,
    /// Takes tags only.
    Wav,
}

impl Container {
    fn muxer(self) -> &'static str {
        match self {
            Self::Mp4 => "ipod",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
            Self::Wav => "wav",
        }
    }

    pub fn takes_cover(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mp3 | Self::Flac)
    }
}

/// One file put together from audio that is copied, not encoded again.
#[derive(Debug)]
pub struct Mux<'a> {
    pub audio: &'a Path,
    /// Made with [`metadata_chapters`]. Without it the audio's own chapters are kept.
    pub chapters: Option<&'a Path>,
    /// A JPEG of the server's own making.
    pub cover: Option<&'a Path>,
    /// Tags to set. Those the audio already has and that are not named here stay.
    pub tags: &'a [(&'a str, String)],
    pub container: Container,
    /// Must exist already, and is written over.
    pub out: &'a Path,
    pub most_bytes: u64,
}

/// Chapters in the text form FFmpeg reads them in.
pub fn metadata_chapters<'a>(chapters: impl IntoIterator<Item = (i64, i64, &'a str)>) -> String {
    let mut out = String::from(";FFMETADATA1\n");
    for (start, end, title) in chapters {
        out.push_str(&format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={end}\ntitle="));
        for c in title.chars() {
            match c {
                '=' | ';' | '#' | '\\' => out.extend(['\\', c]),
                // A title is one line.
                '\n' | '\r' | '\0' => out.push(' '),
                c => out.push(c),
            }
        }
        out.push('\n');
    }
    out
}

fn full(path: &Path) -> io::Result<std::path::PathBuf> {
    std::path::absolute(path)
}

fn named(path: &Path) -> std::ffi::OsString {
    let mut name = std::ffi::OsString::from("file:");
    name.push(path);
    name
}

impl AudioTools {
    /// Decodes the first audio stream of a file to raw PCM on standard output.
    pub fn decode(&self, path: &Path, channels: u8) -> io::Result<ToolChild> {
        let source = Source::new(path.into())?;
        let mut command = self.command(&self.ffmpeg, &source, LONG)?;
        command.args(["-nostdin", "-filter_threads", "1"]);
        source.add_to(&mut command);
        command
            .args(["-map", "0:a:0", "-ac", &channels.to_string(), "-ar", &SAMPLE_RATE.to_string()])
            .args(["-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ToolChild::spawn(command)
    }

    /// Encodes raw PCM from standard input to AAC on standard output. It can open no file.
    pub fn encode(&self, settings: Encode) -> io::Result<ToolChild> {
        // One process encodes the whole book, well over five times faster than it plays.
        let limits = Limits { cpu_seconds: LONG.cpu_seconds.max(settings.length_ms / 5000), ..LONG };
        let mut command = self.launcher.command(&self.ffmpeg, Reach::Nothing, limits)?;
        command.args(["-v", "error", "-max_alloc", MAX_ALLOC, "-filter_threads", "1"]);
        command.args(["-f", "s16le", "-ar", &SAMPLE_RATE.to_string()]);
        command.args(["-ac", &settings.channels.to_string(), "-protocol_whitelist", "pipe", "-i", "pipe:0"]);
        if settings.normalise {
            command.args(["-af", LOUDNESS]);
        }
        command
            .args(["-c:a", "aac", "-b:a", &format!("{}k", settings.bitrate_kbps), "-f", "adts", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        ToolChild::spawn(command)
    }

    /// Writes one new file from audio, chapters, a cover and tags.
    pub async fn mux(&self, job: &Mux<'_>) -> Result<(), MediaError> {
        let unavailable = |_| MediaError::ToolUnavailable("ffmpeg");
        let audio = full(job.audio)?;
        let out = full(job.out)?;
        let chapters = job.chapters.map(full).transpose()?;
        let cover = job.cover.filter(|_| job.container.takes_cover()).map(full).transpose()?;
        let mut read: Vec<&Path> = vec![&audio];
        read.extend(chapters.as_deref());
        read.extend(cover.as_deref());
        let reach = Reach::Write { read: &read, write: &out, most: job.most_bytes };
        let mut command: Command = self.launcher.command(&self.ffmpeg, reach, LONG).map_err(unavailable)?;
        command.args(["-v", "error", "-max_alloc", MAX_ALLOC, "-nostdin", "-y", "-filter_threads", "1"]);

        let input = |command: &mut Command, demuxers: &str, format: Option<&str>, path: &Path| {
            command.args(["-threads", "1", "-protocol_whitelist", "file", "-format_whitelist", demuxers]);
            if let Some(format) = format {
                command.args(["-f", format]);
            }
            command.arg("-i").arg(named(path));
        };
        input(&mut command, DEMUXERS, None, &audio);
        let mut next = 1;
        let chapter_input = chapters.as_deref().map(|path| {
            input(&mut command, "ffmetadata", Some("ffmetadata"), path);
            next += 1;
            next - 1
        });
        let cover_input = cover.as_deref().map(|path| {
            input(&mut command, "jpeg_pipe", Some("jpeg_pipe"), path);
            next
        });

        command.args(["-map", "0:a:0", "-map_metadata", "0"]);
        match cover_input {
            Some(index) => {
                command.args(["-map", &format!("{index}:v:0"), "-disposition:v:0", "attached_pic"]);
                command.args([
                    "-metadata:s:v",
                    "title=Album cover",
                    "-metadata:s:v",
                    "comment=Cover (front)",
                ]);
            }
            // With none of its own to give, the file's picture stays.
            None if job.container.takes_cover() => {
                command.args(["-map", "0:v?", "-disposition:v", "attached_pic"]);
            }
            None => {}
        }
        command.args(["-c", "copy"]);
        match chapter_input {
            Some(index) => command.args(["-map_chapters", &index.to_string()]),
            None => command.args(["-map_chapters", "0"]),
        };
        // Ogg keeps its tags on the audio stream, and the others on the file.
        let flag = if job.container == Container::Ogg { "-metadata:s:a:0" } else { "-metadata" };
        for (name, value) in job.tags {
            command.args([flag, &format!("{name}={}", value.replace('\0', ""))]);
        }
        if job.container == Container::Mp3 {
            command.args(["-id3v2_version", "3"]);
        }
        command.args(["-f", job.container.muxer()]).arg(named(&out));
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        finish(command, WHOLE_FILE).await
    }

    /// Decodes a whole file and fails on the first damaged part.
    pub async fn check(&self, path: &Path) -> Result<(), MediaError> {
        let unavailable = |_| MediaError::ToolUnavailable("ffmpeg");
        let source = Source::new(path.into())?;
        let mut command = self.command(&self.ffmpeg, &source, LONG).map_err(unavailable)?;
        command.args(["-nostdin", "-xerror", "-err_detect", "explode", "-filter_threads", "1"]);
        source.add_to(&mut command);
        command.args(["-map", "0:a:0", "-f", "null", "-"]).stdout(Stdio::null()).stderr(Stdio::piped());
        finish(command, WHOLE_FILE).await
    }
}

/// Waits for a tool that writes nothing to us but what went wrong.
async fn finish(command: Command, within: Duration) -> Result<(), MediaError> {
    let mut child = ToolChild::spawn(command).map_err(|_| MediaError::ToolUnavailable("ffmpeg"))?;
    let stderr = child.stderr.take();
    let work = async {
        let said = async {
            let mut said = Vec::new();
            if let Some(stderr) = stderr {
                let mut head = stderr.take(4096);
                head.read_to_end(&mut said).await?;
                tokio::io::copy(&mut head.into_inner(), &mut tokio::io::sink()).await?;
            }
            Ok::<_, io::Error>(said)
        };
        let (said, status) = tokio::try_join!(said, child.wait())?;
        if status.code() == Some(NOT_STARTED) {
            return Err(MediaError::ToolUnavailable("ffmpeg"));
        }
        if ran_out(status) {
            return Err(MediaError::Timeout);
        }
        if status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&said);
        // The last line names the cause; only its end, so that no path is repeated.
        let reason = said.lines().last().and_then(|l| l.rsplit(": ").next()).unwrap_or("");
        Err(MediaError::Corrupt(clean(reason).unwrap_or_else(|| "unknown error".into())))
    };
    tokio::time::timeout(within, work).await.map_err(|_| MediaError::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_titles_cannot_add_lines_or_keys() {
        let text = metadata_chapters([(0, 5, "a=b;c#d\\e\n[CHAPTER]\nSTART=9")]);
        assert_eq!(
            text,
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=5\ntitle=a\\=b\\;c\\#d\\\\e [CHAPTER] START\\=9\n"
        );
    }
}
