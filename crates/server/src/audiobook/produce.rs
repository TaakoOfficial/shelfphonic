//! What a job does. Sources are opened only to be read. New files are put together in a
//! hidden folder of the output folder and then moved, all at once, to a folder that did not
//! exist, so that nothing is ever written over.

use crate::db;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use shelfphonic_media::MediaError;
use shelfphonic_media::audio::{
    AudioTools, BYTES_PER_SAMPLE, Container, Encode, Loudness, Mux, SAMPLE_RATE, metadata_chapters,
};
use shelfphonic_media::cover::{self, CoverSize};
use shelfphonic_media::launcher::ToolChild;
use shelfphonic_storage::{ObjectKey, ObjectMeta};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::jobs::{AudioJobKind, Claimed, MARKER, OutputFile, Progress, staging};
use super::{
    AudioFile, CHAPTERS, ChapterMark, Loaded, TRACK_ORDER, follow_files, load, offsets, set_locks,
    write_chapters, write_order,
};
use crate::App;
use crate::error::AppError;
use crate::moves;
use crate::scanner::{ReadFile, build_chapters, order_tracks};

/// How long a tool may go without producing or taking anything.
const STALLED: Duration = Duration::from_secs(120);
/// The longest book that is combined.
const LONGEST_MS: i64 = 200 * 60 * 60 * 1000;
const CHUNK: usize = 64 * 1024;
/// Room in a new file for the cover, chapters and tags.
const EXTRA: u64 = 64 * 1024 * 1024;

/// Why a job failed, in words for the person who asked.
pub(super) struct Failure(pub String);

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self(AppError::from(error).to_string())
    }
}

impl From<AppError> for Failure {
    fn from(error: AppError) -> Self {
        Self(error.to_string())
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        tracing::warn!(%error, "an audio job could not read or write");
        Self(format!("The server could not read or write a file: {}.", error.kind()))
    }
}

fn fail(message: impl Into<String>) -> Failure {
    Failure(message.into())
}

fn unwritable(error: io::Error) -> Failure {
    tracing::warn!(%error, "cannot write to the output folder");
    fail(format!("The output folder can't be written: {}.", error.kind()))
}

pub(super) async fn run(app: &App, job: &Claimed, progress: &Progress) -> Result<Vec<OutputFile>, Failure> {
    let book = {
        let mut conn = app.db.read.acquire().await?;
        load(&mut conn, None, &job.edition_id).await?
    };
    match job.kind {
        AudioJobKind::Combine | AudioJobKind::Embed => {
            // The room may have shrunk since the job was asked for.
            let size = super::jobs::made_size(&book, job.kind, job.options.bitrate_kbps);
            if crate::instance::usage::check_room(app, size).await.is_err() {
                return Err(fail("This server's storage limit leaves no room for what this would make."));
            }
            if !super::made::fits(app, size).await? {
                return Err(fail(super::jobs::OUTPUT_FULL));
            }
            make(app, job, &book, progress).await
        }
        AudioJobKind::Check => check(app, &book, progress).await.map(|()| Vec::new()),
        AudioJobKind::RestoreChapters | AudioJobKind::RestoreTracks => {
            restore(app, job.kind, &book, progress).await.map(|()| Vec::new())
        }
    }
}

/// The file on this machine to read, and what storage says about it, refusing one that
/// changed since it was scanned.
async fn source(app: &App, book: &Loaded, file: &AudioFile) -> Result<(PathBuf, ObjectMeta), Failure> {
    let gone = |_| fail(format!("{} can't be reached in storage.", file.name));
    let storage =
        app.storage.open(&app.db.read, &book.location_id, &book.provider, &book.root).await.map_err(gone)?;
    let key = ObjectKey::new(file.path.clone()).map_err(|_| fail("A file has a name that isn't allowed."))?;
    let meta = storage.stat(&key).await.map_err(gone)?;
    if meta.size as i64 != file.size || (file.modified_ms >= 0 && meta.modified_ms != file.modified_ms) {
        return Err(fail(format!("{} has changed since the last scan. Scan the library first.", file.name)));
    }
    let path = storage.local_path(&key).await.map_err(gone)?;
    let path = path.ok_or_else(|| fail("This kind of storage can't be read here."))?;
    Ok((path, meta))
}

