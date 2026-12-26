//! Reads audio files by running FFprobe and FFmpeg as separate, constrained processes.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::launcher::{Launcher, Limits, NOT_STARTED, Reach, ToolChild, ToolCommand};
use crate::text::{self, clean, split_people};
use crate::{BookTags, MediaError, SeriesTag, cover};

mod produce;
pub use produce::{BYTES_PER_SAMPLE, Container, Encode, Loudness, Mux, SAMPLE_RATE, metadata_chapters};

/// Only plain audio containers. Playlist-style demuxers could open other files.
const DEMUXERS: &str = "mov,mp3,flac,ogg,wav,aac,asf";
const TIMEOUT: Duration = Duration::from_secs(60);
/// Far more than a segment of seconds comes to.
const MAX_SEGMENT: u64 = 8 * 1024 * 1024;
const MAX_PROBE_OUTPUT: u64 = 16 * 1024 * 1024;
/// The most one allocation inside a tool may be, which holds on every platform.
const MAX_ALLOC: &str = "268435456";
/// Far more address space than FFmpeg and its libraries need.
const MEMORY: u64 = 2 * 1024 * 1024 * 1024;
/// For reading a file or making a segment, which the timeout ends anyway.
const BRIEF: Limits = Limits { memory: MEMORY, cpu_seconds: 120 };
/// For converting a whole book, which takes minutes of CPU time at most.
const LONG: Limits = Limits { memory: MEMORY, cpu_seconds: 3600 };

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

/// An input made safe to name: a full path, or a port on the loopback address.
enum Source {
    File(PathBuf),
    Http(String, u16),
}

impl Source {
    fn new(input: Input<'_>) -> io::Result<Self> {
        match input {
            // The tool stands in a folder of its own, so a path must not depend on ours.
            Input::File(path) => Ok(Self::File(std::path::absolute(path)?)),
            Input::Http(url) => url
                .strip_prefix("http://127.0.0.1:")
                .and_then(|rest| rest.split('/').next()?.parse().ok())
                .map(|port| Self::Http(url.to_owned(), port))
                .ok_or_else(|| io::Error::other("only addresses on this machine are read")),
        }
    }

    fn reach(&self) -> Reach<'_> {
        match self {
            Self::File(path) => Reach::File(path),
            Self::Http(_, port) => Reach::Loopback(*port),
        }
    }

    /// Adds what comes last on the command line before the output, allowing only the protocol
    /// this input needs and only the demuxers for plain audio.
    fn add_to(&self, command: &mut Command) {
        let (protocols, name) = match self {
            // Said outright, so that nothing in the path is taken for another protocol.
            Self::File(path) => {
                let mut name = OsString::from("file:");
                name.push(path);
                ("file", name)
            }
            Self::Http(url, _) => ("http,tcp", OsString::from(url)),
        };
        command.args(["-threads", "1", "-protocol_whitelist", protocols]);
        command.args(["-format_whitelist", DEMUXERS, "-i"]).arg(name);
    }
}

/// The bit rate, in bits a second, that audio is converted to.
pub const CONVERTED_BITRATE: u32 = 96_000;
const CONVERTED_BITRATE_ARG: &str = "96000";

