//! Reads everything a book's files can tell us. Touches storage, never the database.

use std::path::{Path, PathBuf};

use futures::StreamExt;
use shelfphonic_media::audio::{AudioInfo, AudioTools, Chapter, Input};
use shelfphonic_media::cover::{self, StoredCover};
use shelfphonic_media::text::natural_cmp;
use shelfphonic_media::{
    BookTags, EbookInfo, MediaError, calibre, comic, epub, fb2, fingerprint, mobi, naming, pdf, pdf_cover,
};
use shelfphonic_storage::{ByteRange, ObjectMeta, StorageError, StorageProvider};

use super::Task;
use super::group;
use crate::catalog::EditionKind;
use crate::relay::Relay;

/// Stored instead of the modification time to make the next scan read the file again.
const RETRY: i64 = -1;

pub struct ReadFile {
    pub meta: ObjectMeta,
    pub modified_ms: i64,
    pub fingerprint: String,
    pub audio: Option<AudioInfo>,
    pub error: Option<String>,
}

pub struct ReadEdition {
    /// Index into the book's editions.
    pub index: usize,
    pub files: Vec<ReadFile>,
    pub fingerprint: String,
    pub tags: BookTags,
    pub chapters: Vec<(i64, i64, String)>,
    /// Pages of a comic or a PDF.
    pub page_count: Option<i64>,
}

pub struct ReadBook {
    pub editions: Vec<ReadEdition>,
    pub cover: Option<StoredCover>,
    /// The cover is a picture of a PDF's first page, which only fills a gap.
    pub cover_is_page: bool,
    /// What Calibre says about the book, which counts for more than what its files say.
    pub record: Option<BookTags>,
    /// Kept with each edition, to notice when the record changes.
    pub sidecar: Option<String>,
}

impl ReadBook {
    pub fn unreadable_files(&self) -> u64 {
        self.editions.iter().flat_map(|e| &e.files).filter(|f| f.error.is_some()).count() as u64
    }
}

pub enum ReadFailure {
    /// Storage is gone. Later books would fail the same way.
    Offline(String),
    /// This book's files couldn't be fetched. What is known about it must stay as it is.
    Unfetched(String),
}