/// What goes into the new files besides the audio.
struct Details {
    title: String,
    author: String,
    tags: Vec<(&'static str, String)>,
    cover: Option<String>,
}

async fn details(app: &App, book: &Loaded) -> Result<Details, Failure> {
    let pool = &app.db.read;
    let (title, description, year, cover): (String, Option<String>, Option<i64>, Option<String>) =
        db::query_as("SELECT title, description, published_year, cover_hash FROM works WHERE id = ?")
            .bind(&book.work_id)
            .fetch_one(pool)
            .await?;
    let (publisher, language, edition_year): (Option<String>, Option<String>, Option<i64>) =
        db::query_as("SELECT publisher, language, published_year FROM editions WHERE id = ?")
            .bind(&book.edition_id)
            .fetch_one(pool)
            .await?;
    let authors: Vec<String> = db::query_scalar(
        "SELECT p.name FROM work_authors a JOIN people p ON p.id = a.person_id
         WHERE a.work_id = ? ORDER BY a.position",
    )
    .bind(&book.work_id)
    .fetch_all(pool)
    .await?;
    let narrators: Vec<String> = db::query_scalar(
        "SELECT p.name FROM edition_narrators n JOIN people p ON p.id = n.person_id
         WHERE n.edition_id = ? ORDER BY n.position",
    )
    .bind(&book.edition_id)
    .fetch_all(pool)
    .await?;
    let series: Option<(String, Option<String>)> = db::query_as(
        "SELECT s.name, w.sequence FROM work_series w JOIN series s ON s.id = w.series_id
         WHERE w.work_id = ? ORDER BY s.sort_name LIMIT 1",
    )
    .bind(&book.work_id)
    .fetch_optional(pool)
    .await?;
    let genres: Vec<String> = db::query_scalar(
        "SELECT g.name FROM work_genres w JOIN genres g ON g.id = w.genre_id
         WHERE w.work_id = ? ORDER BY g.name",
    )
    .bind(&book.work_id)
    .fetch_all(pool)
    .await?;

    let author = authors.first().cloned().unwrap_or_else(|| "Unknown author".to_owned());
    let authors = authors.join("; ");
    let description = description.map(|d| d.chars().take(4000).collect::<String>());
    let (series, sequence) = series.map_or((None, None), |(name, sequence)| (Some(name), sequence));
    let tags = [
        ("album", Some(title.clone())),
        ("artist", Some(authors.clone())),
        ("album_artist", Some(authors)),
        ("composer", Some(narrators.join("; "))),
        ("genre", Some(genres.join("; "))),
        ("date", edition_year.or(year).map(|y| y.to_string())),
        ("publisher", publisher),
        ("language", language),
        ("description", description.clone()),
        ("comment", description),
        // MP3 and Ogg keep the first two; MP4 has its own names for the same.
        ("series", series.clone()),
        ("series-part", sequence.clone()),
        ("show", series),
        ("episode_id", sequence),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value.filter(|v| !v.is_empty())?)))
    .collect();
    Ok(Details { title, author, tags, cover })
}

/// A name that is safe as one part of a path on any system.
pub(super) fn safe_name(name: &str, fallback: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        };
        if out.len() + c.len_utf8() > 120 {
            break;
        }
        out.push(c);
    }
    // A leading dot would hide it from scans; a trailing one Windows drops.
    let out = out.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = out.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match out {
        "" => fallback.to_owned(),
        _ if device => format!("_{out}"),
        _ => out.to_owned(),
    }
}

/// The output folder, which must be there already: making it would fill the mount point of
/// a drive that isn't connected.
async fn output_folder(app: &App) -> Result<PathBuf, Failure> {
    let configured = app.config.output_root();
    let found = tokio::task::spawn_blocking(move || dunce::canonicalize(configured)).await;
    match found {
        Ok(Ok(folder)) if folder.is_dir() => Ok(folder),
        _ => Err(fail("The output folder doesn't exist. An administrator can create it or set another.")),
    }
}

