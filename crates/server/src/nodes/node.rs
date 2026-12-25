//! `shelfphonic node`: sends audio for a primary server. It has no database and no account
//! data, only its token, the media folders and the key it checks addresses with. It asks the
//! primary about every request, reports what it has sent and cuts off what it is told to.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, ensure};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Router, http};
use clap::Args;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shelfphonic_media::audio::AudioTools;
use shelfphonic_media::launcher::Launcher;
use shelfphonic_storage::{LocalStorage, ObjectKey, StorageProvider};
use tokio::sync::Semaphore;
use url::Url;

use super::{inside, ticket, wire};
use crate::config::Config;
use crate::db::{new_id, now_ms};
use crate::delivery::{self, storage_error};
use crate::error::{AppError, Result};
use crate::tap::{self, Seen};
use crate::transcode;

const BEAT_EVERY: Duration = Duration::from_secs(2);
const REPORT_EVERY: Duration = Duration::from_millis(500);
/// Without a word from the primary for this long, nothing more is sent.
const LOST: Duration = Duration::from_secs(10);
/// The most transfers one report names, well within what the primary reads.
const REPORTED_AT_ONCE: usize = 500;
/// How often an address signed with a key not held may send the node to ask for keys.
const ASK_FOR_KEYS: Duration = Duration::from_secs(1);
/// How long a segment waits for its turn.
const WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Args)]
pub struct NodeArgs {
    /// The primary server, such as https://books.example.com. Plain http only for a server
    /// on this machine or a private network.
    #[arg(long, env = "SHELFPHONIC_PRIMARY_URL")]
    pub primary_url: String,

    /// This node's token, as in the primary's SHELFPHONIC_NODES.
    #[arg(long, env = "SHELFPHONIC_NODE_TOKEN", hide_env_values = true)]
    pub node_token: String,

    /// The media folders, as `folder on the primary=folder here`, separated by commas. A
    /// folder alone is at the same place on both.
    #[arg(long, env = "SHELFPHONIC_NODE_MEDIA", value_delimiter = ',', required = true)]
    pub node_media: Vec<String>,

    /// Audio conversions this node runs at once. 0 sends files only.
    #[arg(long, env = "SHELFPHONIC_NODE_TRANSCODES", default_value_t = 0)]
    pub node_transcodes: u32,
}

/// Whether plain http to this address stays off the open internet.
fn private(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        // A name with no dot, such as a service in a Compose file.
        Some(url::Host::Domain(name)) => !name.contains('.'),
        None => false,
    }
}

fn primary_address(text: &str) -> anyhow::Result<Url> {
    let mut url = Url::parse(text.trim()).context("SHELFPHONIC_PRIMARY_URL is not an address")?;
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && private(&url)),
        "SHELFPHONIC_PRIMARY_URL must use https, unless the primary is on a private network"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.query().is_none(),
        "SHELFPHONIC_PRIMARY_URL holds only a scheme, a host and perhaps a path"
    );
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// One request being answered.
#[derive(Default)]
struct Counter {
    sent: AtomicU64,
    stop: AtomicBool,
    done: AtomicBool,
}

/// Marks a transfer as over when what sends it is dropped.
struct Over(Arc<Counter>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Release);
    }
}

struct Node {
    client: reqwest::Client,
    primary: Url,
    token: String,
    /// The primary's folder and the one here, the longest first.
    media: Vec<(String, PathBuf)>,
    tools: AudioTools,
    transcodes: Arc<Semaphore>,
    capacity: u32,
    keys: RwLock<Vec<ticket::Key>>,
    transfers: Mutex<HashMap<String, Arc<Counter>>>,
    /// When the primary last answered.
    heard: Mutex<Option<Instant>>,
    /// When the primary last took a whole report, or there was nothing to report. A
    /// heartbeat alone doesn't show that it can still count and cut off.
    reported: Mutex<Instant>,
    /// When an unknown key last made the node ask for new ones.
    asked_for_keys: tokio::sync::Mutex<Option<Instant>>,
    stopping: AtomicBool,
}

fn unreachable_primary() -> AppError {
    AppError::unavailable("primary_unreachable", "The server can't be reached. Try again shortly.")
}

fn other_copy() -> AppError {
    AppError::unavailable("node_file_differs", "This node doesn't have the file as the server does.")
}