/// A bad file is recorded, not fatal.
pub async fn read_book(
    task: &Task,
    tools: &AudioTools,
    pdftoppm: &str,
    covers: &Path,
) -> Result<ReadBook, ReadFailure> {
    let storage = task.storage.as_ref();
    let copies = storage.capabilities().copies;
    let guessed = naming::from_path(&task.book.name_path);
    let (calibre, sidecar) = read_sidecar(task).await?;
    // A PDF beside other editions is as likely a booklet or some maps, whose own title would
    // rename the book. It only describes a book that is nothing but PDFs.
    let only_pdfs = task.book.editions.iter().all(|edition| {
        edition.kind == EditionKind::Ebook
            && edition.files.iter().all(|f| group::format_of(&f.key).as_deref() == Some("pdf"))
    });
    let mut editions = Vec::new();
    let mut artwork: Option<Vec<u8>> = None;
    // A PDF whose first page can stand for the cover, if nothing better is found.
    let mut drawable: Option<PathBuf> = None;
    for &index in &task.changed {
        let found = &task.book.editions[index];
        let mut files = Vec::new();
        let mut tags = BookTags::default();
        let mut page_count = None;
        for meta in &found.files {
            let mut file = ReadFile {
                meta: meta.clone(),
                modified_ms: meta.modified_ms,
                fingerprint: String::new(),
                audio: None,
                error: None,
            };
            let extension = group::format_of(&meta.key).filter(|_| found.kind == EditionKind::Ebook);
            let details: Option<Parser> = match extension.as_deref() {
                Some("epub" | "kepub") => Some(epub::read),
                Some("fb2" | "fbz") => Some(fb2::read),
                Some("mobi" | "azw3") => Some(mobi::read),
                _ => None,
            };
            let comic = matches!(extension.as_deref(), Some("cbz" | "cbr" | "cb7"));
            let pdf = extension.as_deref() == Some("pdf");
            // Only the parts needed are read of a file that is elsewhere. Ebooks that say
            // something about themselves, and comics, are read all over.
            let path = if copies && details.is_none() && !comic && !pdf {
                None
            } else {
                match local_path(storage, meta).await? {
                    Ok(path) => Some(path),
                    Err(reason) => {
                        file.error = Some(reason);
                        file.modified_ms = RETRY;
                        files.push(file);
                        continue;
                    }
                }
            };
            let hashed = match &path {
                Some(path) => hash(path.clone()).await.map_err(StorageError::Io),
                None => remote_hash(storage, meta).await,
            };
            match hashed {
                Ok(hash) => file.fingerprint = hash,
                Err(error) if copies => return Err(fetch_failure(storage, error).await),
                Err(error) => record(&mut file, &MediaError::Io(std::io::Error::other(error))),
            }
            if file.error.is_none() {
                match (found.kind, &path) {
                    (EditionKind::Audiobook, _) => {
                        let relay = match path {
                            Some(_) => None,
                            None => Some(
                                Relay::open(task.storage.clone(), meta)
                                    .await
                                    .map_err(|e| ReadFailure::Unfetched(e.to_string()))?,
                            ),
                        };
                        let input = match (&relay, &path) {
                            (Some(relay), _) => Input::Http(relay.url()),
                            (None, Some(path)) => Input::File(path),
                            (None, None) => continue,
                        };
                        match tools.probe(input).await {
                            Ok(info) => {
                                if artwork.is_none() && info.has_cover {
                                    artwork = tools.extract_cover(input).await.ok();
                                }
                                file.audio = Some(info);
                            }
                            Err(error) => record(&mut file, &error),
                        }
                        // Whatever was made of a file that didn't all arrive is worthless.
                        if let Some(reason) = relay.as_ref().and_then(Relay::failure) {
                            let error = StorageError::Unavailable(reason.to_owned());
                            return Err(fetch_failure(storage, error).await);
                        }
                    }
                    (EditionKind::Ebook, Some(path)) if comic => match read_comic(path.clone()).await {
                        Ok(info) => {
                            page_count = i64::try_from(info.pages).ok();
                            tags.age_rating = info.age_rating;
                            artwork = artwork.or(info.cover);
                        }
                        Err(error) => record(&mut file, &error),
                    },
                    (EditionKind::Ebook, Some(path)) if pdf => match read_pdf(path.clone()).await {
                        Ok(info) => {
                            page_count = info.pages.and_then(|pages| i64::try_from(pages).ok());
                            if only_pdfs {
                                tags = info.tags;
                                drawable.get_or_insert_with(|| path.clone());
                            }
                        }
                        Err(error) => record(&mut file, &error),
                    },
                    (EditionKind::Ebook, Some(path)) => {
                        if let Some(parser) = details {
                            match read_details(parser, path.clone()).await {
                                Ok(info) => {
                                    tags = info.tags;
                                    artwork = artwork.or(info.cover);
                                }
                                Err(error) => record(&mut file, &error),
                            }
                        }
                    }
                    (EditionKind::Ebook, None) => {}
                }
            }
            // Only damage is the file's own fault; anything else went wrong with the copy.
            if copies && file.modified_ms == RETRY {
                return Err(ReadFailure::Unfetched(file.error.unwrap_or_default()));
            }
            files.push(file);
        }
        let mut chapters = Vec::new();
        if found.kind == EditionKind::Audiobook {
            order_tracks(&mut files);
            tags = audio_tags(&files);
            chapters = build_chapters(&files);
        }
        editions.push(ReadEdition {
            index,
            fingerprint: fingerprint::combine(files.iter().map(|f| f.fingerprint.as_str())),
            tags: calibre.clone().unwrap_or_default().or(tags).or(guessed.clone()),
            files,
            chapters,
            page_count,
        });
    }
    let mut cover = find_cover(task, artwork, covers).await?;
    let mut cover_is_page = false;
    if cover.is_none()
        && let Some(path) = drawable
    {
        cover = draw_cover(tools, pdftoppm, &path, covers).await;
        cover_is_page = cover.is_some();
    }
    let record = calibre.map(|record| record.or(guessed));
    Ok(ReadBook { editions, cover, cover_is_page, record, sidecar })
}

/// Stored for a record that couldn't be fetched, so that the next scan tries again.
const TRY_AGAIN: &str = "retry";

