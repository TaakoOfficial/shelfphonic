//! Offers one remote file to FFprobe and FFmpeg on this machine, so that they fetch only the
//! parts they look at. It listens on the loopback address, at a path nobody can guess, for
//! as long as the file is being read.

use std::net::Ipv4Addr;
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures::stream::{self, StreamExt};
use shelfphonic_storage::{ObjectKey, ObjectMeta, StorageProvider};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::delivery::{Requested, parse_range};

pub struct Relay {
    url: String,
    failure: Arc<OnceLock<String>>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct Offered {
    storage: Arc<dyn StorageProvider>,
    key: ObjectKey,
    size: u64,
    path: Arc<str>,
    failure: Arc<OnceLock<String>>,
}

impl Relay {
    pub async fn open(storage: Arc<dyn StorageProvider>, meta: &ObjectMeta) -> std::io::Result<Self> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| std::io::Error::other(e.to_string()))?;
        let path = format!("/{}", blake3::hash(&secret).to_hex());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let url = format!("http://{}{path}", listener.local_addr()?);
        let failure = Arc::new(OnceLock::new());
        let offered = Offered {
            storage,
            key: meta.key.clone(),
            size: meta.size,
            path: path.into(),
            failure: failure.clone(),
        };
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
    let found = match offered.storage.read(&offered.key, part).await {
        Ok(found) => found,
        Err(error) => {
            let _ = offered.failure.set(error.to_string());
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
