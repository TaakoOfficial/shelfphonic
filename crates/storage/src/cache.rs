//! Local copies of remote objects, for everything that needs a real file: reading tags,
//! FFmpeg, EPUB parsing. Playing and downloading stream from the provider and don't pass
//! through here.
//!
//! The copies are only ever a shortcut. Any of them may be deleted at any time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use futures::stream::{BoxStream, StreamExt};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::{
    ByteRange, ByteStream, Capabilities, ListEntry, ObjectKey, ObjectMeta, StorageError, StorageProvider,
};

/// A copy used this recently may be about to be opened, so it is not thrown out. Kept short:
/// a first scan fetches every file, and this much of it stays beyond the limit.
const IN_USE: Duration = Duration::from_secs(60);
const UNFINISHED: &str = "part";

/// One folder of copies with one size limit, shared by all remote providers.
pub struct Cache {
    dir: PathBuf,
    limit: u64,
    /// One lock for each copy being fetched, so that it is fetched once.
    fetching: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Places among the downloads.
    downloads: Arc<tokio::sync::Semaphore>,
    sources: Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
    /// Times a copy was wanted and was there, and was not.
    hits: AtomicU64,
    misses: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheStats {
    pub used_bytes: u64,
    pub limit_bytes: u64,
    pub copies: u64,
    /// Since this cache was opened.
    pub hits: u64,
    pub misses: u64,
}

/// How many files are fetched at once, however many are asked for.
const DOWNLOADS: usize = 4;
/// Of those, how many one source may have, so that a slow one leaves room for the rest.
const PER_SOURCE: usize = 2;
/// A download gets this long, and more for its size at the slowest rate put up with.
const AT_LEAST: Duration = Duration::from_secs(10 * 60);
const SLOWEST_PER_SECOND: u64 = 32 * 1024;

fn time_for(size: u64) -> Duration {
    AT_LEAST + Duration::from_secs(size / SLOWEST_PER_SECOND)
}

impl Cache {
    /// Removes what an earlier run left unfinished.
    pub fn new(dir: impl Into<PathBuf>, limit: u64) -> Self {
        let dir = dir.into();
        for (path, ..) in copies(&dir) {
            if path.extension().is_some_and(|e| e == UNFINISHED) {
                let _ = std::fs::remove_file(path);
            }
        }
        let downloads = Arc::new(tokio::sync::Semaphore::new(DOWNLOADS));
        let (fetching, sources) = (Mutex::default(), Mutex::default());
        let (hits, misses) = (AtomicU64::new(0), AtomicU64::new(0));
        Self { dir, limit, fetching, downloads, sources, hits, misses }
    }

    /// Reads the folder, so call it where blocking is allowed.
    pub fn stats(&self) -> CacheStats {
        let found = copies(&self.dir);
        CacheStats {
            used_bytes: found.iter().map(|(_, size, _)| size).sum(),
            limit_bytes: self.limit,
            copies: found.len() as u64,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }

    /// Forgets the copies of one provider.
    pub fn discard(&self, space: &str) {
        let _ = std::fs::remove_dir_all(self.dir.join(space));
    }

    /// Makes room for `size` more bytes by removing the copies unused for longest.
    fn make_room(&self, size: u64) {
        let mut found = copies(&self.dir);
        let mut held: u64 = found.iter().map(|(_, size, _)| size).sum();
        found.sort_by_key(|(_, _, used)| *used);
        for (path, size_of_copy, used) in found {
            if held.saturating_add(size) <= self.limit {
                break;
            }
            // Asked again: someone may have taken it into use since the list was made.
            let used = std::fs::metadata(&path).and_then(|data| data.modified()).unwrap_or(used);
            let recent = used.elapsed().is_ok_and(|age| age < IN_USE);
            let unfinished = path.extension().is_some_and(|e| e == UNFINISHED);
            // The limit gives way before a file that is being read does.
            if !recent && !unfinished && std::fs::remove_file(&path).is_ok() {
                held -= size_of_copy;
            }
        }
    }
}

/// Removes a half-fetched file, also when whoever asked for it stopped waiting.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        // Already gone once the file was complete and renamed.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Every copy with its size and when it was last used.
fn copies(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut found = Vec::new();
    let Ok(spaces) = std::fs::read_dir(dir) else { return found };
    for space in spaces.flatten() {
        let Ok(files) = std::fs::read_dir(space.path()) else { continue };
        for file in files.flatten() {
            let Ok(data) = file.metadata() else { continue };
            found.push((file.path(), data.len(), data.modified().unwrap_or(SystemTime::UNIX_EPOCH)));
        }
    }
    found
}

/// A copy of the right size, marked as just used.
fn use_copy(path: &Path, size: u64) -> bool {
    let Ok(file) = std::fs::File::options().write(true).open(path) else { return false };
    let whole = file.metadata().is_ok_and(|data| data.len() == size);
    if whole {
        let _ = file.set_modified(SystemTime::now());
    }
    whole
}

/// A provider whose objects can also be had as local files.
#[derive(Clone)]
pub struct Cached {
    inner: Arc<dyn StorageProvider>,
    cache: Arc<Cache>,
    /// Keeps the copies of this provider apart from those of others.
    space: String,
}

impl Cached {
    pub fn new(inner: Arc<dyn StorageProvider>, cache: Arc<Cache>, space: impl Into<String>) -> Self {
        Self { inner, cache, space: space.into() }
    }