/// Calibre's record of the book, and what to remember it by. A record that can't be used
/// leaves the book to be described by its files.
async fn read_sidecar(task: &Task) -> Result<(Option<BookTags>, Option<String>), ReadFailure> {
    let Some(sidecar) = &task.book.sidecar else { return Ok((None, None)) };
    let stamp = Some(sidecar.stamp.clone());
    let storage = task.storage.as_ref();
    let key = &sidecar.opf.key;
    if sidecar.opf.size > calibre::MAX_OPF_BYTES {
        tracing::warn!(file = %key, "a Calibre record is too large to read");
        return Ok((None, stamp));
    }
    let bytes = async {
        let mut stream = storage.read(key, None).await?;
        let mut bytes = Vec::new();
        while let Some(piece) = stream.next().await {
            bytes.extend_from_slice(&piece?);
            // It may have grown since it was listed.
            if bytes.len() as u64 > calibre::MAX_OPF_BYTES {
                break;
            }
        }
        Ok::<_, StorageError>(bytes)
    };
    let bytes = match bytes.await {
        Ok(bytes) => bytes,
        Err(error) if storage.capabilities().copies => return Err(fetch_failure(storage, error).await),
        Err(error @ (StorageError::Unavailable(_) | StorageError::Resting { .. })) => {
            return Err(ReadFailure::Offline(error.to_string()));
        }
        Err(error) => {
            tracing::warn!(file = %key, %error, "cannot read a Calibre record");
            return Ok((None, Some(TRY_AGAIN.to_owned())));
        }
    };
    let parsed = tokio::task::spawn_blocking(move || calibre::read_opf(&bytes))
        .await
        .unwrap_or_else(|_| Err(MediaError::Corrupt("the record could not be parsed".into())));
    match parsed {
        Ok(tags) => Ok((Some(tags), stamp)),
        Err(error) => {
            tracing::warn!(file = %key, %error, "cannot use a Calibre record");
            Ok((None, stamp))
        }
    }
}

fn record(file: &mut ReadFile, error: &MediaError) {
    tracing::warn!(file = %file.meta.key, %error, "cannot read a media file");
    file.error = Some(error.to_string());
    if !matches!(error, MediaError::Corrupt(_)) {
        file.modified_ms = RETRY;
    }
}

/// Why a file couldn't be had. A fetched copy that fails says nothing about the file, so the
/// book is left alone, unless the whole storage is gone.
async fn fetch_failure(storage: &dyn StorageProvider, error: StorageError) -> ReadFailure {
    match storage.health().await {
        Err(gone) => ReadFailure::Offline(gone.to_string()),
        Ok(()) => ReadFailure::Unfetched(error.to_string()),
    }
}

/// Outer error: the book can't be read now. Inner error: only this file is bad.
async fn local_path(
    storage: &dyn StorageProvider,
    meta: &ObjectMeta,
) -> Result<Result<PathBuf, String>, ReadFailure> {
    match storage.local_path(&meta.key).await {
        Ok(Some(path)) => Ok(Ok(path)),
        Ok(None) => Ok(Err("this storage type can't be scanned yet".into())),
        Err(e) if storage.capabilities().copies => Err(fetch_failure(storage, e).await),
        Err(e @ (StorageError::Unavailable(_) | StorageError::Resting { .. })) => {
            Err(ReadFailure::Offline(e.to_string()))
        }
        Err(e) => Ok(Err(e.to_string())),
    }
}

/// The same fingerprint as for a local file, from only the parts it is made of.
async fn remote_hash(storage: &dyn StorageProvider, meta: &ObjectMeta) -> Result<String, StorageError> {
    let mut samples = [Vec::new(), Vec::new()];
    for (part, bytes) in fingerprint::samples(meta.size).into_iter().zip(&mut samples) {
        if part.is_empty() {
            continue;
        }
        let range = ByteRange { start: part.start, end: part.end };
        let mut stream = storage.read(&meta.key, Some(range)).await?;
        while let Some(piece) = stream.next().await {
            bytes.extend_from_slice(&piece?);
            if bytes.len() as u64 > part.end - part.start {
                break;
            }
        }
        if bytes.len() as u64 != part.end - part.start {
            return Err(StorageError::Unavailable("the file arrived incomplete".into()));
        }
    }
    let [head, tail] = samples;
    Ok(fingerprint::from_samples(meta.size, &head, &tail))
}

async fn hash(path: PathBuf) -> std::io::Result<String> {
    tokio::task::spawn_blocking(move || fingerprint::file(&path)).await.map_err(std::io::Error::other)?
}

type Parser = fn(&Path) -> Result<EbookInfo, MediaError>;

async fn read_details(parser: Parser, path: PathBuf) -> Result<EbookInfo, MediaError> {
    // A panic inside a parser costs one file, not the scan.
    tokio::task::spawn_blocking(move || parser(&path))
        .await
        .map_err(|_| MediaError::Corrupt("the book could not be parsed".into()))?
}

async fn read_comic(path: PathBuf) -> Result<comic::ComicInfo, MediaError> {
    tokio::task::spawn_blocking(move || comic::read(&path))
        .await
        .map_err(|_| MediaError::Corrupt("the comic could not be read".into()))?
}

async fn read_pdf(path: PathBuf) -> Result<pdf::PdfInfo, MediaError> {
    tokio::task::spawn_blocking(move || pdf::read(&path))
        .await
        .map_err(|_| MediaError::Corrupt("the PDF could not be read".into()))?
}