#[derive(Debug, Clone)]
pub struct AudioTools {
    pub ffprobe: String,
    pub ffmpeg: String,
    pub launcher: Launcher,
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
        let Ok(mut command) = self.launcher.command(&self.ffprobe, Reach::Nothing, BRIEF) else {
            return false;
        };
        command.arg("-version").stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(mut child) = ToolChild::spawn(command) else { return false };
        tokio::time::timeout(TIMEOUT, child.wait())
            .await
            .is_ok_and(|status| status.is_ok_and(|s| s.success()))
    }

    /// A tool that may get at `source` and nothing else, with the options every call shares.
    fn command(&self, tool: &str, source: &Source, limits: Limits) -> io::Result<ToolCommand> {
        let mut command = self.launcher.command(tool, source.reach(), limits)?;
        command.args(["-v", "error", "-max_alloc", MAX_ALLOC]);
        Ok(command)
    }

    pub async fn probe(&self, input: impl Into<Input<'_>>) -> Result<AudioInfo, MediaError> {
        let unavailable = |_| MediaError::ToolUnavailable("ffprobe");
        let source = Source::new(input.into())?;
        let mut command = self.command(&self.ffprobe, &source, BRIEF).map_err(unavailable)?;
        command.args(["-print_format", "json", "-show_format", "-show_streams", "-show_chapters"]);
        source.add_to(&mut command);
        let output = run(command, "ffprobe", MAX_PROBE_OUTPUT, TIMEOUT).await?;
        parse_probe(&output)
    }

    /// Starts converting the first audio stream to MP3, from a point in it, on its standard
    /// output. Dropping the child stops it.
    pub fn convert<'a>(&self, input: impl Into<Input<'a>>, start_ms: i64) -> io::Result<ToolChild> {
        let source = Source::new(input.into())?;
        let mut command = self.command(&self.ffmpeg, &source, LONG)?;
        command.args(["-nostdin", "-filter_threads", "1", "-ss", &seconds(start_ms)]);
        source.add_to(&mut command);
        command
            .args([
                "-map",
                "0:a:0",
                "-map_metadata",
                "-1",
                "-c:a",
                "libmp3lame",
                "-b:a",
                CONVERTED_BITRATE_ARG,
            ])
            // No header frame or tag: a length can't be known for a pipe, and with neither, nothing
            // at all comes out from a point past the end.
            .args(["-write_xing", "0", "-id3v2_version", "0", "-f", "mp3", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        ToolChild::spawn(command)
    }

    /// Converts one stretch of the first audio stream to MP3 in an MPEG-TS wrapper, stamped
    /// as beginning `at_ms` into a longer recording.
    pub async fn segment(
        &self,
        input: impl Into<Input<'_>>,
        start_ms: i64,
        length_ms: i64,
        at_ms: i64,
    ) -> Result<Vec<u8>, MediaError> {
        let unavailable = |_| MediaError::ToolUnavailable("ffmpeg");
        let source = Source::new(input.into())?;
        let mut command = self.command(&self.ffmpeg, &source, BRIEF).map_err(unavailable)?;
        command.args(["-nostdin", "-filter_threads", "1"]);
        command.args(["-ss", &seconds(start_ms), "-t", &seconds(length_ms)]);
        source.add_to(&mut command);
        command
            .args([
                "-map",
                "0:a:0",
                "-map_metadata",
                "-1",
                "-c:a",
                "libmp3lame",
                "-b:a",
                CONVERTED_BITRATE_ARG,
            ])
            .args(["-muxdelay", "0", "-muxpreload", "0", "-output_ts_offset", &seconds(at_ms)])
            .args(["-f", "mpegts", "pipe:1"]);
        run(command, "ffmpeg", MAX_SEGMENT, TIMEOUT).await
    }

    /// Returns the embedded artwork exactly as stored in the file.
    pub async fn extract_cover(&self, input: impl Into<Input<'_>>) -> Result<Vec<u8>, MediaError> {
        let unavailable = |_| MediaError::ToolUnavailable("ffmpeg");
        let source = Source::new(input.into())?;
        let mut command = self.command(&self.ffmpeg, &source, BRIEF).map_err(unavailable)?;
        command.arg("-nostdin");
        source.add_to(&mut command);
        command.args(["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "pipe:1"]);
        run(command, "ffmpeg", cover::MAX_SOURCE_BYTES, TIMEOUT).await
    }
}

fn seconds(ms: i64) -> String {
    format!("{}.{:03}", ms.max(0) / 1000, ms.max(0) % 1000)
}

/// Stopped for using too much, which may say more about a busy machine than about the file.
fn ran_out(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        // SIGKILL and SIGXCPU.
        matches!(status.signal(), Some(9 | 24))
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        false
    }
}

async fn run(
    mut command: ToolCommand,
    name: &'static str,
    limit: u64,
    timeout: Duration,
) -> Result<Vec<u8>, MediaError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = ToolChild::spawn(command).map_err(|_| MediaError::ToolUnavailable(name))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(MediaError::ToolUnavailable(name));
    };
    let work = async {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdout = stdout.take(limit + 1);
        let mut stderr_head = stderr.take(4096);
        // Drain both pipes together, or a chatty stderr would block the child.
        tokio::try_join!(
            async {
                stdout.read_to_end(&mut out).await?;
                // Given up at once: the tool is blocked writing the rest and would never end.
                if out.len() as u64 > limit {
                    return Err(MediaError::Corrupt("the file contains too much metadata".into()));
                }
                Ok(())
            },
            async {
                stderr_head.read_to_end(&mut err).await?;
                tokio::io::copy(&mut stderr_head.into_inner(), &mut tokio::io::sink()).await?;
                Ok(())
            }
        )?;
        let status = child.wait().await?;
        if status.code() == Some(NOT_STARTED) {
            return Err(MediaError::ToolUnavailable(name));
        }
        if ran_out(status) {
            return Err(MediaError::Timeout);
        }
        if !status.success() {
            let reason = String::from_utf8_lossy(&err);
            // The last line names the cause; earlier ones may repeat the full path.
            let reason = reason.lines().last().and_then(|l| l.rsplit(": ").next()).unwrap_or("");
            return Err(MediaError::Corrupt(clean(reason).unwrap_or_else(|| "unknown error".into())));
        }
        Ok(out)
    };
    tokio::time::timeout(timeout, work).await.map_err(|_| MediaError::Timeout)?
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
    // As for ebooks, a name too long to be one is left out. A credit line may name many.
    let short = |value: &String| value.len() <= text::MAX_KEY;
    let name = |keys: &[&str]| get(keys).filter(short);
    let people = |keys: &[&str]| {
        let mut people = get(keys).map(|v| split_people(&v)).unwrap_or_default();
        people.retain(short);
        people
    };
    // "3" or "3/12"
    let number = |keys: &[&str]| get(keys)?.split('/').next()?.trim().parse().ok();

    let track_title = get(&["title"]);
    let long_text = ["description", "synopsis", "comment", "desc"]
        .iter()
        .find_map(|k| tags.get(*k).and_then(|v| text::html_to_text(v)));
    let series = name(&["series", "mvnm", "movementname", "show"]).map(|name| SeriesTag {
        name,
        sequence: get(&["series-part", "series_part", "mvin", "movement", "episode_id"]),
    });
    AudioTags {
        track: number(&["track", "tracknumber"]),
        disc: number(&["disc", "discnumber"]),
        book: BookTags {
            title: name(&["album"]),
            subtitle: name(&["subtitle", "tit3"]),
            authors: people(&["author", "album_artist", "albumartist", "artist"]),
            narrators: people(&["narrator", "narratedby", "composer"]),
            series,
            description: long_text,
            publisher: name(&["publisher", "label"]),
            published_year: get(&["date", "year", "originaldate"]).and_then(|d| text::year(&d)),
            language: get(&["language", "lang"]).filter(|l| crate::is_language(l)),
            isbn: get(&["isbn"]).and_then(|v| text::isbn(&v)),
            asin: get(&["asin", "audible_asin"]).and_then(|v| text::asin(&v)),
            genres: get(&["genre"])
                .map(|g| g.split([';', '/', ',']).filter_map(clean).filter(short).collect())
                .unwrap_or_default(),
            age_rating: get(&["itunesadvisory"]).and_then(|v| crate::rating::from_advisory(&v)),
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
        let tools = AudioTools {
            ffprobe: "no-such-ffprobe".into(),
            ffmpeg: "no-such-ffmpeg".into(),
            launcher: Launcher::new(std::env::temp_dir(), None, true),
        };
        assert!(!tools.available().await);
        let result = tools.probe(Path::new("x.mp3")).await;
        assert!(matches!(result, Err(MediaError::ToolUnavailable("ffprobe"))));
    }

    /// FFmpeg making silence for ever, as a tool that won't stop.
    fn endless(pace: &[&str], to: &[&str]) -> ToolCommand {
        let launcher = Launcher::new(std::env::temp_dir(), None, true);
        let mut command = launcher.command("ffmpeg", Reach::Nothing, BRIEF).expect("these tests need FFmpeg");
        command.args(["-v", "error", "-nostdin"]).args(pace).args(["-f", "lavfi", "-i", "anullsrc"]).args(to);
        command
    }

    #[tokio::test]
    async fn a_tool_that_writes_too_much_is_stopped() {
        let command = endless(&[], &["-f", "s16le", "pipe:1"]);
        let result = run(command, "ffmpeg", 100_000, Duration::from_secs(120)).await;
        assert!(matches!(result, Err(MediaError::Corrupt(_))), "{result:?}");
    }

    #[tokio::test]
    async fn a_tool_that_takes_too_long_is_stopped() {
        // Bound the fixture too, so a leaked FFmpeg cannot hang the test runtime forever.
        let command = endless(&["-re"], &["-t", "12", "-f", "null", "-"]);
        let result = run(command, "ffmpeg", 100, Duration::from_secs(2)).await;
        assert!(matches!(result, Err(MediaError::Timeout)), "{result:?}");
    }
}