impl Node {
    fn transfers(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Counter>>> {
        self.transfers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn heard_lately(&self) -> bool {
        let heard = *self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.is_some_and(|at| at.elapsed() < LOST)
    }

    async fn ask(&self, what: &str, body: &impl Serialize) -> reqwest::Result<reqwest::Response> {
        // The path is one of three fixed ones, so joining can't fail.
        let mut url = self.primary.clone();
        url.set_path(&format!("{}node/v1/{what}", self.primary.path()));
        self.client.post(url).bearer_auth(&self.token).json(body).send().await
    }

    async fn told<T: DeserializeOwned>(&self, what: &str, body: &impl Serialize) -> anyhow::Result<T> {
        let response = self.ask(what, body).await?.error_for_status()?;
        let answer = response.json().await?;
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        Ok(answer)
    }

    /// Where a folder of the primary's is here.
    fn here(&self, root: &str) -> Option<PathBuf> {
        let (rest, local) = self.media.iter().find_map(|(there, here)| Some((inside(root, there)?, here)))?;
        let mut path = local.clone();
        for part in rest.split(['/', '\\']).filter(|part| !part.is_empty()) {
            if part == "." || part == ".." {
                return None;
            }
            path.push(part);
        }
        Some(path)
    }

    async fn beat(&self) -> anyhow::Result<String> {
        let mut roots = Vec::new();
        for (there, here) in &self.media {
            let here = here.clone();
            // A mount that has gone may hang rather than fail.
            let read = tokio::task::spawn_blocking(move || std::fs::read_dir(here).is_ok());
            if tokio::time::timeout(BEAT_EVERY, read).await.is_ok_and(|read| read.unwrap_or(false)) {
                roots.push(there.clone());
            }
        }
        let leaving = self.stopping.load(Ordering::Relaxed);
        let beat = wire::Heartbeat { roots, transcodes: self.capacity, leaving };
        let welcome: wire::Welcome = self.told("heartbeat", &beat).await?;
        let keys = std::iter::once(welcome.key)
            .chain(welcome.previous)
            .map(|sent| {
                let secret = blake3::Hash::from_hex(&sent.secret).context("the primary sent no key")?;
                Ok(ticket::Key { id: sent.id, secret: *secret.as_bytes() })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        *self.keys.write().unwrap_or_else(PoisonError::into_inner) = keys;
        Ok(welcome.name)
    }

    fn check(&self, address: &str) -> Result<(), ticket::Refused> {
        let keys = self.keys.read().unwrap_or_else(PoisonError::into_inner);
        ticket::verify(keys.iter(), address, now_ms() / 1000).map(drop)
    }

    async fn report(&self) {
        let transfers: Vec<wire::Progress> = self
            .transfers()
            .iter()
            .map(|(transfer, counter)| {
                // Read first, so that a transfer said to be done has its whole count.
                let done = counter.done.load(Ordering::Acquire);
                let sent = counter.sent.load(Ordering::Relaxed);
                wire::Progress { transfer: transfer.clone(), sent, done }
            })
            .collect();
        let mut taken = true;
        for part in transfers.chunks(REPORTED_AT_ONCE) {
            let done: Vec<&String> = part.iter().filter(|p| p.done).map(|p| &p.transfer).collect();
            let report = wire::Report { transfers: part.to_vec() };
            match self.told::<wire::Verdict>("report", &report).await {
                Ok(verdict) => {
                    let mut running = self.transfers();
                    for transfer in done {
                        running.remove(transfer);
                    }
                    for transfer in verdict.stop {
                        if let Some(counter) = running.get(&transfer) {
                            counter.stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "could not report to the primary");
                    taken = false;
                    break;
                }
            }
        }
        let silent = {
            let mut reported = self.reported.lock().unwrap_or_else(PoisonError::into_inner);
            if taken {
                *reported = Instant::now();
            }
            reported.elapsed() >= LOST
        };
        if silent || !self.heard_lately() {
            let mut running = self.transfers();
            running.retain(|_, counter| !counter.done.load(Ordering::Relaxed));
            for counter in running.values() {
                counter.stop.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Answers one signed address.
    async fn send(&self, address: &str, request: &HeaderMap) -> Result<Response> {
        let mut checked = self.check(address);
        // Signed with a key newer than the last heartbeat brought.
        // Anyone can send such an address, so the primary is asked once at a time and not often.
        if checked == Err(ticket::Refused::UnknownKey)
            && let Ok(mut asked) = self.asked_for_keys.try_lock()
            && asked.is_none_or(|at| at.elapsed() >= ASK_FOR_KEYS)
        {
            *asked = Some(Instant::now());
            if self.beat().await.is_ok() {
                checked = self.check(address);
            }
        }
        checked.map_err(|refused| match refused {
            ticket::Refused::Expired => {
                AppError::refused_key("address_expired", "This address has run out. Ask for the file again.")
            }
            _ => AppError::refused_key("bad_address", "This isn't an address this node was given."),
        })?;
        if self.stopping.load(Ordering::Relaxed) {
            return Err(AppError::unavailable("node_stopping", "This node is stopping."));
        }
        let asked = self.ask("open", &wire::Open { ticket: address.to_owned() }).await;
        let answer = asked.map_err(|_| unreachable_primary())?;
        if !answer.status().is_success() {
            // What the primary says, such as that the sign-in has ended, is for the client. A
            // refusal of this node's own token is not.
            let status = answer.status();
            if status == StatusCode::UNAUTHORIZED && answer.headers().contains_key(header::WWW_AUTHENTICATE) {
                return Err(unreachable_primary());
            }
            let body = answer.bytes().await.map_err(|_| unreachable_primary())?;
            let json = [(header::CONTENT_TYPE, "application/json")];
            return Ok((status, json, body).into_response());
        }
        let opened: wire::Opened = answer.json().await.map_err(|_| unreachable_primary())?;
        *self.heard.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        let counter = Arc::new(Counter::default());
        self.transfers().insert(opened.transfer.clone(), counter.clone());
        // From here on, however this ends, the primary is told that it did.
        let over = Over(counter.clone());

        let root = self.here(&opened.root).ok_or_else(other_copy)?;
        let storage = LocalStorage::new(root);
        let key = ObjectKey::new(opened.path).map_err(AppError::internal)?;
        let meta = storage.stat(&key).await.map_err(storage_error)?;
        if meta.size != opened.size {
            return Err(other_copy());
        }
        let response = match opened.convert {
            None => {
                delivery::send(&storage, &key, meta.size, &opened.etag, &opened.format, "inline", request)
                    .await?
            }
            Some(convert) => {
                let path = storage.local_path(&key).await.map_err(storage_error)?.ok_or_else(other_copy)?;
                self.convert(path, convert).await?
            }
        };
        Ok(tap::watch(response, move |seen| {
            match seen {
                Seen::Asking if over.0.stop.load(Ordering::Relaxed) => {
                    return Some(std::io::Error::other("the server has ended this transfer"));
                }
                Seen::Sent(bytes) => {
                    over.0.sent.fetch_add(bytes as u64, Ordering::Relaxed);
                }
                Seen::Asking | Seen::Broke => {}
            }
            None
        }))
    }

    async fn convert(&self, path: PathBuf, convert: wire::Convert) -> Result<Response> {
        match convert {
            wire::Convert::Stream { start_ms } => {
                let permit = self.transcodes.clone().try_acquire_owned().map_err(|_| AppError::busy())?;
                let child = self.tools.convert(&path, start_ms.max(0)).map_err(AppError::internal)?;
                transcode::piped(child, permit).await
            }
            wire::Convert::Segment { start_ms, length_ms, at_ms } => {
                let waiting = self.transcodes.clone().acquire_owned();
                let permit = tokio::time::timeout(WAIT, waiting).await.map_err(|_| AppError::busy())?;
                let _permit = permit.map_err(AppError::internal)?;
                let made = self.tools.segment(&path, start_ms, length_ms, at_ms).await;
                transcode::segment_response(made.ok())
            }
        }
    }
}

/// What every answer carries. The address is the permission, so any page may read the answer;
/// nothing may keep a copy, or it could be served when the primary would refuse.
const ALWAYS: [(&str, &str); 5] = [
    ("cache-control", "private, no-store"),
    ("access-control-allow-origin", "*"),
    ("access-control-expose-headers", "content-length, content-range, accept-ranges, etag"),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
];

async fn audio(
    State(node): State<Arc<Node>>,
    Path(address): Path<String>,
    request: http::HeaderMap,
) -> Response {
    let mut response = node.send(&address, &request).await.unwrap_or_else(IntoResponse::into_response);
    for (name, value) in ALWAYS {
        response.headers_mut().insert(HeaderName::from_static(name), HeaderValue::from_static(value));
    }
    response
}

/// Runs a node until `stop` finishes.
pub async fn run(
    config: Config,
    args: NodeArgs,
    stop: impl Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    ensure!(args.node_token.len() >= 32, "SHELFPHONIC_NODE_TOKEN must be at least 32 characters");
    ensure!(args.node_transcodes <= 64, "SHELFPHONIC_NODE_TRANSCODES must be 64 or less");
    let mut media = Vec::new();
    for entry in args.node_media.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        let (there, here) = entry.split_once('=').unwrap_or((entry, entry));
        ensure!(!there.is_empty() && !here.is_empty(), "SHELFPHONIC_NODE_MEDIA: {entry} names no folder");
        media.push((there.to_owned(), PathBuf::from(here)));
    }
    ensure!(!media.is_empty(), "SHELFPHONIC_NODE_MEDIA names no folder");
    media.sort_by_key(|(there, _)| std::cmp::Reverse(there.len()));
    let primary = primary_address(&args.primary_url)?;
    let tool_dir = std::path::absolute(config.tool_dir()).unwrap_or_else(|_| config.tool_dir());
    if args.node_transcodes > 0 {
        std::fs::create_dir_all(&tool_dir)
            .with_context(|| format!("cannot write to {}", config.data_dir.display()))?;
    }
    let tools = AudioTools {
        ffprobe: config.ffprobe.clone(),
        ffmpeg: config.ffmpeg.clone(),
        launcher: Launcher::new(tool_dir, config.tool_runner.clone(), config.tool_sandbox),
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8))
        .build()?;
    let listen = config.listen;
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| {
        format!("cannot listen on {listen}. Set SHELFPHONIC_LISTEN to use another address or port")
    })?;
    if args.node_transcodes > 0 {
        ensure!(tools.available().await, "conversions need FFmpeg and FFprobe");
        if let Some(applied) = tools.launcher.report().await {
            tracing::info!(sandbox = applied, "FFmpeg and FFprobe are limited");
        }
    }
    let node = Arc::new(Node {
        client,
        primary,
        token: args.node_token,
        media,
        tools,
        transcodes: Arc::new(Semaphore::new(args.node_transcodes as usize)),
        capacity: args.node_transcodes,
        keys: RwLock::default(),
        transfers: Mutex::default(),
        heard: Mutex::default(),
        reported: Mutex::new(Instant::now()),
        asked_for_keys: tokio::sync::Mutex::default(),
        stopping: AtomicBool::new(false),
    });
    // Told apart in the log, so that two nodes' lines are not mistaken for one another's.
    let run = new_id();
    let beating = {
        let node = node.clone();
        tokio::spawn(async move {
            let mut name = None;
            let mut failing = false;
            while !node.stopping.load(Ordering::Relaxed) {
                match node.beat().await {
                    Ok(told) => {
                        if name.as_ref() != Some(&told) || failing {
                            tracing::info!(node = %told, %run, "connected to the primary");
                        }
                        (name, failing) = (Some(told), false);
                    }
                    Err(error) => {
                        if !failing {
                            tracing::warn!(%error, "cannot check in with the primary");
                        }
                        failing = true;
                    }
                }
                tokio::time::sleep(BEAT_EVERY).await;
            }
        })
    };
    let reporting = {
        let node = node.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REPORT_EVERY).await;
                node.report().await;
            }
        })
    };
    let router = Router::new()
        .route("/media/{address}", get(audio))
        .route("/health/live", get(|| async { "ok" }))
        .route(
            "/health/ready",
            get(|State(node): State<Arc<Node>>| async move {
                if node.heard_lately() {
                    (StatusCode::OK, "ready")
                } else {
                    (StatusCode::SERVICE_UNAVAILABLE, "the primary has not answered")
                }
            }),
        )
        .fallback(|| async { (StatusCode::NOT_FOUND, Body::empty()) })
        .with_state(node.clone());
    tracing::info!("Shelfphonic {} node is listening at http://{listen}", env!("CARGO_PKG_VERSION"));
    let (end, ended) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = ended.await;
            })
            .into_future(),
    );
    stop.await;
    tracing::info!("shutting down");
    node.stopping.store(true, Ordering::Relaxed);
    // Says that it is leaving, so that nothing new is sent here.
    let _ = node.beat().await;
    let _ = end.send(());
    if let Ok(result) = tokio::time::timeout(Duration::from_secs(8), server).await {
        result??;
    }
    node.report().await;
    beating.abort();
    reporting.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_stays_off_the_internet() {
        for good in [
            "https://books.example.com",
            "http://127.0.0.1:8484",
            "http://primary:8484",
            "http://192.168.1.4/shelf",
        ] {
            assert!(primary_address(good).is_ok(), "{good}");
        }
        for bad in ["http://books.example.com", "http://8.8.8.8", "ftp://primary", "https://u:p@x.example"] {
            assert!(primary_address(bad).is_err(), "{bad}");
        }
    }
}
