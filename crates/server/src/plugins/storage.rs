//! A plugin as the storage of a library's folder. It is one more [`StorageProvider`], so
//! scanning, the cache, ranged playback and the circuit breaker are the ones remote storage
//! already uses. Every request is checked and signed like any other to a plugin, and what
//! comes back is not believed: names must stay inside the folder, a body is held to the length
//! asked for, and anything that can't be listed whole is reported as unreadable, so that a
//! scan takes nothing there for deleted.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::stream::{self, BoxStream, StreamExt};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use shelfphonic_storage::{
    ByteRange, ByteStream, Capabilities, Fetched, ListEntry, ObjectKey, ObjectMeta, StorageError,
    StorageProvider, exact,
};
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio::time::Instant;

use super::{CALL_WITHIN, MAX_ANSWER, Permission, Plugins, Prepared, read, unreachable};

/// How long to wait for one of the plugin's places. Longer than other calls: a scan asks
/// about many files and should not fail because four are in hand.
const PLACE_WITHIN: Duration = Duration::from_secs(30);
const MAX_PAGES: usize = 10_000;
const MAX_FILES: usize = 1_000_000;
const MAX_DEPTH: usize = 32;
const MAX_CURSOR: usize = 2000;
const LISTING_WITHIN: Duration = Duration::from_secs(2 * 60 * 60);
/// Past this many parts that can't be read, the whole listing counts as incomplete.
const MOST_GAPS: usize = 1000;

#[derive(Clone)]
pub struct PluginStorage(Arc<Inner>);

struct Inner {
    plugins: Arc<Plugins>,
    id: String,
    /// The folder in what the plugin offers. Empty for all of it.
    folder: String,
    /// Set once the plugin has answered a request for a part with the whole file.
    no_ranges: AtomicBool,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    files: Vec<Listed>,
    /// Folders that could not be read; an empty one is the whole folder.
    #[serde(default)]
    unreadable: Vec<String>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    path: String,
    size: Option<u64>,
    #[serde(default)]
    modified_ms: i64,
}

#[derive(Deserialize)]
struct Stat {
    #[serde(default)]
    folder: bool,
    size: Option<u64>,
    #[serde(default)]
    modified_ms: i64,
}

fn unavailable(reason: impl Into<String>) -> StorageError {
    StorageError::Unavailable(reason.into())
}

/// The bytes of an answer, as they arrive.
fn body(found: Fetched) -> impl stream::Stream<Item = std::io::Result<Bytes>> + Send {
    stream::unfold(Some(found), |found| async move {
        let mut found = found?;
        match found.chunk().await {
            Ok(Some(piece)) => Some((Ok(piece), Some(found))),
            Ok(None) => None,
            Err(_) => Some((Err(std::io::Error::other("the connection broke off")), None)),
        }
    })
}

/// A size the database can hold.
fn size_of(size: Option<u64>) -> Option<u64> {
    size.filter(|&size| i64::try_from(size).is_ok())
}

/// A name as a plugin may give it: parts joined by `/`. A backslash is refused on every system,
/// since it is a separator to some and part of a name to others.
pub fn key(raw: &str) -> Option<ObjectKey> {
    ObjectKey::new(raw).ok().filter(|_| !raw.contains('\\'))
}

/// The folder a name that can't be used was in, if that much of it can be.
fn folder_of(path: &str) -> Option<String> {
    let (parent, _) = path.rsplit_once('/')?;
    key(parent).map(|key| key.as_str().to_owned())
}

impl PluginStorage {
    pub fn new(plugins: Arc<Plugins>, id: &str, folder: &str) -> Self {
        Self(Arc::new(Inner {
            plugins,
            id: id.to_owned(),
            folder: folder.to_owned(),
            no_ranges: AtomicBool::new(false),
        }))
    }

