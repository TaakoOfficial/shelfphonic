//! Media in a folder of a WebDAV server. Reading a library sends only `PROPFIND` and `GET`;
//! the writing methods in `write` are for backups and are not part of the storage interface.
//!
//! Folders are listed one level at a time. The server's answers are not trusted: a name only
//! counts if it is directly inside the folder that was asked about, addresses in an answer
//! are never followed, and a folder that can't be read whole is reported as unreadable, so
//! that a scan takes nothing in it for deleted.

mod listing;
mod write;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::stream::{self, BoxStream, StreamExt};
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE};
use reqwest::{Method, Response, Url};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::{
    ByteRange, ByteStream, Capabilities, ListEntry, ObjectKey, ObjectMeta, Outbound, OutboundError,
    StorageError, StorageProvider,
};

use listing::{Entry, Place};

#[derive(Clone)]
pub struct WebDavConfig {
    /// The folder that holds the media, such as `https://cloud.example.com/dav/books`.
    pub address: String,
    /// Empty, with an empty password, for a server that asks for neither.
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for WebDavConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The sign-in is secret, and configurations end up in logs.
        f.debug_struct("WebDavConfig").field("address", &self.address).finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebDavError {
    #[error(transparent)]
    Outbound(#[from] OutboundError),
    #[error("a user name can't hold a colon")]
    Invalid,
    #[error(
        "a password can only be sent over http:// to a network listed in SHELFPHONIC_OUTBOUND_ALLOW; \
         use an https:// address"
    )]
    Insecure,
}

/// What a listing may amount to before it is given up.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    folders: usize,
    files: usize,
    depth: usize,
    time: Duration,
}

const BOUNDS: Bounds =
    Bounds { folders: 100_000, files: 1_000_000, depth: 32, time: Duration::from_secs(2 * 60 * 60) };

/// One folder's answer. Large enough for tens of thousands of files.
const LARGEST_ANSWER: usize = 32 * 1024 * 1024;
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
const LISTING_WITHIN: Duration = Duration::from_secs(90);
const MAX_REDIRECTS: usize = 3;
/// Past this many parts that can't be read, the whole listing counts as incomplete. A scan
/// compares every known book with each of them.
const MOST_GAPS: usize = 1000;
/// A listing stops after this many folders in a row could not be had.
const GIVE_UP_AFTER: usize = 5;

const ASK: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;

#[derive(Clone)]
pub struct WebDavStorage(Arc<Inner>);

struct Inner {
    /// Ends in a slash.
    root: Url,
    /// Where redirects away from the server may lead.
    outbound: Outbound,
    client: reqwest::Client,
    login: Option<(String, String)>,
    /// Set once the server has answered a request for a part with the whole file.
    no_ranges: AtomicBool,
    bounds: Bounds,
}

impl WebDavStorage {
    pub fn new(config: &WebDavConfig, outbound: &Outbound) -> Result<Self, WebDavError> {
        Self::bounded(config, outbound, BOUNDS)
    }

    fn bounded(config: &WebDavConfig, outbound: &Outbound, bounds: Bounds) -> Result<Self, WebDavError> {
        let mut root = outbound.check(&config.address)?;
        if !root.path().ends_with('/') {
            let path = format!("{}/", root.path());
            root.set_path(&path);
        }
        let login = (!config.username.is_empty() || !config.password.is_empty())
            .then(|| (config.username.clone(), config.password.clone()));
        // A colon would move part of the name into the password.
        if config.username.contains(':') {
            return Err(WebDavError::Invalid);
        }
        // What is sent with every request can be read on the way over plain http.
        let rules = if login.is_some() && root.scheme() == "http" {
            let rules = outbound.only_listed();
            rules.reachable(&root).map_err(|_| WebDavError::Insecure)?;
            rules
        } else {
            outbound.clone()
        };
        let client = rules.client(&root)?;
        Ok(Self(Arc::new(Inner {
            root,
            outbound: outbound.clone(),
            client,
            login,
            no_ranges: AtomicBool::new(false),
            bounds,
        })))
    }
}

/// Why a request got no usable answer. Nothing the server wrote is in any of these.
fn unavailable(reason: impl Into<String>) -> StorageError {
    StorageError::Unavailable(reason.into())
}

