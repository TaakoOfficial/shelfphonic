//! Reads everything a book's files can tell us. Touches storage, never the database.

use std::path::{Path, PathBuf};

use shelfphonic_media::audio::{AudioInfo, AudioTools, Chapter};
use shelfphonic_media::cover::{self, StoredCover};
use shelfphonic_media::text::natural_cmp;
use shelfphonic_media::{BookTags, MediaError, epub, fingerprint, naming};
use shelfphonic_storage::{ObjectMeta, StorageError, StorageProvider};

use super::Task;
use crate::catalog::EditionKind;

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
}

pub struct ReadBook {
    pub editions: Vec<ReadEdition>,
    pub cover: Option<StoredCover>,
}

impl ReadBook {
    pub fn unreadable_files(&self) -> u64 {
        self.editions.iter().flat_map(|e| &e.files).filter(|f| f.error.is_some()).count() as u64
    }
}

/// Fails only when storage becomes unavailable. A bad file is recorded, not fatal.
pub async fn read_book(task: &Task, tools: &AudioTools, covers: &Path) -> Result<ReadBook, String> {
    let guessed = naming::from_path(&task.book.name_path);
    let mut editions = Vec::new();
    let mut artwork: Option<Vec<u8>> = None;
    for &index in &task.changed {
        let found = &task.book.editions[index];
        let mut files = Vec::new();
        let mut tags = BookTags::default();
        for meta in &found.files {
            let mut file = ReadFile {
                meta: meta.clone(),
                modified_ms: meta.modified_ms,
                fingerprint: String::new(),
                audio: None,
                error: None,
            };
            let path = match local_path(task.storage.as_ref(), meta).await? {
                Ok(path) => path,
                Err(reason) => {
                    file.error = Some(reason);
                    file.modified_ms = RETRY;
                    files.push(file);
                    continue;
                }
            };
            match hash(path.clone()).await {
                Ok(hash) => file.fingerprint = hash,
                Err(error) => record(&mut file, &error.into()),
            }
            if file.error.is_none() {
                match found.kind {
                    EditionKind::Audiobook => match tools.probe(&path).await {
                        Ok(info) => {
                            if artwork.is_none() && info.has_cover {
                                artwork = tools.extract_cover(&path).await.ok();
                            }
                            file.audio = Some(info);
                        }
                        Err(error) => record(&mut file, &error),
                    },
                    EditionKind::Ebook => {
                        if matches!(meta.key.extension().as_deref(), Some("epub" | "kepub")) {
                            match read_epub(path).await {
                                Ok(info) => {
                                    tags = info.tags;
                                    artwork = artwork.or(info.cover);
                                }
                                Err(error) => record(&mut file, &error),
                            }
                        }
                    }
                }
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
            tags: tags.or(guessed.clone()),
            files,
            chapters,
        });
    }
    let cover = find_cover(task, artwork, covers).await?;
    Ok(ReadBook { editions, cover })
}

fn record(file: &mut ReadFile, error: &MediaError) {
    tracing::warn!(file = %file.meta.key, %error, "cannot read a media file");
    file.error = Some(error.to_string());
    if !matches!(error, MediaError::Corrupt(_)) {
        file.modified_ms = RETRY;
    }
}

/// Outer error: storage is gone. Inner error: only this file is.
async fn local_path(
    storage: &dyn StorageProvider,
    meta: &ObjectMeta,
) -> Result<Result<PathBuf, String>, String> {
    match storage.local_path(&meta.key).await {
        Ok(Some(path)) => Ok(Ok(path)),
        Ok(None) => Ok(Err("this storage type can't be scanned yet".into())),
        Err(e @ StorageError::Unavailable(_)) => Err(e.to_string()),
        Err(e) => Ok(Err(e.to_string())),
    }
}

async fn hash(path: PathBuf) -> std::io::Result<String> {
    tokio::task::spawn_blocking(move || fingerprint::file(&path)).await.map_err(std::io::Error::other)?
}

async fn read_epub(path: PathBuf) -> Result<epub::EpubInfo, MediaError> {
    // A panic inside a parser costs one file, not the scan.
    tokio::task::spawn_blocking(move || epub::read(&path))
        .await
        .map_err(|_| MediaError::Corrupt("the EPUB could not be parsed".into()))?
}

async fn find_cover(
    task: &Task,
    embedded: Option<Vec<u8>>,
    dir: &Path,
) -> Result<Option<StoredCover>, String> {
    for key in &task.book.images {
        let small_enough = task.storage.stat(key).await.is_ok_and(|m| m.size <= cover::MAX_SOURCE_BYTES);
        if !small_enough {
            continue;
        }
        if let Ok(Some(path)) = task.storage.local_path(key).await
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
fn order_tracks(files: &mut [ReadFile]) {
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
fn build_chapters(files: &[ReadFile]) -> Vec<(i64, i64, String)> {
    let mut out: Vec<(i64, i64, String)> = Vec::new();
    let mut offset = 0;
    let several = files.len() > 1;
    for file in files {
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