    /// Sends one request and returns a successful answer, unread, with the place it holds.
    async fn ask(
        &self,
        operation: &str,
        mut input: Value,
    ) -> Result<(String, Fetched, OwnedSemaphorePermit), StorageError> {
        let this = &self.0;
        input["folder"] = json!(this.folder);
        // Approval, permission and settings, as they are now.
        let Prepared { name, request, live } = this
            .plugins
            .prepare(&this.id, operation, Some(Permission::StorageRead), input)
            .await
            .map_err(|error| unavailable(error.to_string()))?;
        let place = tokio::time::timeout(PLACE_WITHIN, live.places.clone().acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| unavailable(format!("{name} is busy")))?;
        let sent = tokio::time::timeout(CALL_WITHIN, this.plugins.outbound.send(request)).await;
        let found = match sent {
            Ok(Ok(found)) => found,
            Ok(Err(error)) => {
                return Err(self.failed(operation, format!("{name} {}", unreachable(&error))).await);
            }
            Err(_) => return Err(self.failed(operation, format!("{name} did not answer in time")).await),
        };
        match found.status() {
            200 | 206 => Ok((name, found, place)),
            404 | 410 => Err(StorageError::NotFound),
            403 => Err(StorageError::Denied),
            status => Err(self.failed(operation, format!("{name} answered with status {status}")).await),
        }
    }

    /// Notes a failure where the administrator sees how the plugin is doing.
    async fn failed(&self, operation: &str, reason: String) -> StorageError {
        self.0.plugins.record(&self.0.id, operation, Some(&format!("{reason}."))).await;
        unavailable(reason)
    }

    async fn json<T: DeserializeOwned>(&self, operation: &str, input: Value) -> Result<T, StorageError> {
        let (name, found, _place) = self.ask(operation, input).await?;
        let answer = tokio::time::timeout(CALL_WITHIN, read(found, MAX_ANSWER)).await;
        let why = match answer {
            Ok(Ok(body)) => match serde_json::from_slice(&body) {
                Ok(value) => return Ok(value),
                Err(_) => "sent an answer that can't be read",
            },
            Ok(Err(why)) => why,
            Err(_) => "did not answer in time",
        };
        Err(self.failed(operation, format!("{name} {why}")).await)
    }

    async fn page(&self, cursor: Option<&str>) -> Result<Page, StorageError> {
        self.json("storage.list", json!({ "cursor": cursor })).await.map_err(|error| match error {
            // Said in words that help whoever typed the folder in.
            StorageError::NotFound => unavailable("the plugin has no such folder"),
            other => other,
        })
    }

    /// Passes on what each page holds, until the last one or until nobody listens.
    async fn walk(&self, mut page: Page, tx: mpsc::Sender<ListEntry>) {
        let started = Instant::now();
        let mut seen = HashSet::new();
        let mut cursors = HashSet::new();
        let (mut pages, mut files, mut gaps) = (0usize, 0usize, 0usize);
        let gap = |prefix: Option<String>, reason: &str| ListEntry::Unreadable {
            prefix,
            reason: reason.to_owned(),
        };
        loop {
            pages += 1;
            for file in page.files {
                let entry = match key(&file.path) {
                    Some(key) if key.as_str().split('/').any(|part| part.starts_with('.')) => continue,
                    Some(key) if key.as_str().split('/').count() > MAX_DEPTH => {
                        gap(folder_of(key.as_str()), "folders are nested too deeply")
                    }
                    Some(key) => {
                        if !seen.insert(key.clone()) {
                            continue;
                        }
                        match size_of(file.size) {
                            Some(size) => ListEntry::Object(ObjectMeta {
                                key,
                                size,
                                modified_ms: file.modified_ms.max(0),
                            }),
                            None => {
                                gap(Some(key.as_str().to_owned()), "the plugin doesn't say how large it is")
                            }
                        }
                    }
                    None => gap(folder_of(&file.path), "a name there can't be used"),
                };
                if matches!(entry, ListEntry::Unreadable { .. }) {
                    gaps += 1;
                } else {
                    files += 1;
                }
                if files > MAX_FILES || gaps > MOST_GAPS {
                    let _ = tx.send(gap(None, "there is too much of it to list")).await;
                    return;
                }
                if tx.send(entry).await.is_err() {
                    return;
                }
            }
            for folder in page.unreadable {
                gaps += 1;
                if gaps > MOST_GAPS {
                    let _ = tx.send(gap(None, "too much of it can't be read")).await;
                    return;
                }
                let prefix = key(&folder).map(|key| key.as_str().to_owned());
                if tx.send(gap(prefix, "the plugin can't read it")).await.is_err() {
                    return;
                }
            }
            let Some(cursor) = page.cursor else { return };
            let broken = if cursor.is_empty() || cursor.len() > MAX_CURSOR || !cursors.insert(cursor.clone())
            {
                Some("the plugin's listing goes round in circles".to_owned())
            } else if pages >= MAX_PAGES || started.elapsed() >= LISTING_WITHIN {
                Some("listing it takes too long".to_owned())
            } else {
                None
            };
            let next = match broken {
                Some(reason) => Err(reason),
                None => self.page(Some(&cursor)).await.map_err(|error| error.to_string()),
            };
            page = match next {
                Ok(page) => page,
                // What was not reached is not known to be gone.
                Err(reason) => {
                    let _ = tx.send(gap(None, &reason)).await;
                    return;
                }
            };
        }
    }