/// Moves the finished folder to a place of its own. There is no point after it where the
/// job can be stopped.
fn publish(root: &Path, made: &Path, author: &str, title: &str, id: &str) -> io::Result<String> {
    let author = safe_name(author, "Unknown author");
    let parent = root.join(&author);
    match std::fs::create_dir(&parent) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    // A link already there must not lead elsewhere.
    if !dunce::canonicalize(&parent)?.starts_with(root) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "outside the output folder"));
    }
    let short = &id[id.len().saturating_sub(8)..];
    let base = format!("{} [{short}]", safe_name(title, "Audiobook"));
    let mut name = base.clone();
    let mut tries = 1;
    loop {
        let target = parent.join(&name);
        let taken = target.symlink_metadata().is_ok();
        if !taken {
            match std::fs::rename(made, &target) {
                Ok(()) => return Ok(format!("{author}/{name}")),
                // Windows holds a folder for a moment after a tool wrote in it.
                Err(error) if tries >= 40 => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        } else if tries >= 40 {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        } else {
            name = format!("{base} ({tries})");
        }
        tries += 1;
    }
}

async fn make(
    app: &App,
    job: &Claimed,
    book: &Loaded,
    progress: &Progress,
) -> Result<Vec<OutputFile>, Failure> {
    if book.files.is_empty() || book.files.iter().any(|f| f.duration_ms.unwrap_or(0) <= 0) {
        return Err(fail("Some files of this book can't be read."));
    }
    // Where writing can't be confined, a media file that took over FFmpeg could overwrite
    // anything the server can, so nothing is put together unless the sandbox is turned off.
    let confined = app.audio_tools().launcher.report().await;
    if app.config.tool_sandbox && confined.is_some_and(|applied| applied.contains("files: not enforced")) {
        return Err(fail(
            "This system can't confine what FFmpeg writes. An administrator can allow it anyway by \
             setting SHELFPHONIC_TOOL_SANDBOX to false.",
        ));
    }
    let root = output_folder(app).await?;
    let work = staging(&root, &job.id);
    let made = work.join("out");
    tokio::fs::create_dir_all(&made).await.map_err(unwritable)?;
    let details = details(app, book).await?;
    let cover = match &details.cover {
        Some(hash) => {
            let copy = work.join("cover.jpg");
            let stored = cover::path(&app.config.covers_dir(), hash, CoverSize::Large);
            match tokio::fs::copy(stored, &copy).await {
                Ok(_) => Some(copy),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(unwritable(error)),
            }
        }
        None => None,
    };
    let tools = app.audio_tools();
    let names = match job.kind {
        AudioJobKind::Combine => {
            vec![combine(app, job, book, &details, cover.as_deref(), &tools, &work, progress).await?]
        }
        _ => embed(app, book, &details, cover.as_deref(), &tools, &work, progress).await?,
    };
    let mut files = Vec::new();
    for name in names {
        let size = tokio::fs::metadata(made.join(&name)).await?.len();
        files.push(OutputFile { name, size, path: String::new() });
    }
    // What came out is checked as well as what was expected.
    let total = files.iter().map(|f| f.size).fold(0, u64::saturating_add);
    if !super::made::fits(app, total).await? {
        return Err(fail(super::jobs::OUTPUT_FULL));
    }
    tokio::fs::write(made.join(MARKER), &job.id).await.map_err(unwritable)?;
    let folder = publish(&root, &made, &details.author, &details.title, &job.id).map_err(unwritable)?;
    for file in &mut files {
        file.path = format!("{folder}/{}", file.name);
    }
    Ok(files)
}