fn refused_status(status: u16) -> StorageError {
    match status {
        401 => unavailable("the WebDAV server refused the user name or password"),
        403 => StorageError::Denied,
        404 | 409 | 410 => StorageError::NotFound,
        405 | 501 => unavailable("this address doesn't answer as a WebDAV folder"),
        other => unavailable(format!("the WebDAV server answered with status {other}")),
    }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

impl Inner {
    /// The address of something below the root.
    fn address(&self, parts: &[String], folder: bool) -> Result<Url, StorageError> {
        // Keys kept from before are held to the same rule as new ones.
        if !parts.iter().all(|part| listing::is_name(part)) {
            return Err(StorageError::NotFound);
        }
        let mut url = self.root.clone();
        {
            let mut path = url.path_segments_mut().map_err(|()| StorageError::NotFound)?;
            path.pop_if_empty().extend(parts);
            if folder {
                path.push("");
            }
        }
        Ok(url)
    }

    /// Sends one request, going along with redirects. The sign-in is only ever sent to the
    /// server it was given for, and only a download may be sent elsewhere.
    async fn send(
        &self,
        method: &Method,
        mut url: Url,
        headers: &[(reqwest::header::HeaderName, String)],
        body: Option<&'static str>,
    ) -> Result<Response, StorageError> {
        for _ in 0..=MAX_REDIRECTS {
            let ours = same_origin(&url, &self.root);
            let client = if ours {
                self.client.clone()
            } else {
                self.outbound
                    .reachable(&url)
                    .and_then(|()| self.outbound.client(&url))
                    .map_err(|_| unavailable("the WebDAV server redirects to a place that isn't allowed"))?
            };
            let mut request = client
                .request(method.clone(), url.clone())
                .header(reqwest::header::USER_AGENT, "Shelfphonic")
                .header(ACCEPT_ENCODING, "identity");
            for (name, value) in headers {
                request = request.header(name, value);
            }
            if let Some(body) = body {
                request = request.body(body);
            }
            if ours && let Some((username, password)) = &self.login {
                request = request.basic_auth(username, Some(password));
            }
            let response = tokio::time::timeout(ANSWER_WITHIN, request.send())
                .await
                .map_err(|_| unavailable("the WebDAV server did not answer in time"))?
                .map_err(|error| {
                    // The resolver refuses names that lead somewhere private.
                    if format!("{error:?}").contains("NotAllowed") {
                        unavailable("connecting to that address isn't allowed")
                    } else {
                        unavailable("the WebDAV server can't be reached")
                    }
                })?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let plain = response.headers().get(CONTENT_ENCODING).is_none_or(|v| v == "identity");
                if !plain {
                    return Err(unavailable("the WebDAV server sent a compressed answer"));
                }
                return Ok(response);
            }
            let next = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| url.join(value).ok())
                .and_then(|next| self.outbound.check_resource(next.as_str()).ok())
                .ok_or_else(|| {
                    unavailable("the WebDAV server redirects to a place that can't be followed")
                })?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err(unavailable("the WebDAV server redirects from https to http"));
            }
            // A listing from another place would not be a listing of this folder.
            if method != Method::GET
                && !(same_origin(&next, &url)
                    && next.path().trim_end_matches('/') == url.path().trim_end_matches('/'))
            {
                return Err(unavailable(
                    "the WebDAV server redirects to another address; enter that address instead",
                ));
            }
            url = next;
        }
        Err(unavailable("the WebDAV server redirected too many times"))
    }

    /// Asks about a file or folder, and with `depth` 1 about what is directly inside it.
    async fn propfind(&self, url: Url, depth: &'static str) -> Result<Vec<Entry>, StorageError> {
        let exchange = async {
            let headers = [
                (reqwest::header::HeaderName::from_static("depth"), depth.to_owned()),
                (CONTENT_TYPE, "application/xml; charset=utf-8".to_owned()),
            ];
            let method = Method::from_bytes(b"PROPFIND").map_err(|_| unavailable("cannot ask"))?;
            let mut response = self.send(&method, url.clone(), &headers, Some(ASK)).await?;
            let status = response.status().as_u16();
            if status != 207 {
                return Err(match status {
                    200..=299 => unavailable("this address doesn't answer as a WebDAV folder"),
                    other => refused_status(other),
                });
            }
            let mut body = Vec::new();
            while let Some(piece) =
                response.chunk().await.map_err(|_| unavailable("the connection broke off"))?
            {
                if body.len() + piece.len() > LARGEST_ANSWER {
                    return Err(unavailable("a folder's listing is too large to read"));
                }
                body.extend_from_slice(&piece);
            }
            tokio::task::spawn_blocking(move || listing::read(&url, &body))
                .await
                .map_err(|_| unavailable("a listing could not be read"))?
                .map_err(|_| unavailable("the answer isn't a complete WebDAV listing"))
        };
        tokio::time::timeout(LISTING_WITHIN, exchange)
            .await
            .map_err(|_| unavailable("the WebDAV server took too long to list a folder"))?
    }

    /// The entry about the thing that was asked for itself. Without it the answer is about
    /// something else, or incomplete.
    fn own(entries: &[Entry]) -> Result<&Entry, StorageError> {
        let own = entries
            .iter()
            .find(|entry| entry.place == Place::Itself)
            .ok_or_else(|| unavailable("the WebDAV server lists other paths than the ones asked for"))?;
        match own.status {
            Some(status) if !(200..300).contains(&status) => Err(refused_status(status)),
            _ => Ok(own),
        }
    }

    async fn root_is_there(&self) -> Result<(), StorageError> {
        let entries = self.propfind(self.root.clone(), "0").await.map_err(|error| match error {
            // Said in words that help whoever typed the address in.
            StorageError::NotFound => unavailable("there is no such folder on the WebDAV server"),
            StorageError::Denied => unavailable("the WebDAV server doesn't allow reading that folder"),
            other => other,
        })?;
        if !Self::own(&entries)?.collection {
            return Err(unavailable("that address is a file, not a folder"));
        }
        Ok(())
    }

    /// Walks the folders, breadth first, until done or nobody listens.
    async fn walk(&self, tx: mpsc::Sender<ListEntry>) {
        let started = Instant::now();
        let mut waiting: VecDeque<Vec<String>> = VecDeque::from([Vec::new()]);
        let (mut folders, mut files, mut failures, mut gaps) = (0usize, 0usize, 0usize, 0usize);
        let gap = |parts: &[String], reason: &str| ListEntry::Unreadable {
            prefix: (!parts.is_empty()).then(|| parts.join("/")),
            reason: reason.to_owned(),
        };
        while let Some(parts) = waiting.pop_front() {
            if tx.is_closed() {
                return;
            }
            if gaps >= MOST_GAPS {
                let _ = tx.send(gap(&[], "too much of it can't be read")).await;
                return;
            }
            if started.elapsed() >= self.bounds.time {
                let _ = tx.send(gap(&[], "listing it takes too long")).await;
                return;
            }
            folders += 1;
            let entries = match self.address(&parts, true) {
                Ok(url) => self.propfind(url, "1").await,
                Err(error) => Err(error),
            };
            let entries = entries.and_then(|entries| Self::own(&entries).map(|_| ()).map(|()| entries));
            let entries = match entries {
                Ok(entries) => entries,
                Err(error) => {
                    // A server that is down would otherwise be asked about every folder.
                    failures += usize::from(matches!(error, StorageError::Unavailable(_)));
                    gaps += 1;
                    if tx.send(gap(&parts, &error.to_string())).await.is_err() {
                        return;
                    }
                    if failures >= GIVE_UP_AFTER {
                        let _ = tx.send(gap(&[], "the WebDAV server keeps failing")).await;
                        return;
                    }
                    continue;
                }
            };
            failures = 0;
            let mut seen = HashSet::new();
            let mut unusable = false;
            for entry in entries {
                let name = match entry.place {
                    Place::Itself => continue,
                    Place::Child(name) => name,
                    Place::Elsewhere => {
                        unusable = true;
                        continue;
                    }
                };
                if name.starts_with('.') || !seen.insert(name.clone()) {
                    continue;
                }
                let mut below = parts.clone();
                below.push(name);
                let Ok(key) = ObjectKey::new(below.join("/")) else {
                    unusable = true;
                    continue;
                };
                let found = if entry.status.is_some_and(|status| !(200..300).contains(&status)) {
                    gap(&below, "the WebDAV server doesn't allow reading it")
                } else if entry.collection {
                    if below.len() < self.bounds.depth {
                        // Counted when found, so that the line of folders stays short.
                        if folders + waiting.len() >= self.bounds.folders {
                            let _ = tx.send(gap(&[], "there are too many folders to list")).await;
                            return;
                        }
                        waiting.push_back(below);
                        continue;
                    }
                    gap(&below, "folders are nested too deeply")
                } else if let Some(size) = entry.size {
                    files += 1;
                    if files > self.bounds.files {
                        let _ = tx.send(gap(&[], "there are too many files to list")).await;
                        return;
                    }
                    ListEntry::Object(ObjectMeta { key, size, modified_ms: entry.modified_ms })
                } else {
                    gap(&below, "the WebDAV server doesn't say how large it is")
                };
                if matches!(found, ListEntry::Unreadable { .. }) {
                    gaps += 1;
                    if gaps > MOST_GAPS {
                        let _ = tx.send(gap(&[], "too much of it can't be read")).await;
                        return;
                    }
                }
                if tx.send(found).await.is_err() {
                    return;
                }
            }
            if unusable {
                gaps += 1;
                let found = gap(&parts, "a name there can't be used on this system");
                if tx.send(found).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Passes on `length` bytes after the first `skip`, and fails if there are not that many.
fn part(response: Response, skip: u64, length: u64) -> ByteStream {
    let body = response.bytes_stream().boxed();
    stream::unfold(Some((body, skip, length)), |state| async move {
        let (mut body, mut skip, left) = state?;
        if left == 0 {
            return None;
        }
        loop {
            let mut piece: Bytes = match body.next().await {
                Some(Ok(piece)) => piece,
                Some(Err(_)) => {
                    return Some((Err(std::io::Error::other("the connection broke off")), None));
                }
                None => {
                    return Some((Err(std::io::Error::other("the file arrived incomplete")), None));
                }
            };
            if skip >= piece.len() as u64 {
                skip -= piece.len() as u64;
                continue;
            }
            let mut piece = piece.split_off(skip as usize);
            piece.truncate(usize::try_from(left).unwrap_or(usize::MAX));
            let left = left - piece.len() as u64;
            return Some((Ok(piece), Some((body, 0, left))));
        }
    })
    // Response compression asks once more after the end, which `unfold` does not survive.
    .fuse()
    .boxed()
}

/// Whether an answer to a request for a part is that part.
fn is_part(response: &Response, range: ByteRange) -> bool {
    let wanted = format!("bytes {}-{}/", range.start, range.end - 1);
    response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with(&wanted))
}

#[async_trait]
impl StorageProvider for WebDavStorage {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            range_reads: !self.0.no_ranges.load(Ordering::Relaxed),
            local_paths: false,
            change_events: false,
            copies: false,
        }
    }

    async fn health(&self) -> Result<(), StorageError> {
        self.0.root_is_there().await
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        self.health().await?;
        // Bounded: a slow consumer slows the walk instead of filling memory.
        let (tx, rx) = mpsc::channel(1024);
        let inner = self.0.clone();
        tokio::spawn(async move { inner.walk(tx).await });
        Ok(stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|entry| (entry, rx)) })
            .fuse()
            .boxed())
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        let parts: Vec<String> = key.as_str().split('/').map(str::to_owned).collect();
        let entries = self.0.propfind(self.0.address(&parts, false)?, "0").await;
        match entries.and_then(|entries| Inner::own(&entries).cloned()) {
            Ok(entry) if entry.collection => Err(StorageError::NotFound),
            Ok(entry) => {
                let size = entry
                    .size
                    .ok_or_else(|| unavailable("the WebDAV server doesn't say how large files are"))?;
                Ok(ObjectMeta { key: key.clone(), size, modified_ms: entry.modified_ms })
            }
            // A folder that is gone answers like a missing file. Only a root that is still
            // there shows that the file is what's gone.
            Err(StorageError::NotFound) => Err(self.health().await.err().unwrap_or(StorageError::NotFound)),
            Err(error) => Err(error),
        }
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        if range.is_some_and(|range| range.end <= range.start) {
            return Ok(stream::empty().boxed());
        }
        let parts: Vec<String> = key.as_str().split('/').map(str::to_owned).collect();
        let headers: Vec<_> =
            range.map(|r| (RANGE, format!("bytes={}-{}", r.start, r.end - 1))).into_iter().collect();
        let response = self.0.send(&Method::GET, self.0.address(&parts, false)?, &headers, None).await?;
        match (response.status().as_u16(), range) {
            (200, None) => {
                Ok(response.bytes_stream().map(|piece| piece.map_err(std::io::Error::other)).boxed())
            }
            (206, Some(range)) if is_part(&response, range) => Ok(part(response, 0, range.end - range.start)),
            // The whole file, from a server that doesn't do parts.
            (200, Some(range)) => {
                self.0.no_ranges.store(true, Ordering::Relaxed);
                Ok(part(response, range.start, range.end - range.start))
            }
            (200..=299, _) => Err(unavailable("the WebDAV server sent another part than asked for")),
            (status, _) => match refused_status(status) {
                StorageError::NotFound => Err(self.health().await.err().unwrap_or(StorageError::NotFound)),
                error => Err(error),
            },
        }
    }

    async fn local_path(&self, _: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