/// A book goes without a cover if its page can't be drawn; its file is not at fault for that.
async fn draw_cover(tools: &AudioTools, pdftoppm: &str, path: &Path, dir: &Path) -> Option<StoredCover> {
    match pdf_cover::render(&tools.launcher, pdftoppm, path).await {
        Ok(picture) => store_cover(picture, dir).await,
        // Said once when the server starts.
        Err(MediaError::ToolUnavailable(_)) => None,
        Err(error) => {
            tracing::warn!(file = %path.display(), %error, "cannot draw a cover for a PDF");
            None
        }
    }
}

async fn find_cover(
    task: &Task,
    embedded: Option<Vec<u8>>,
    dir: &Path,
) -> Result<Option<StoredCover>, ReadFailure> {
    let storage = task.storage.as_ref();
    for key in &task.book.images {
        let small_enough = match storage.stat(key).await {
            Ok(meta) => meta.size <= cover::MAX_SOURCE_BYTES,
            Err(e) if storage.capabilities().copies => return Err(fetch_failure(storage, e).await),
            Err(_) => false,
        };
        if !small_enough {
            continue;
        }
        let path = match storage.local_path(key).await {
            Ok(path) => path,
            // Going on would swap the book's cover for a lesser one.
            Err(e) if storage.capabilities().copies => return Err(fetch_failure(storage, e).await),
            Err(_) => None,
        };
        if let Some(path) = path
            && let Ok(bytes) = tokio::fs::read(path).await
            && let Some(stored) = store_cover(bytes, dir).await
        {
            return Ok(Some(stored));
        }
    }
    match embedded {
        Some(bytes) => Ok(store_cover(bytes, dir).await),
        None => Ok(None),
    }
}

async fn store_cover(bytes: Vec<u8>, dir: &Path) -> Option<StoredCover> {
    let dir = dir.to_owned();
    match tokio::task::spawn_blocking(move || cover::store(&dir, &bytes)).await {
        Ok(Ok(cover)) => Some(cover),
        Ok(Err(error)) => {
            tracing::warn!(%error, "cannot use a cover image");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "cannot use a cover image");
            None
        }
    }
}

/// Track numbers decide the order only if every file has one and none repeat.
/// Otherwise the file names do.
pub(crate) fn order_tracks(files: &mut [ReadFile]) {
    let number = |f: &ReadFile| {
        let tags = &f.audio.as_ref()?.tags;
        Some((tags.disc.unwrap_or(1), tags.track?))
    };
    let mut numbers: Vec<_> = files.iter().filter_map(number).collect();
    numbers.sort_unstable();
    numbers.dedup();
    if numbers.len() == files.len() {
        files.sort_by_key(number);
    } else {
        files.sort_by(|a, b| natural_cmp(a.meta.key.as_str(), b.meta.key.as_str()));
    }
}

fn audio_tags(files: &[ReadFile]) -> BookTags {
    let Some(first) = files.iter().find_map(|f| f.audio.as_ref()) else {
        return BookTags::default();
    };
    let mut tags = first.tags.book.clone();
    // One explicit part makes the recording explicit.
    tags.age_rating = files.iter().filter_map(|f| f.audio.as_ref()?.tags.book.age_rating).max();
    if tags.title.is_none() && files.len() == 1 {
        tags.title = first.tags.track_title.clone();
    }
    if let Some(title) = &mut tags.title {
        for suffix in [" (Unabridged)", " [Unabridged]"] {
            if let Some(stripped) = title.strip_suffix(suffix) {
                *title = stripped.to_owned();
            }
        }
    }
    tags
}

/// Uses chapters inside the files; a file without any counts as one chapter.
pub(crate) fn build_chapters<F: std::borrow::Borrow<ReadFile>>(files: &[F]) -> Vec<(i64, i64, String)> {
    let mut out: Vec<(i64, i64, String)> = Vec::new();
    let mut offset = 0;
    let several = files.len() > 1;
    for file in files {
        let file = file.borrow();
        let Some(audio) = &file.audio else { continue };
        if audio.chapters.is_empty() && several {
            let title = audio.tags.track_title.clone().unwrap_or_else(|| {
                let name = file.meta.key.file_name();
                name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned()
            });
            out.push((offset, offset + audio.duration_ms, title));
        }
        for Chapter { start_ms, end_ms, title } in &audio.chapters {
            let title = title.clone().unwrap_or_else(|| format!("Chapter {}", out.len() + 1));
            out.push((offset + start_ms, offset + end_ms, title));
        }
        offset += audio.duration_ms;
    }
    out
}
