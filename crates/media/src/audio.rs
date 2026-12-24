//! Reads audio files by running FFprobe and FFmpeg as separate, constrained processes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::text::{self, clean, split_people};
use crate::{BookTags, MediaError, SeriesTag, cover};

/// Only plain audio containers. Playlist-style demuxers could open other files.
const DEMUXERS: &str = "mov,mp3,flac,ogg,wav,aac";
const TIMEOUT: Duration = Duration::from_secs(60);
/// Far more than a segment of seconds comes to.
const MAX_SEGMENT: u64 = 8 * 1024 * 1024;
const MAX_PROBE_OUTPUT: u64 = 16 * 1024 * 1024;

/// Where FFprobe and FFmpeg find a file.
#[derive(Debug, Clone, Copy)]
pub enum Input<'a> {
    File(&'a Path),
    /// An address on this machine that serves it, with byte ranges.
    Http(&'a str),
}

impl<'a> From<&'a Path> for Input<'a> {
    fn from(path: &'a Path) -> Self {
        Self::File(path)
    }
}

impl<'a> From<&'a PathBuf> for Input<'a> {
    fn from(path: &'a PathBuf) -> Self {
        Self::File(path)
    }
}

impl Input<'_> {
    /// Adds what comes last on the command line before the output, allowing only the protocol
    /// this input needs.
    fn add_to(self, command: &mut Command) {
        match self {
            Self::File(path) => {
                command
                    .args(["-protocol_whitelist", "file,pipe", "-format_whitelist", DEMUXERS, "-i"])
                    .arg(path);
            }
            Self::Http(url) => {
                // A proxy set for the server must not be asked for an address on this machine.
                command.env_remove("http_proxy");
                command.args(["-protocol_whitelist", "http,tcp", "-format_whitelist", DEMUXERS, "-i", url]);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioTools {
    pub ffprobe: String,
    pub ffmpeg: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start_ms: i64,
    pub end_ms: i64,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AudioInfo {
    pub duration_ms: i64,
    pub bitrate: Option<i64>,
    pub codec: String,
    pub channels: Option<i64>,
    pub sample_rate: Option<i64>,
    pub chapters: Vec<Chapter>,
    pub has_cover: bool,
    pub tags: AudioTags,
}

#[derive(Debug, Clone, Default)]
pub struct AudioTags {
    /// The track's own title, which for a multi-file book names a chapter.
    pub track_title: Option<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub book: BookTags,
}

impl AudioTools {
    pub async fn available(&self) -> bool {
        Command::new(&self.ffprobe)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .is_ok_and(|s| s.success())
    }

    pub async fn probe(&self, input: impl Into<Input<'_>>) -> Result<AudioInfo, MediaError> {
        let mut command = Command::new(&self.ffprobe);
        command.args(["-v", "error"]).args([
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
        ]);
        input.into().add_to(&mut command);
        let output = run(command, "ffprobe", MAX_PROBE_OUTPUT).await?;
        parse_probe(&output)
    }

    /// Starts converting the first audio stream to MP3, from a point in it, on its standard
    /// output. Dropping the child stops it.
    pub fn convert(&self, path: &Path, start_ms: i64) -> std::io::Result<Child> {
        Command::new(&self.ffmpeg)
            .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file,pipe"])
            .args(["-format_whitelist", DEMUXERS])
            .args(["-ss", &format!("{}.{:03}", start_ms / 1000, start_ms % 1000), "-i"])
            .arg(path)
            .args(["-map", "0:a:0", "-map_metadata", "-1", "-c:a", "libmp3lame", "-b:a", "96k"])
            // No header frame or tag: a length can't be known for a pipe, and with neither, nothing
            // at all comes out from a point past the end.
            .args(["-write_xing", "0", "-id3v2_version", "0", "-f", "mp3", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
    }

    /// Converts one stretch of the first audio stream to MP3 in an MPEG-TS wrapper, stamped
    /// as beginning `at_ms` into a longer recording.
    pub async fn segment(
        &self,
        path: &Path,
        start_ms: i64,
        length_ms: i64,
        at_ms: i64,
    ) -> Result<Vec<u8>, MediaError> {
        let time = |ms: i64| format!("{}.{:03}", ms.max(0) / 1000, ms.max(0) % 1000);
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file,pipe"])
            .args(["-format_whitelist", DEMUXERS])
            .args(["-ss", &time(start_ms), "-t", &time(length_ms), "-i"])
            .arg(path)
            .args(["-map", "0:a:0", "-map_metadata", "-1", "-c:a", "libmp3lame", "-b:a", "96k"])
            .args(["-muxdelay", "0", "-muxpreload", "0", "-output_ts_offset", &time(at_ms)])
            .args(["-f", "mpegts", "pipe:1"]);
        run(command, "ffmpeg", MAX_SEGMENT).await
    }

    /// Returns the embedded artwork exactly as stored in the file.
    pub async fn extract_cover(&self, input: impl Into<Input<'_>>) -> Result<Vec<u8>, MediaError> {
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-v", "error", "-nostdin"]);
        input.into().add_to(&mut command);
        command.args(["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "pipe:1"]);
        run(command, "ffmpeg", cover::MAX_SOURCE_BYTES).await
    }
}

async fn run(mut command: Command, name: &'static str, limit: u64) -> Result<Vec<u8>, MediaError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| MediaError::ToolUnavailable(name))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(MediaError::ToolUnavailable(name));
    };
    let work = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdout = stdout.take(limit + 1);
        let mut stderr_head = stderr.take(4096);
        // Drain both pipes together, or a chatty stderr would block the child.
        tokio::try_join!(stdout.read_to_end(&mut out), async {
            let n = stderr_head.read_to_end(&mut err).await?;
            tokio::io::copy(&mut stderr_head.into_inner(), &mut tokio::io::sink()).await?;
            Ok(n)
        })?;
        if out.len() as u64 > limit {
            return Err(MediaError::Corrupt("the file contains too much metadata".into()));
        }
        let status = child.wait().await?;
        if !status.success() {
            let reason = String::from_utf8_lossy(&err);
            // The last line names the cause; earlier ones may repeat the full path.
            let reason = reason.lines().last().and_then(|l| l.rsplit(": ").next()).unwrap_or("");
            return Err(MediaError::Corrupt(clean(reason).unwrap_or_else(|| "unknown error".into())));
        }
        Ok(out)
    };
    tokio::time::timeout(TIMEOUT, work).await.map_err(|_| MediaError::Timeout)?
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    chapters: Vec<ProbeChapter>,
    format: Format,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    channels: Option<i64>,
    sample_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    disposition: HashMap<String, i64>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct ProbeChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Format {
    duration: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

fn millis(seconds: Option<&String>) -> Option<i64> {
    let seconds: f64 = seconds?.parse().ok()?;
    // About 11 years; anything longer is a broken header.
    (seconds.is_finite() && (0.0..3.6e8).contains(&seconds)).then(|| (seconds * 1000.0).round() as i64)
}

fn parse_probe(json: &[u8]) -> Result<AudioInfo, MediaError> {
    let probe: Probe = serde_json::from_slice(json).map_err(|e| MediaError::Corrupt(e.to_string()))?;
    let audio = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .ok_or_else(|| MediaError::Corrupt("the file has no audio".into()))?;
    let duration_ms = millis(probe.format.duration.as_ref())
        .or_else(|| millis(audio.duration.as_ref()))
        .filter(|d| *d > 0)
        .ok_or_else(|| MediaError::Corrupt("the file has no duration".into()))?;

    let chapters = probe
        .chapters
        .iter()
        .filter_map(|c| {
            let start_ms = millis(c.start_time.as_ref())?;
            let end_ms = millis(c.end_time.as_ref())?.min(duration_ms);
            let title = lower_keys(&c.tags).get("title").and_then(|t| clean(t));
            (end_ms > start_ms).then_some(Chapter { start_ms, end_ms, title })
        })
        .collect();

    // Ogg keeps tags on the stream; the other formats keep them on the container.
    let mut tags = lower_keys(&audio.tags);
    tags.extend(lower_keys(&probe.format.tags));

    Ok(AudioInfo {
        duration_ms,
        bitrate: probe.format.bit_rate.as_deref().and_then(|b| b.parse().ok()),
        codec: audio.codec_name.clone().unwrap_or_default(),
        channels: audio.channels,
        sample_rate: audio.sample_rate.as_deref().and_then(|r| r.parse().ok()),
        chapters,
        has_cover: probe.streams.iter().any(|s| {
            s.codec_type.as_deref() == Some("video")
                && s.disposition.get("attached_pic").copied().unwrap_or(0) == 1
        }),
        tags: read_tags(&tags),
    })
}

fn lower_keys(tags: &HashMap<String, String>) -> HashMap<String, String> {
    tags.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect()
}

fn read_tags(tags: &HashMap<String, String>) -> AudioTags {
    let get = |keys: &[&str]| keys.iter().find_map(|k| tags.get(*k).and_then(|v| clean(v)));
    let people = |keys: &[&str]| get(keys).map(|v| split_people(&v)).unwrap_or_default();
    // "3" or "3/12"
    let number = |keys: &[&str]| get(keys)?.split('/').next()?.trim().parse().ok();

    let track_title = get(&["title"]);
    let long_text = ["description", "synopsis", "comment", "desc"]
        .iter()
        .find_map(|k| tags.get(*k).and_then(|v| text::html_to_text(v)));
    let series = get(&["series", "mvnm", "movementname", "show"]).map(|name| SeriesTag {
        name,
        sequence: get(&["series-part", "series_part", "mvin", "movement", "episode_id"]),
    });
    AudioTags {
        track: number(&["track", "tracknumber"]),
        disc: number(&["disc", "discnumber"]),
        book: BookTags {
            title: get(&["album"]),
            subtitle: get(&["subtitle", "tit3"]),
            authors: people(&["author", "album_artist", "albumartist", "artist"]),
            narrators: people(&["narrator", "narratedby", "composer"]),
            series,
            description: long_text,
            publisher: get(&["publisher", "label"]),
            published_year: get(&["date", "year", "originaldate"]).and_then(|d| text::year(&d)),
            language: get(&["language", "lang"]).filter(|l| crate::is_language(l)),
            isbn: get(&["isbn"]).and_then(|v| text::isbn(&v)),
            asin: get(&["asin", "audible_asin"]).and_then(|v| text::asin(&v)),
            genres: get(&["genre"])
                .map(|g| g.split([';', '/', ',']).filter_map(clean).collect())
                .unwrap_or_default(),
        },
        track_title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_tagged_book() {
        let json = br#"{
          "streams":[
            {"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"44100"},
            {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}}],
          "chapters":[
            {"start_time":"0.000000","end_time":"10.5","tags":{"title":"One"}},
            {"start_time":"10.5","end_time":"99.0","tags":{}},
            {"start_time":"30","end_time":"30"}],
          "format":{"duration":"20.0","bit_rate":"64000","tags":{
            "ALBUM":"Dune","title":"Dune (Unabridged)","artist":"Frank Herbert",
            "composer":"Scott Brick; Simon Vance","date":"2007-01-01","track":"1/2",
            "series":"Dune","series-part":"1","genre":"Science Fiction/Classic"}}}"#;
        let info = parse_probe(json).unwrap();
        assert_eq!(info.duration_ms, 20_000);
        assert!(info.has_cover);
        assert_eq!(info.chapters.len(), 2);
        assert_eq!(info.chapters[1].end_ms, 20_000, "clamped to the file");
        assert_eq!(info.tags.track, Some(1));
        let book = info.tags.book;
        assert_eq!(book.title.as_deref(), Some("Dune"));
        assert_eq!(book.narrators, ["Scott Brick", "Simon Vance"]);
        assert_eq!(book.published_year, Some(2007));
        assert_eq!(book.genres, ["Science Fiction", "Classic"]);
        assert_eq!(book.series.unwrap().sequence.as_deref(), Some("1"));
    }

    #[test]
    fn an_undetermined_language_is_no_language() {
        let with = |code: &str| {
            let json = format!(
                r#"{{"streams":[{{"codec_type":"audio"}}],"format":{{"duration":"3","tags":{{"language":"{code}"}}}}}}"#
            );
            parse_probe(json.as_bytes()).unwrap().tags.book.language
        };
        assert_eq!(with("und"), None);
        assert_eq!(with("eng").as_deref(), Some("eng"));
    }

    #[test]
    fn rejects_files_without_audio_or_duration() {
        assert!(parse_probe(br#"{"format":{"duration":"3"}}"#).is_err());
        let endless = br#"{"streams":[{"codec_type":"audio"}],"format":{"duration":"nan"}}"#;
        assert!(parse_probe(endless).is_err());
    }

    #[tokio::test]
    async fn a_missing_tool_is_reported_as_such() {
        let tools = AudioTools { ffprobe: "no-such-ffprobe".into(), ffmpeg: "no-such-ffmpeg".into() };
        assert!(!tools.available().await);
        let result = tools.probe(Path::new("x.mp3")).await;
        assert!(matches!(result, Err(MediaError::ToolUnavailable("ffprobe"))));
    }
}