/// The last of what a tool said, read as it is said so that the tool is never held up.
fn said(child: &mut ToolChild) -> tokio::task::JoinHandle<String> {
    let stderr = child.stderr_pipe();
    tokio::spawn(async move {
        let mut kept = Vec::new();
        if let Some(mut stderr) = stderr {
            let mut piece = [0; 1024];
            while let Ok(read @ 1..) = stderr.read(&mut piece).await {
                kept.extend_from_slice(&piece[..read]);
                let over = kept.len().saturating_sub(2048);
                kept.drain(..over);
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

async fn next(from: &mut (impl AsyncRead + Unpin), into: &mut [u8]) -> Result<usize, Failure> {
    match tokio::time::timeout(STALLED, from.read(into)).await {
        Ok(read) => Ok(read?),
        Err(_) => Err(fail("FFmpeg stopped producing anything.")),
    }
}

async fn ended(child: &mut ToolChild) -> Result<bool, Failure> {
    let status = tokio::time::timeout(STALLED, child.wait()).await.map_err(|_| fail("FFmpeg didn't end."))?;
    Ok(status?.success())
}

/// Decodes one file into the encoder and returns how long the audio really was.
async fn feed(
    tools: &AudioTools,
    path: &Path,
    file: &AudioFile,
    channels: u8,
    into: &mut (impl AsyncWriteExt + Unpin),
    mut heard: impl FnMut(i64),
) -> Result<i64, Failure> {
    let expected = file.duration_ms.unwrap_or(0);
    let per_second = i64::from(SAMPLE_RATE * BYTES_PER_SAMPLE) * i64::from(channels);
    // Headers understate some files, but not by this much.
    let most = expected.saturating_mul(3) / 2 + 60_000;
    let mut child = tools.decode(path, channels).map_err(|_| fail("FFmpeg could not be started."))?;
    let errors = said(&mut child);
    let mut output = child.stdout.take().ok_or_else(|| fail("FFmpeg could not be started."))?;
    let mut piece = vec![0; CHUNK];
    let mut bytes = 0i64;
    loop {
        let read = next(&mut output, &mut piece).await?;
        if read == 0 {
            break;
        }
        bytes += read as i64;
        let ms = bytes.saturating_mul(1000) / per_second;
        if ms > most {
            return Err(fail(format!("{} is far longer than it says it is.", file.name)));
        }
        tokio::time::timeout(STALLED, into.write_all(&piece[..read]))
            .await
            .map_err(|_| fail("FFmpeg stopped taking audio."))?
            .map_err(|_| fail("The audio could not be encoded."))?;
        heard(ms);
    }
    let damaged = || fail(format!("{} is damaged or incomplete. Check the files.", file.name));
    if !ended(&mut child).await? {
        let why = errors.await.unwrap_or_default();
        tracing::warn!(file = %file.name, why, "cannot decode a file");
        return Err(damaged());
    }
    let ms = bytes.saturating_mul(1000) / per_second;
    // A file cut short decodes without an error, and only its length gives it away.
    if ms + (expected / 50).max(2000) < expected {
        return Err(damaged());
    }
    Ok(ms)
}

/// Where a place in the book is once every file has its measured length.
fn measured(position: i64, before: &[i64], lengths: &[i64], after: &[i64]) -> i64 {
    let index = before.iter().rposition(|&start| start <= position).unwrap_or(0);
    after[index] + (position - before[index]).clamp(0, lengths[index])
}

/// Decodes every file of the book, one after another, into a tool, and returns how long each
/// really was. `heard` is told how far into the book it has got.
async fn feed_book(
    app: &App,
    book: &Loaded,
    tools: &AudioTools,
    channels: u8,
    mut into: impl AsyncWriteExt + Unpin,
    mut heard: impl FnMut(i64),
) -> Result<Vec<i64>, Failure> {
    let mut lengths = Vec::new();
    for (file, start) in book.files.iter().zip(book.offsets()) {
        let (path, _) = source(app, book, file).await?;
        lengths.push(feed(tools, &path, file, channels, &mut into, |ms| heard(start + ms)).await?);
    }
    // Dropping it here tells the tool that the book has ended.
    Ok(lengths)
}

/// The first pass of loudness normalisation. `None` for a book with nothing to measure.
async fn measure(
    app: &App,
    book: &Loaded,
    tools: &AudioTools,
    channels: u8,
    progress: &Progress,
) -> Result<Option<Loudness>, Failure> {
    let total = book.duration_ms();
    let mut meter =
        tools.measure(channels, total as u64).map_err(|_| fail("FFmpeg could not be started."))?;
    let report = said(&mut meter);
    let input = meter.stdin.take().ok_or_else(|| fail("FFmpeg could not be started."))?;
    feed_book(app, book, tools, channels, input, |ms| progress.set(ms, total, 0, 450)).await?;
    let measured = ended(&mut meter).await?;
    let report = report.await.unwrap_or_default();
    measured.then(|| Loudness::from_report(&report)).flatten().ok_or_else(|| {
        tracing::warn!(why = report, "cannot measure loudness");
        fail("The loudness of the book could not be measured.")
    })
}

#[allow(clippy::too_many_arguments)]
async fn combine(
    app: &App,
    job: &Claimed,
    book: &Loaded,
    details: &Details,
    cover: Option<&Path>,
    tools: &AudioTools,
    work: &Path,
    progress: &Progress,
) -> Result<String, Failure> {
    let total = book.duration_ms();
    if total > LONGEST_MS {
        return Err(fail("This book is too long to combine."));
    }
    let channels = book.files.iter().map(|f| f.channels.unwrap_or(2).clamp(1, 2)).max().unwrap_or(2) as u8;
    let bitrate_kbps = job.options.bitrate_kbps.unwrap_or(64 * u32::from(channels));
    let offsets_before = book.offsets();
    // Loudness takes a pass over the whole book to measure it before the one that encodes.
    let (loudness, from) = if job.options.normalise {
        (measure(app, book, tools, channels, progress).await?, 450)
    } else {
        (None, 0)
    };
    let settings = Encode { channels, bitrate_kbps, loudness, length_ms: total as u64 };
    // Twice what the bitrate comes to, so that only a runaway is stopped.
    let most = (total as u64 / 1000 + 60) * u64::from(bitrate_kbps) * 250 + EXTRA;

    let mut encoder = tools.encode(settings).map_err(|_| fail("FFmpeg could not be started."))?;
    let errors = said(&mut encoder);
    let (Some(input), Some(mut output)) = (encoder.stdin.take(), encoder.stdout.take()) else {
        return Err(fail("FFmpeg could not be started."));
    };
    let audio = work.join("audio.aac");
    let mut encoded = tokio::fs::File::create_new(&audio).await.map_err(unwritable)?;

    let feeding = feed_book(app, book, tools, channels, input, |ms| progress.set(ms, total, from, 900));
    let collecting = async {
        let mut piece = vec![0; CHUNK];
        let mut size = 0u64;
        loop {
            // The encoder says nothing while it waits for a file to be fetched.
            let read = output.read(&mut piece).await?;
            if read == 0 {
                break;
            }
            size += read as u64;
            if size > most {
                return Err(fail("The new file grew far larger than expected."));
            }
            encoded.write_all(&piece[..read]).await.map_err(unwritable)?;
        }
        encoded.flush().await.map_err(unwritable)?;
        Ok(size)
    };
    let (lengths, size) = tokio::try_join!(feeding, collecting)?;
    drop(encoded);
    if !ended(&mut encoder).await? {
        let why = errors.await.unwrap_or_default();
        tracing::warn!(why, "cannot encode");
        return Err(fail("The audio could not be encoded."));
    }

    let after = offsets(lengths.iter().copied());
    let real: i64 = lengths.iter().sum();
    let old_lengths: Vec<i64> = book.files.iter().map(|f| f.duration_ms.unwrap_or(0)).collect();
    // An MP4 chapter list has no holes: each runs to the next.
    let mut starts: Vec<(i64, &str)> = book
        .chapters
        .iter()
        .map(|c| (measured(c.start_ms, &offsets_before, &old_lengths, &after), c.title.as_str()))
        .filter(|(start, _)| *start < real)
        .collect();
    starts.sort_by_key(|c| c.0);
    starts.dedup_by_key(|c| c.0);
    if let Some(first) = starts.first_mut() {
        first.0 = 0;
    }
    let ends = starts.iter().skip(1).map(|c| c.0).chain([real]).collect::<Vec<_>>();
    let list = starts.iter().zip(ends).map(|(&(start, title), end)| (start, end, title));
    let chapters = work.join("chapters.txt");
    tokio::fs::write(&chapters, metadata_chapters(list)).await.map_err(unwritable)?;

    let name = format!("{}.m4b", safe_name(&details.title, "Audiobook"));
    let out = work.join("out").join(&name);
    tokio::fs::File::create_new(&out).await.map_err(unwritable)?;
    let mut tags = details.tags.clone();
    tags.push(("title", details.title.clone()));
    progress.set(1, 1, 900, 950);
    let mux = Mux {
        audio: &audio,
        chapters: Some(&chapters),
        cover,
        tags: &tags,
        container: Container::Mp4,
        out: &out,
        most_bytes: size + EXTRA,
    };
    tools.mux(&mux).await.map_err(|error| written(&name, error))?;
    Ok(name)
}

fn written(name: &str, error: MediaError) -> Failure {
    tracing::warn!(file = name, %error, "cannot write a new file");
    fail(format!("{name} could not be written: {error}"))
}

async fn embed(
    app: &App,
    book: &Loaded,
    details: &Details,
    cover: Option<&Path>,
    tools: &AudioTools,
    work: &Path,
    progress: &Progress,
) -> Result<Vec<String>, Failure> {
    let count = book.files.len();
    let offsets = book.offsets();
    let mut names = Vec::new();
    let mut taken = HashSet::new();
    for (index, (file, &start)) in book.files.iter().zip(&offsets).enumerate() {
        progress.set(index as i64, count as i64, 0, 990);
        let (extension, container) = match file.format.as_str() {
            "mp3" => ("mp3", Container::Mp3),
            "m4a" => ("m4a", Container::Mp4),
            "m4b" => ("m4b", Container::Mp4),
            // Bare AAC holds no tags, so it moves into an MP4 wrapper.
            "aac" => ("m4a", Container::Mp4),
            "flac" => ("flac", Container::Flac),
            "ogg" => ("ogg", Container::Ogg),
            "opus" => ("opus", Container::Ogg),
            "wav" => ("wav", Container::Wav),
            _ => return Err(fail(format!("Nothing can be written into {}.", file.name))),
        };
        let stem = file.name.rsplit_once('.').map_or(file.name.as_str(), |(stem, _)| stem);
        let stem = safe_name(stem, "Track");
        let mut name = format!("{stem}.{extension}");
        let mut copy = 1;
        while !taken.insert(name.to_lowercase()) {
            copy += 1;
            name = format!("{stem} ({copy}).{extension}");
        }

        let length = file.duration_ms.unwrap_or(0);
        let own: Vec<(i64, i64, &str)> = book
            .chapters
            .iter()
            .filter(|c| c.start_ms < start + length && c.end_ms > start)
            .map(|c| ((c.start_ms - start).max(0), (c.end_ms - start).min(length), c.title.as_str()))
            .collect();
        let title = match own.first() {
            _ if count == 1 => details.title.clone(),
            Some(chapter) => chapter.2.to_owned(),
            None => stem.clone(),
        };
        let chapters = work.join(format!("chapters-{index}.txt"));
        tokio::fs::write(&chapters, metadata_chapters(own)).await.map_err(unwritable)?;
        let mut tags = details.tags.clone();
        tags.push(("title", title));
        tags.push(("track", format!("{}/{count}", index + 1)));

        let (path, meta) = source(app, book, file).await?;
        let out = work.join("out").join(&name);
        tokio::fs::File::create_new(&out).await.map_err(unwritable)?;
        let mux = Mux {
            audio: &path,
            chapters: Some(&chapters),
            cover,
            tags: &tags,
            container,
            out: &out,
            most_bytes: meta.size.saturating_mul(2) + EXTRA,
        };
        tools.mux(&mux).await.map_err(|error| written(&name, error))?;
        names.push(name);
    }
    Ok(names)
}

/// A hash of every byte.
async fn hash(path: &Path) -> io::Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0; 1024 * 1024];
    loop {
        let read = file.read(&mut piece).await?;
        if read == 0 {
            return Ok(hasher.finalize().to_hex().to_string());
        }
        hasher.update(&piece[..read]);
    }
}

async fn check(app: &App, book: &Loaded, progress: &Progress) -> Result<(), Failure> {
    let tools = app.audio_tools();
    for (index, file) in book.files.iter().enumerate() {
        progress.set(index as i64, book.files.len() as i64, 0, 1000);
        let (path, _) = source(app, book, file).await?;
        let hash = hash(&path).await?;
        let damage = match tools.check(&path).await {
            Ok(()) => None,
            Err(MediaError::Corrupt(why)) => Some(why),
            // Says nothing about the file.
            Err(error) => return Err(fail(format!("{} could not be checked: {error}", file.name))),
        };
        db::query(
            "INSERT INTO audio_checks (file_id, edition_id, fingerprint, hash, error, checked_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (file_id) DO UPDATE SET edition_id = excluded.edition_id,
               fingerprint = excluded.fingerprint, hash = excluded.hash, error = excluded.error,
               checked_at = excluded.checked_at",
        )
        .bind(&file.id)
        .bind(&book.edition_id)
        .bind(&file.fingerprint)
        .bind(hash)
        .bind(damage)
        .bind(crate::db::now_ms())
        .execute(&app.db.write)
        .await?;
    }
    Ok(())
}

/// Takes chapters, or the order of tracks, from the files again.
async fn restore(app: &App, kind: AudioJobKind, book: &Loaded, progress: &Progress) -> Result<(), Failure> {
    let tools = app.audio_tools();
    let mut files = Vec::new();
    for (index, file) in book.files.iter().enumerate() {
        progress.set(index as i64, book.files.len() as i64, 0, 990);
        let (path, meta) = source(app, book, file).await?;
        let audio = match tools.probe(&path).await {
            Ok(info) => Some(info),
            // A file the scan couldn't read either has no chapters to give.
            Err(_) if file.error.is_some() => None,
            Err(error) => return Err(fail(format!("{} could not be read: {error}", file.name))),
        };
        files.push(ReadFile {
            meta,
            modified_ms: file.modified_ms,
            fingerprint: file.fingerprint.clone(),
            audio,
            error: file.error.clone(),
        });
    }

    let mut tx = app.db.write.begin().await?;
    let now = load(&mut tx, None, &book.edition_id).await?;
    let same = |a: &[AudioFile]| a.iter().map(|f| (f.id.clone(), f.fingerprint.clone())).collect::<Vec<_>>();
    if same(&now.files) != same(&book.files) {
        return Err(fail("The book's files changed meanwhile. Try again."));
    }
    if kind == AudioJobKind::RestoreTracks {
        order_tracks(&mut files);
        let ids: HashMap<&str, &str> = now.files.iter().map(|f| (f.path.as_str(), f.id.as_str())).collect();
        let order: Vec<&str> = files.iter().filter_map(|f| ids.get(f.meta.key.as_str()).copied()).collect();
        let chapters: Vec<ChapterMark> = if now.locked(CHAPTERS) {
            let old: Vec<(&str, i64)> =
                now.files.iter().map(|f| (f.id.as_str(), f.duration_ms.unwrap_or(0))).collect();
            follow_files(&now.chapters, &old, &order)
        } else {
            marks(&files)
        };
        let old = moves::layout(&mut tx, &now.edition_id).await?;
        write_order(&mut tx, &now.edition_id, &order).await?;
        moves::apply(&mut tx, &now.edition_id, &old).await?;
        write_chapters(&mut tx, &now.edition_id, &chapters).await?;
        set_locks(&mut tx, &now.edition_id, &[], &[TRACK_ORDER]).await?;
    } else {
        write_chapters(&mut tx, &now.edition_id, &marks(&files)).await?;
        set_locks(&mut tx, &now.edition_id, &[], &[CHAPTERS]).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The chapters a scan would make of these files, in this order.
fn marks(files: &[ReadFile]) -> Vec<ChapterMark> {
    build_chapters(files)
        .into_iter()
        .map(|(start_ms, end_ms, title)| ChapterMark { title, start_ms, end_ms })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_their_folder() {
        for (given, expected) in [
            ("../../etc/passwd", "-..-etc-passwd"),
            ("a\\b:c", "a-b-c"),
            ("..", "x"),
            ("  .hidden. ", "hidden"),
            ("", "x"),
            ("CON", "_CON"),
            ("com1.txt", "_com1.txt"),
            ("Dune\u{0}\n", "Dune"),
        ] {
            assert_eq!(safe_name(given, "x"), expected, "{given:?}");
        }
        assert!(safe_name(&"é".repeat(200), "x").len() <= 120);
    }

    #[test]
    fn publishing_never_replaces_anything() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let made = |text: &str| {
            let made = root.join("made");
            std::fs::create_dir_all(&made).unwrap();
            std::fs::write(made.join("a.m4b"), text).unwrap();
            made
        };
        let first = publish(&root, &made("one"), "Ann", "Book", "id-12345678").unwrap();
        let second = publish(&root, &made("two"), "Ann", "Book", "id-12345678").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(root.join(&first).join("a.m4b")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(root.join(&second).join("a.m4b")).unwrap(), "two");
        // A file where the author's folder should be stays as it is.
        std::fs::write(root.join("Bo"), "mine").unwrap();
        assert!(publish(&root, &made("three"), "Bo", "Book", "id-12345678").is_err());
        assert_eq!(std::fs::read_to_string(root.join("Bo")).unwrap(), "mine");
    }
}
