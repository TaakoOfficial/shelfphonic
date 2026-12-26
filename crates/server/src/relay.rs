//! Offers one remote file to FFprobe and FFmpeg on this machine, so that they fetch only the
//! parts they look at. It listens on the loopback address, at a path nobody can guess, for
//! as long as the file is being read. The file is in storage, or at an address a feed gave,
//! which only the guarded outbound client goes to.

use std::net::Ipv4Addr;
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::stream::{self, StreamExt};
use shelfphonic_storage::{
    ByteRange, ByteStream, FetchError, Fetched, ObjectKey, ObjectMeta, Outbound, StorageProvider,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::delivery::{Requested, parse_range};

pub struct Relay {
    url: String,
    failure: Arc<OnceLock<String>>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
enum Holds {
    Stored(Arc<dyn StorageProvider>, ObjectKey),
    Address(Outbound, Arc<str>),
}

/// Why something at an address can't be passed on. None of these holds the address.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error("the server answered with error {0}")]
    Status(u16),
    #[error("the server can't send parts of a file")]
    NoRanges,
    #[error("the file is larger than the server takes")]
    TooLarge,
    #[error("the server sent a web page instead")]
    WebPage,
}

/// Asks for part of what is at an address, and only takes an answer that is that part.
/// Returns it with the size of the whole.
async fn part_of(outbound: &Outbound, address: &str, part: ByteRange) -> Result<(Fetched, u64), RemoteError> {
    let range = format!("bytes={}-{}", part.start, part.end - 1);
    let found = outbound.fetch(address, &[("range", &range)]).await?;
    match found.status() {
        206 => {}
        200 => return Err(RemoteError::NoRanges),
        other => return Err(RemoteError::Status(other)),
    }
    if found.header("content-type").is_some_and(|kind| kind.starts_with("text/html")) {
        return Err(RemoteError::WebPage);
    }
    // "bytes 5-9/100"
    let total = found
        .header("content-range")
        .and_then(|value| value.strip_prefix(&format!("bytes {}-", part.start)))
        .and_then(|rest| rest.split_once('/')?.1.parse().ok())
        .ok_or(RemoteError::NoRanges)?;
    Ok((found, total))
}

/// The body of an answer, and no more of it than was asked for.
fn pieces(found: Fetched, length: u64) -> ByteStream {
    stream::unfold((found, length), |(mut found, left)| async move {
        if left == 0 {
            return None;
        }
        match found.chunk().await {
            Ok(Some(mut piece)) => {
                piece.truncate(usize::try_from(left).unwrap_or(usize::MAX));
                let left = left - piece.len() as u64;
                Some((Ok::<Bytes, std::io::Error>(piece), (found, left)))
            }
            Ok(None) => None,
            Err(error) => Some((Err(std::io::Error::other(error.to_string())), (found, 0))),
        }
    })
    .boxed()
}

impl Holds {
    async fn read(&self, part: Option<ByteRange>, size: u64) -> Result<ByteStream, String> {
        match self {
            Self::Stored(storage, key) => storage.read(key, part).await.map_err(|e| e.to_string()),
            Self::Address(outbound, address) => {
                let part = part.unwrap_or(ByteRange { start: 0, end: size });
                let (found, _) = part_of(outbound, address, part).await.map_err(|e| e.to_string())?;
                Ok(pieces(found, part.end - part.start))
            }
        }
    }
}

#[derive(Clone)]
struct Offered {
    holds: Holds,
    size: u64,
    path: Arc<str>,
    failure: Arc<OnceLock<String>>,
}

impl Relay {
    pub async fn open(storage: Arc<dyn StorageProvider>, meta: &ObjectMeta) -> std::io::Result<Self> {
        Self::offer(Holds::Stored(storage, meta.key.clone()), meta.size).await
    }

    /// Offers what is at an address, if its server sends parts and it is at most `limit`
    /// bytes. Every part asked for is fetched through the guarded client.
    pub async fn remote(outbound: Outbound, address: &str, limit: u64) -> Result<Self, RemoteError> {
        let (_, size) = part_of(&outbound, address, ByteRange { start: 0, end: 1 }).await?;
        if size > limit {
            return Err(RemoteError::TooLarge);
        }
        let holds = Holds::Address(outbound, address.into());
        Self::offer(holds, size).await.map_err(|_| RemoteError::Fetch(FetchError::Unreachable))
    }

    async fn offer(holds: Holds, size: u64) -> std::io::Result<Self> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| std::io::Error::other(e.to_string()))?;
        let path = format!("/{}", blake3::hash(&secret).to_hex());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let url = format!("http://{}{path}", listener.local_addr()?);
        let failure = Arc::new(OnceLock::new());
        let offered = Offered { holds, size, path: path.into(), failure: failure.clone() };
        let router = Router::new().fallback(answer).with_state(offered);
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { url, failure, task })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Why the file could not be passed on, if at any point it could not. What a program
    /// made of it then can't be trusted.
    pub fn failure(&self) -> Option<&str> {
        self.failure.get().map(String::as_str)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn answer(State(offered): State<Offered>, uri: Uri, headers: HeaderMap) -> Response {
    if uri.path() != &*offered.path {
        return StatusCode::NOT_FOUND.into_response();
    }
    let size = offered.size;
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let (status, part) = match parse_range(range, size) {
        Requested::Whole => (StatusCode::OK, None),
        Requested::Part(part) => (StatusCode::PARTIAL_CONTENT, Some(part)),
        Requested::Unsatisfiable => {
            let total = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
            return (StatusCode::RANGE_NOT_SATISFIABLE, total).into_response();
        }
    };
    let length = part.map_or(size, |p| p.end - p.start);
    let described =
        [(header::ACCEPT_RANGES, "bytes".to_owned()), (header::CONTENT_LENGTH, length.to_string())];
    let content_range =
        part.map(|p| [(header::CONTENT_RANGE, format!("bytes {}-{}/{size}", p.start, p.end - 1))]);
    if length == 0 {
        return (status, described).into_response();
    }
    let found = match offered.holds.read(part, size).await {
        Ok(found) => found,
        Err(error) => {
            let _ = offered.failure.set(error);
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    // A program that has seen enough hangs up, which drops this and is no failure.
    let failure = offered.failure;
    let body = stream::unfold(Some((found, length)), move |state| {
        let failure = failure.clone();
        async move {
            let (mut found, left) = state?;
            match found.next().await {
                Some(Ok(piece)) => {
                    let left = left.saturating_sub(piece.len() as u64);
                    Some((Ok(piece), Some((found, left))))
                }
                Some(Err(error)) => {
                    let _ = failure.set(error.to_string());
                    Some((Err(error), None))
                }
                None if left > 0 => {
                    let short = "the file arrived incomplete";
                    let _ = failure.set(short.into());
                    Some((Err(std::io::Error::other(short)), None))
                }
                None => None,
            }
        }
    });
    (status, described, content_range, Body::from_stream(body)).into_response()
}

#[cfg(test)]
mod tests {
    use shelfphonic_storage::LocalStorage;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    async fn ask(relay: &Relay, path: Option<&str>, range: &str) -> String {
        let address = relay.url().strip_prefix("http://").unwrap();
        let (host, own) = address.split_once('/').unwrap();
        let path = path.map_or(format!("/{own}"), str::to_owned);
        let mut socket = tokio::net::TcpStream::connect(host).await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nRange: {range}\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        // A body cut off on purpose may end in a reset.
        let _ = socket.read_to_end(&mut reply).await;
        String::from_utf8(reply).unwrap()
    }

    #[tokio::test]
    async fn passes_on_parts_of_one_file_and_notes_what_goes_wrong() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"0123456789").unwrap();
        let storage: Arc<dyn StorageProvider> = Arc::new(LocalStorage::new(dir.path()));
        let mut meta = storage.stat(&ObjectKey::new("a.mp3").unwrap()).await.unwrap();

        let relay = Relay::open(storage.clone(), &meta).await.unwrap();
        let reply = ask(&relay, None, "bytes=2-4").await;
        assert!(reply.starts_with("HTTP/1.1 206") && reply.ends_with("\r\n\r\n234"), "{reply}");
        assert!(ask(&relay, Some("/a.mp3"), "bytes=0-").await.starts_with("HTTP/1.1 404"));
        assert!(ask(&relay, None, "bytes=99-").await.starts_with("HTTP/1.1 416"));
        assert_eq!(relay.failure(), None);

        // Shorter than it was said to be, as when a download is cut off.
        meta.size = 20;
        let relay = Relay::open(storage, &meta).await.unwrap();
        ask(&relay, None, "bytes=0-").await;
        assert!(relay.failure().is_some());
    }
}
