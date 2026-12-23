use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::{self, BoxStream};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;
use tokio_util::io::ReaderStream;

use crate::{
    ByteRange, ByteStream, Capabilities, ListEntry, ObjectKey, ObjectMeta, StorageError, StorageProvider,
};

const READ_CHUNK: usize = 64 * 1024;

/// A directory on this machine, including mounted network shares.
#[derive(Debug, Clone)]
pub struct LocalStorage {
    root: PathBuf,
}

impl LocalStorage {
    /// Does not touch the filesystem: the root may be offline right now.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Resolves a key and proves the result is still inside the root, so a symbolic
    /// link cannot lead outside it.
    async fn resolve(&self, key: &ObjectKey) -> Result<PathBuf, StorageError> {
        let root = self.root.clone();
        let joined = self.root.join(key.as_str());
        blocking(move || {
            let root =
                dunce::canonicalize(&root).map_err(|e| StorageError::Unavailable(e.kind().to_string()))?;
            let path = dunce::canonicalize(&joined).map_err(map_io)?;
            if !path.starts_with(&root) {
                return Err(StorageError::Denied);
            }
            Ok(path)
        })
        .await
    }
}

#[async_trait]
impl StorageProvider for LocalStorage {
    fn capabilities(&self) -> Capabilities {
        Capabilities { range_reads: true, local_paths: true, change_events: false, copies: false }
    }

    async fn health(&self) -> Result<(), StorageError> {
        // Opening the directory catches stale network mounts that still answer `stat`.
        let mut dir = tokio::fs::read_dir(&self.root)
            .await
            .map_err(|e| StorageError::Unavailable(e.kind().to_string()))?;
        dir.next_entry().await.map_err(|e| StorageError::Unavailable(e.kind().to_string()))?;
        Ok(())
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        self.health().await?;
        let root = self.root.clone();
        // Bounded: a slow consumer slows the walk instead of filling memory.
        let (tx, rx) = mpsc::channel(1024);
        tokio::task::spawn_blocking(move || walk(&root, &tx));
        Ok(stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|entry| (entry, rx)) }).boxed())
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        let path = self.resolve(key).await?;
        let meta = tokio::fs::metadata(&path).await.map_err(map_io)?;
        if !meta.is_file() {
            return Err(StorageError::NotFound);
        }
        Ok(describe(key.clone(), &meta))
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        let path = self.resolve(key).await?;
        let mut file = tokio::fs::File::open(&path).await.map_err(map_io)?;
        let limit = match range {
            Some(range) => {
                file.seek(io::SeekFrom::Start(range.start)).await?;
                range.end.saturating_sub(range.start)
            }
            None => u64::MAX,
        };
        Ok(ReaderStream::with_capacity(file.take(limit), READ_CHUNK).boxed())
    }

    async fn local_path(&self, key: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
        self.resolve(key).await.map(Some)
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StorageError> + Send + 'static,
) -> Result<T, StorageError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| StorageError::Io(io::Error::other(e)))?
}

fn map_io(error: io::Error) -> StorageError {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => StorageError::NotFound,
        io::ErrorKind::PermissionDenied => StorageError::Denied,
        _ => StorageError::Io(error),
    }
}

fn describe(key: ObjectKey, meta: &std::fs::Metadata) -> ObjectMeta {
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    ObjectMeta { key, size: meta.len(), modified_ms }
}

/// Depth-first walk without following symbolic links. Stops when the receiver is gone.
fn walk(root: &Path, tx: &mpsc::Sender<ListEntry>) {
    let mut pending: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let unreadable = |prefix: &str, reason: String| ListEntry::Unreadable {
            prefix: (!prefix.is_empty()).then(|| prefix.to_owned()),
            reason,
        };
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                if tx.blocking_send(unreadable(&prefix, e.kind().to_string())).is_err() {
                    return;
                }
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    if tx.blocking_send(unreadable(&prefix, e.kind().to_string())).is_err() {
                        return;
                    }
                    continue;
                }
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                let reason = "a file name is not valid UTF-8".to_owned();
                if tx.blocking_send(unreadable(&prefix, reason)).is_err() {
                    return;
                }
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let raw = if prefix.is_empty() { name.to_owned() } else { format!("{prefix}/{name}") };
            let item = match (entry.file_type(), ObjectKey::new(raw.clone())) {
                (Ok(kind), Ok(_)) if kind.is_dir() => {
                    pending.push((entry.path(), raw));
                    continue;
                }
                (Ok(kind), Ok(key)) if kind.is_file() => match entry.metadata() {
                    Ok(meta) => ListEntry::Object(describe(key, &meta)),
                    Err(e) => unreadable(&raw, e.kind().to_string()),
                },
                (Ok(_), _) => continue,
                (Err(e), _) => unreadable(&raw, e.kind().to_string()),
            };
            if tx.blocking_send(item).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> (tempfile::TempDir, LocalStorage) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Author/Book")).unwrap();
        std::fs::write(dir.path().join("Author/Book/a.mp3"), b"0123456789").unwrap();
        std::fs::write(dir.path().join(".hidden"), b"x").unwrap();
        let storage = LocalStorage::new(dir.path());
        (dir, storage)
    }

    async fn collect(mut stream: ByteStream) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.unwrap());
        }
        out
    }

    #[tokio::test]
    async fn lists_visible_files_with_sizes() {
        let (_dir, storage) = fixture().await;
        let entries: Vec<_> = storage.list().await.unwrap().collect().await;
        let [ListEntry::Object(meta)] = entries.as_slice() else {
            panic!("unexpected listing: {entries:?}");
        };
        assert_eq!(meta.key.as_str(), "Author/Book/a.mp3");
        assert_eq!(meta.size, 10);
        assert!(meta.modified_ms > 0);
    }

    #[tokio::test]
    async fn reads_exact_ranges() {
        let (_dir, storage) = fixture().await;
        let key = ObjectKey::new("Author/Book/a.mp3").unwrap();
        let range = ByteRange { start: 3, end: 6 };
        assert_eq!(collect(storage.read(&key, Some(range)).await.unwrap()).await, b"345");
        assert_eq!(collect(storage.read(&key, None).await.unwrap()).await, b"0123456789");
    }

    #[tokio::test]
    async fn tells_a_missing_file_from_a_missing_root() {
        let (dir, storage) = fixture().await;
        let gone = ObjectKey::new("nope.mp3").unwrap();
        assert!(matches!(storage.stat(&gone).await, Err(StorageError::NotFound)));

        let offline = LocalStorage::new(dir.path().join("unmounted"));
        assert!(matches!(offline.health().await, Err(StorageError::Unavailable(_))));
        assert!(matches!(offline.stat(&gone).await, Err(StorageError::Unavailable(_))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinks_cannot_escape_the_root() {
        let (dir, storage) = fixture().await;
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link.mp3")).unwrap();
        let key = ObjectKey::new("link.mp3").unwrap();
        assert!(matches!(storage.stat(&key).await, Err(StorageError::Denied)));
        assert_eq!(storage.list().await.unwrap().count().await, 1);
    }
}