    /// Where the copy of this version of an object goes. A changed object gets another name.
    fn place(&self, meta: &ObjectMeta) -> PathBuf {
        let version = format!("{}\0{}\0{}", meta.key, meta.size, meta.modified_ms);
        let mut name = blake3::hash(version.as_bytes()).to_hex().to_string();
        // Programs that read the copy go by its extension.
        if let Some(extension) = meta.key.extension().filter(|e| e.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            name = format!("{name}.{extension}");
        }
        self.cache.dir.join(&self.space).join(name)
    }

    /// A part of the local copy, unless the file is too large to have one.
    async fn read_copy(&self, key: &ObjectKey, part: ByteRange) -> Result<Option<ByteStream>, StorageError> {
        let meta = self.inner.stat(key).await?;
        if meta.size > self.cache.limit {
            return Ok(None);
        }
        let path = self.copy(meta).await?;
        let mut file = tokio::fs::File::open(path).await?;
        file.seek(std::io::SeekFrom::Start(part.start)).await?;
        let wanted = part.end.saturating_sub(part.start);
        Ok(Some(ReaderStream::new(file.take(wanted)).boxed()))
    }

    async fn fetch(&self, meta: &ObjectMeta, to: &Path) -> Result<(), StorageError> {
        // Also guards against a server that claims an enormous size.
        if meta.size > self.cache.limit {
            return Err(StorageError::Unavailable(
                "a file is larger than the whole cache (SHELFPHONIC_CACHE_MB)".into(),
            ));
        }
        let (cache, size) = (self.cache.clone(), meta.size);
        tokio::task::spawn_blocking(move || cache.make_room(size)).await.map_err(std::io::Error::other)?;
        if let Some(dir) = to.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let part = to.with_added_extension(UNFINISHED);
        let _unfinished = Unfinished(part.clone());
        {
            let mut stream = self.inner.read(&meta.key, None).await?;
            let mut file = tokio::fs::File::create(&part).await?;
            let mut length = 0;
            while let Some(piece) = stream.next().await {
                let piece = piece.map_err(|e| StorageError::Unavailable(e.to_string()))?;
                length += piece.len() as u64;
                if length > meta.size {
                    break;
                }
                file.write_all(&piece).await?;
            }
            file.flush().await?;
            // Half a file, or one that changed meanwhile, must not be taken for the object.
            if length != meta.size {
                return Err(StorageError::Unavailable("the file arrived incomplete".into()));
            }
            drop(file);
            tokio::fs::rename(&part, to).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl StorageProvider for Cached {
    fn capabilities(&self) -> Capabilities {
        Capabilities { local_paths: true, copies: true, ..self.inner.capabilities() }
    }

    async fn health(&self) -> Result<(), StorageError> {
        self.inner.health().await
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        self.inner.list().await
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        self.inner.stat(key).await
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        let Some(part) = range else { return self.inner.read(key, None).await };
        // A server that can't send a part sends the whole file every time, so it is kept.
        if !self.inner.capabilities().range_reads
            && let Some(found) = self.read_copy(key, part).await?
        {
            return Ok(found);
        }
        let found = self.inner.read(key, range).await?;
        // Which is only known once one has been asked for.
        if !self.inner.capabilities().range_reads
            && let Some(copy) = self.read_copy(key, part).await?
        {
            return Ok(copy);
        }
        Ok(found)
    }

    async fn local_path(&self, key: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
        let meta = self.inner.stat(key).await?;
        self.copy(meta).await.map(Some)
    }
}

impl Cached {
    /// The local copy of this version of an object, fetched if there is none.
    async fn copy(&self, meta: ObjectMeta) -> Result<PathBuf, StorageError> {
        let place = self.place(&meta);
        let lock = {
            let mut fetching = self.cache.fetching.lock().unwrap_or_else(PoisonError::into_inner);
            // Locks nobody holds any more are dropped here, so that the list stays short.
            fetching.retain(|_, lock| Arc::strong_count(lock) > 1);
            fetching.entry(place.clone()).or_default().clone()
        };
        let turn = lock.lock_owned().await;
        if use_copy(&place, meta.size) {
            self.cache.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.cache.misses.fetch_add(1, Ordering::Relaxed);
            let source = {
                let mut sources = self.cache.sources.lock().unwrap_or_else(PoisonError::into_inner);
                let new = || Arc::new(tokio::sync::Semaphore::new(PER_SOURCE));
                sources.entry(self.space.clone()).or_insert_with(new).clone()
            };
            // The source's own place first, so that waiting for it takes none from others.
            let source = source.acquire_owned().await.map_err(std::io::Error::other)?;
            let permit = self.cache.downloads.clone().acquire_owned().await.map_err(std::io::Error::other)?;
            let (this, to) = (self.clone(), place.clone());
            // Goes on if whoever asked stops waiting: a player that gives up and asks again
            // would otherwise start the download over every time.
            tokio::spawn(async move {
                let _held = (turn, source, permit);
                let slow = || StorageError::Unavailable("a download took too long".into());
                tokio::time::timeout(time_for(meta.size), this.fetch(&meta, &to)).await.map_err(|_| slow())?
            })
            .await
            .map_err(std::io::Error::other)??;
        }
        Ok(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalStorage;

    fn set_up(limit: u64) -> (tempfile::TempDir, tempfile::TempDir, Cached) {
        let (source, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(source.path().join("a.mp3"), b"aaaaaa").unwrap();
        std::fs::write(source.path().join("b.mp3"), b"bbbbbb").unwrap();
        let cache = Arc::new(Cache::new(dir.path(), limit));
        let cached = Cached::new(Arc::new(LocalStorage::new(source.path())), cache, "one");
        (source, dir, cached)
    }

    async fn copy(cached: &Cached, name: &str) -> PathBuf {
        cached.local_path(&ObjectKey::new(name).unwrap()).await.unwrap().unwrap()
    }

    fn age(path: &Path) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
    }

    #[tokio::test]
    async fn fetches_once_and_again_when_the_object_changes() {
        let (source, _dir, cached) = set_up(1000);
        let (first, second) = tokio::join!(copy(&cached, "a.mp3"), copy(&cached, "a.mp3"));
        assert_eq!(first, second);
        assert_eq!(first.extension().unwrap(), "mp3");
        assert_eq!(std::fs::read(&first).unwrap(), b"aaaaaa");

        std::fs::write(source.path().join("a.mp3"), b"changed").unwrap();
        let after = copy(&cached, "a.mp3").await;
        assert_ne!(after, first);
        assert_eq!(std::fs::read(after).unwrap(), b"changed");
    }

    #[tokio::test]
    async fn throws_out_the_copy_unused_for_longest() {
        let (_source, dir, cached) = set_up(8);
        let a = copy(&cached, "a.mp3").await;
        // Over the limit, but only just used.
        let b = copy(&cached, "b.mp3").await;
        assert!(a.exists() && b.exists());
        copy(&cached, "b.mp3").await;
        let stats = cached.cache.stats();
        assert_eq!((stats.hits, stats.misses, stats.copies, stats.used_bytes), (1, 2, 2, 12));
        std::fs::remove_file(&b).unwrap();
        age(&a);
        copy(&cached, "b.mp3").await;
        assert!(!a.exists() && b.exists());

        std::fs::write(dir.path().join("one/left.part"), b"x").unwrap();
        Cache::new(dir.path(), 8);
        assert!(!dir.path().join("one/left.part").exists() && b.exists());
    }

    #[tokio::test]
    async fn refuses_what_could_never_fit() {
        let (_source, dir, cached) = set_up(5);
        let big = ObjectKey::new("a.mp3").unwrap();
        assert!(matches!(cached.local_path(&big).await, Err(StorageError::Unavailable(_))));
        assert!(copies(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn a_missing_object_stays_missing() {
        let (_source, dir, cached) = set_up(8);
        let gone = ObjectKey::new("gone.mp3").unwrap();
        assert!(matches!(cached.local_path(&gone).await, Err(StorageError::NotFound)));
        assert!(copies(dir.path()).is_empty());
    }
}