    async fn size(&self, key: &ObjectKey) -> Result<u64, StorageError> {
        Ok(self.stat(key).await?.size)
    }
}

#[async_trait]
impl StorageProvider for PluginStorage {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            range_reads: !self.0.no_ranges.load(Ordering::Relaxed),
            local_paths: false,
            change_events: false,
            copies: false,
        }
    }

    async fn health(&self) -> Result<(), StorageError> {
        let found: Result<Stat, _> = self.json("storage.stat", json!({ "path": "" })).await;
        match found {
            Ok(stat) if stat.folder => Ok(()),
            Ok(_) => Err(unavailable("the plugin doesn't say that this is a folder")),
            Err(StorageError::NotFound) => Err(unavailable("the plugin has no such folder")),
            Err(StorageError::Denied) => Err(unavailable("the plugin doesn't allow reading that folder")),
            Err(error) => Err(error),
        }
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        let first = self.page(None).await?;
        self.0.plugins.record(&self.0.id, "storage.list", None).await;
        // Bounded: a slow consumer slows the walk instead of filling memory.
        let (tx, rx) = mpsc::channel(1024);
        let this = self.clone();
        tokio::spawn(async move { this.walk(first, tx).await });
        Ok(stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|entry| (entry, rx)) })
            .fuse()
            .boxed())
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        match self.json::<Stat>("storage.stat", json!({ "path": key.as_str() })).await {
            Ok(stat) if stat.folder => Err(StorageError::NotFound),
            Ok(stat) => {
                let size = size_of(stat.size)
                    .ok_or_else(|| unavailable("the plugin doesn't say how large files are"))?;
                Ok(ObjectMeta { key: key.clone(), size, modified_ms: stat.modified_ms.max(0) })
            }
            // Only a folder that is still there shows that the file is what's gone.
            Err(StorageError::NotFound) => Err(self.health().await.err().unwrap_or(StorageError::NotFound)),
            Err(error) => Err(error),
        }
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        if range.is_some_and(|range| range.end <= range.start) {
            return Ok(stream::empty().boxed());
        }
        // A whole file is held to its size, so that a plugin can't send without end.
        let length = match range {
            Some(range) => range.end - range.start,
            None => self.size(key).await?,
        };
        let input = json!({
            "path": key.as_str(),
            "start": range.map(|r| r.start),
            "end": range.map(|r| r.end),
        });
        let (name, found, _place) = match self.ask("storage.read", input).await {
            Err(StorageError::NotFound) => {
                return Err(self.health().await.err().unwrap_or(StorageError::NotFound));
            }
            other => other?,
        };
        let skip = match (found.status(), range) {
            (200, None) => 0,
            (206, Some(range))
                if found
                    .header("content-range")
                    .is_some_and(|v| v.starts_with(&format!("bytes {}-{}/", range.start, range.end - 1))) =>
            {
                0
            }
            // The whole file, from a plugin that doesn't do parts.
            (200, Some(range)) => {
                self.0.no_ranges.store(true, Ordering::Relaxed);
                range.start
            }
            _ => {
                return Err(self
                    .failed("storage.read", format!("{name} sent another part than asked for"))
                    .await);
            }
        };
        Ok(exact(body(found), skip, length))
    }

    async fn local_path(&self, _: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
        Ok(None)
    }
}
