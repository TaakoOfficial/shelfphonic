//! Streaming nodes, seen from the primary: which there are, which is used, and what each may
//! send. A node decides nothing. See docs/decisions/0046-streaming-nodes.md.

mod api;
pub mod node;
mod ticket;
mod wire;

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, ensure};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use url::Url;
use utoipa::ToSchema;

pub use api::routes;
pub use wire::Convert;

use crate::App;
use crate::auth::Viewer;
use crate::catalog::{self, FileLocation};
use crate::config::Config;
use crate::db::{new_id, now_ms};
use crate::delivery::{self, storage_error};
use crate::error::{AppError, Result};
use crate::instance::Conversion;
use crate::listening;
use crate::streams::{Held, Media};

/// A node not heard from for this long is not used.
const HEARD_WITHIN: Duration = Duration::from_secs(7);
/// A transfer that no report has named for this long is over.
const UNREPORTED: Duration = Duration::from_secs(15);
/// A redirect not yet followed counts towards a node's load for this long.
const ON_ITS_WAY: Duration = Duration::from_secs(10);
/// The signing secret is replaced at least this far apart, and never sooner than addresses
/// signed with it run out.
const ROTATE_EVERY: Duration = Duration::from_secs(60 * 60);
/// Addresses remembered for one sign-in. Beyond it the oldest are forgotten.
const GRANTS_EACH: usize = 256;
/// Segments one account may have nodes converting at once, as on the primary.
const SEGMENTS_EACH: usize = 3;
/// Requests that may be open at once for one address, and for one account. A player opens a
/// few; far more would only swamp the reports.
const OPEN_PER_GRANT: usize = 8;
const OPEN_EACH: usize = 64;
/// How often one address may start a conversion.
const CONVERSIONS_PER_GRANT: u32 = 20;
/// Well over what converted audio takes for each second of it.
const CONVERTED_PER_SECOND: u64 = 64_000;

/// One node, as `SHELFPHONIC_NODES` describes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    url: String,
    token: String,
    /// Client networks it serves. None listed means anyone not inside another node's.
    #[serde(default)]
    networks: Vec<IpNet>,
}

struct Spec {
    name: String,
    /// Where clients reach it, without a trailing slash.
    url: String,
    origin: String,
    host: String,
    token: String,
    networks: Vec<IpNet>,
}

/// What `SHELFPHONIC_NODES` names, checked.
fn read_specs(config: &Config) -> anyhow::Result<Vec<Spec>> {
    let Some(path) = &config.nodes else { return Ok(Vec::new()) };
    let context = || format!("SHELFPHONIC_NODES: cannot read {}", path.display());
    let text = std::fs::read_to_string(path).with_context(context)?;
    let entries: Vec<Entry> = serde_json::from_str(&text).with_context(context)?;
    let public = config.public_address();
    let mut specs = Vec::new();
    let (mut names, mut tokens) = (HashSet::new(), HashSet::new());
    for Entry { name, url, token, networks } in entries {
        let named = !name.is_empty()
            && name.len() <= 40
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        ensure!(named, "SHELFPHONIC_NODES: a name is up to 40 small letters, digits and hyphens");
        ensure!(names.insert(name.clone()), "SHELFPHONIC_NODES: two nodes are named {name}");
        // Neither the token nor the address is repeated in a message: both may hold secrets.
        ensure!(token.len() >= 32, "SHELFPHONIC_NODES: the token of {name} must be at least 32 characters");
        ensure!(tokens.insert(token.clone()), "SHELFPHONIC_NODES: each node needs a token of its own");
        let parsed = Url::parse(&url).ok().filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
        });
        let (parsed, host) = parsed
            .and_then(|u| u.host_str().map(|host| (u.clone(), host.to_ascii_lowercase())))
            .with_context(|| {
                format!("SHELFPHONIC_NODES: the url of {name} must be an http or https address")
            })?;
        ensure!(
            public.as_ref().and_then(|p| p.host_str()).is_none_or(|p| !p.eq_ignore_ascii_case(&host)),
            "SHELFPHONIC_NODES: {name} needs a host name of its own, not that of SHELFPHONIC_PUBLIC_URL, \
             or browsers would send it their sign-in"
        );
        specs.push(Spec {
            url: parsed.as_str().trim_end_matches('/').to_owned(),
            origin: parsed.origin().ascii_serialization(),
            name,
            host,
            token,
            networks,
        });
    }
    Ok(specs)
}

/// Checks the file when the server starts.
pub fn check(config: &Config) -> anyhow::Result<()> {
    read_specs(config).map(drop)
}

/// What the administrator is shown about a node.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NodeStatus {
    pub name: String,
    pub url: String,
    /// Whether it checked in lately and may be used.
    pub healthy: bool,
    /// When it last checked in, since this server started.
    pub last_seen_at: Option<i64>,
    /// How many of the server's folders it can read.
    pub folders: usize,
    /// Conversions it offers to run at once.
    pub transcodes: u32,
    /// What it is sending now.
    pub transfers: usize,
    /// Over the last measured interval.
    pub bytes_per_second: Option<u64>,
    /// Since this server started.
    pub sent_bytes: u64,
}

#[derive(Default)]
struct Seen {
    at: Option<Instant>,
    at_ms: Option<i64>,
    leaving: bool,
    roots: Vec<String>,
    transcodes: u32,
    sent: u64,
    unmeasured: u64,
    rate: Option<u64>,
}

impl Seen {
    fn healthy(&self, now: Instant) -> bool {
        !self.leaving && self.at.is_some_and(|at| now.duration_since(at) < HEARD_WITHIN)
    }
}

/// How the client was given the file, so that it can be checked again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Signed in.
    SignedIn,
    /// By the address of an open listening session.
    Listening(String),
}

/// What an address was made for.
#[derive(Clone)]
struct Grant {
    node: usize,
    user_id: String,
    session_id: String,
    file_id: String,
    access: Access,
    convert: Option<Convert>,
    /// The stream place, if the account needed one, and where the dashboard counts it.
    held: Option<Held>,
    made: Instant,
    expires: i64,
    /// The node has asked about it.
    opened: bool,
    /// Its node has already been passed over for not asking.
    passed_over: bool,
    /// How many requests have been opened with it.
    opens: u32,
}

impl Grant {
    fn same_thing(&self, other: &Grant) -> bool {
        self.session_id == other.session_id
            && self.file_id == other.file_id
            && self.access == other.access
            && self.convert == other.convert
    }
}

struct Transfer {
    grant: Grant,
    sent: u64,
    /// The most it can have sent, whatever the node says.
    most: u64,
    seen: Instant,
    /// Counted against the limit set from outside for as long as it runs.
    _conversion: Option<Conversion>,
}

struct Signing {
    current: ticket::Key,
    previous: Option<ticket::Key>,
    made: Instant,
}

impl Signing {
    fn fresh(id: u32) -> Result<ticket::Key> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(AppError::internal)?;
        Ok(ticket::Key { id, secret })
    }

    fn replace(&mut self, keep_previous: bool) -> Result<()> {
        let next = Self::fresh(self.current.id.wrapping_add(1))?;
        let old = std::mem::replace(&mut self.current, next);
        self.previous = keep_previous.then_some(old);
        self.made = Instant::now();
        Ok(())
    }
}

/// Each node's key is its own, so that no node can make an address another takes.
fn for_node(key: &ticket::Key, name: &str) -> ticket::Key {
    ticket::Key { id: key.id, secret: *blake3::keyed_hash(&key.secret, name.as_bytes()).as_bytes() }
}

struct State {
    signing: Signing,
    seen: Vec<Seen>,
    grants: HashMap<String, Grant>,
    transfers: HashMap<String, Transfer>,
}

struct Primary {
    specs: Vec<Spec>,
    lifetime: Duration,
    state: Mutex<State>,
}

/// Nothing at all unless nodes are configured. Nothing is kept over a restart.
#[derive(Default, Clone)]
pub struct Nodes(Option<Arc<Primary>>);

/// Whether a folder is `prefix` or inside it.
fn inside<'a>(folder: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix = prefix.trim_end_matches(['/', '\\']);
    let rest = folder.strip_prefix(prefix)?;
    (rest.is_empty() || rest.starts_with(['/', '\\'])).then_some(rest)
}

/// A request for audio, as far as choosing a sender goes.
pub struct Asking<'a> {
    pub method: &'a Method,
    pub headers: &'a HeaderMap,
    pub ip: IpAddr,
}

impl Asking<'_> {
    /// Whether a redirect to `host` would take a credential with it, or couldn't be followed
    /// safely. A client that sends a header may send it again; cookies go by host name.
    fn may_go_to(&self, host: &str) -> bool {
        if self.method != Method::GET || self.headers.contains_key(header::AUTHORIZATION) {
            return false;
        }
        if !self.headers.contains_key(header::COOKIE) {
            return true;
        }
        let asked = self
            .headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<axum::http::uri::Authority>().ok());
        asked.is_some_and(|asked| !asked.host().eq_ignore_ascii_case(host))
    }
}

impl Primary {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets what has run out, and replaces the signing secret when it is time.
    fn sweep(&self, state: &mut State) -> Result<()> {
        let (now, unix) = (Instant::now(), now_ms() / 1000);
        state.grants.retain(|_, grant| grant.expires > unix);
        state.transfers.retain(|_, t| now.duration_since(t.seen) < UNREPORTED);
        if state.signing.made.elapsed() >= self.lifetime.max(ROTATE_EVERY) {
            state.signing.replace(true)?;
        }
        Ok(())
    }

    fn load(state: &State, node: usize, converting: bool) -> usize {
        let now = Instant::now();
        let wanted = |convert: Option<Convert>| !converting || convert.is_some();
        let sending =
            state.transfers.values().filter(|t| t.grant.node == node && wanted(t.grant.convert)).count();
        let coming = state
            .grants
            .values()
            .filter(|g| g.node == node && !g.opened && wanted(g.convert))
            .filter(|g| now.duration_since(g.made) < ON_ITS_WAY)
            .count();
        sending + coming
    }

    /// The node to send to: among those that can, the ones for the client's network or else
    /// those for anyone, and of those the least busy.
    fn choose(
        &self,
        state: &State,
        root: &str,
        ip: IpAddr,
        converting: bool,
        avoid: &HashSet<usize>,
    ) -> Option<usize> {
        let (now, ip) = (Instant::now(), ip.to_canonical());
        let able: Vec<usize> = (0..self.specs.len())
            .filter(|at| !avoid.contains(at))
            .filter(|&at| {
                let seen = &state.seen[at];
                seen.healthy(now)
                    && seen.roots.iter().any(|prefix| inside(root, prefix).is_some())
                    && (!converting || Self::load(state, at, true) < seen.transcodes as usize)
            })
            .collect();
        let near = |at: &usize| self.specs[*at].networks.iter().any(|net| net.contains(&ip));
        let anyone = |at: &usize| self.specs[*at].networks.is_empty();
        let mut pool: Vec<usize> = able.iter().copied().filter(near).collect();
        if pool.is_empty() {
            pool = able.into_iter().filter(anyone).collect();
        }
        pool.into_iter().min_by_key(|&at| (Self::load(state, at, false), state.seen[at].sent))
    }

    /// Remembers a grant and returns the address for it.
    fn grant(&self, state: &mut State, grant: Grant) -> String {
        let id = new_id();
        let claims = ticket::Claims {
            node: self.specs[grant.node].name.clone(),
            grant: id.clone(),
            file: grant.file_id.clone(),
            expires: grant.expires,
        };
        let key = for_node(&state.signing.current, &claims.node);
        let spec = &self.specs[grant.node];
        let address = format!("{}/media/{}", spec.url, ticket::sign(&key, &claims));
        let mut own: Vec<(Instant, String)> = state
            .grants
            .iter()
            .filter(|(_, g)| g.session_id == grant.session_id)
            .map(|(id, g)| (g.made, id.clone()))
            .collect();
        if own.len() >= GRANTS_EACH {
            own.sort();
            for (_, old) in own.iter().take(own.len() + 1 - GRANTS_EACH) {
                state.grants.remove(old);
            }
        }
        state.grants.insert(id, grant);
        address
    }
}

impl Nodes {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let specs = read_specs(config)?;
        if specs.is_empty() {
            return Ok(Self(None));
        }
        let signing = Signing {
            current: Signing::fresh(1).map_err(|_| anyhow::anyhow!("no secure randomness"))?,
            previous: None,
            made: Instant::now(),
        };
        let seen = specs.iter().map(|_| Seen::default()).collect();
        let state = State { signing, seen, grants: HashMap::new(), transfers: HashMap::new() };
        let lifetime = Duration::from_secs(config.node_url_seconds);
        Ok(Self(Some(Arc::new(Primary { specs, lifetime, state: Mutex::new(state) }))))
    }

    /// The origins a browser must be allowed to play from.
    pub fn origins(&self) -> Vec<String> {
        let specs = self.0.iter().flat_map(|primary| &primary.specs);
        let mut origins: Vec<String> = specs.map(|spec| spec.origin.clone()).collect();
        origins.sort();
        origins.dedup();
        origins
    }

    pub fn status(&self) -> Vec<NodeStatus> {
        let Some(primary) = &self.0 else { return Vec::new() };
        let state = primary.state();
        let now = Instant::now();
        primary
            .specs
            .iter()
            .zip(&state.seen)
            .enumerate()
            .map(|(at, (spec, seen))| {
                let healthy = seen.healthy(now);
                NodeStatus {
                    name: spec.name.clone(),
                    url: spec.url.clone(),
                    healthy,
                    last_seen_at: seen.at_ms,
                    folders: seen.roots.len(),
                    transcodes: seen.transcodes,
                    transfers: state.transfers.values().filter(|t| t.grant.node == at).count(),
                    bytes_per_second: seen.rate.filter(|_| healthy),
                    sent_bytes: seen.sent,
                }
            })
            .collect()
    }

    /// Turns what each node sent since the last call into a rate.
    pub fn measure(&self, over: Duration) {
        let Some(primary) = &self.0 else { return };
        let millis = u64::try_from(over.as_millis()).unwrap_or(u64::MAX).max(1);
        for seen in &mut primary.state().seen {
            seen.rate = Some(seen.unmeasured.saturating_mul(1000) / millis);
            seen.unmeasured = 0;
        }
    }

    /// Ends every address in use and signs with a new secret.
    pub fn rotate(&self) -> Result<()> {
        let Some(primary) = &self.0 else {
            return Err(AppError::not_found("no_nodes", "No streaming nodes are configured."));
        };
        let mut state = primary.state();
        state.signing.replace(false)?;
        state.grants.clear();
        Ok(())
    }
}

/// The audio that is asked for, which the caller has checked may be had.
pub struct Wanted<'a> {
    pub file: &'a FileLocation,
    pub file_id: &'a str,
    pub access: Access,
    pub convert: Option<Convert>,
}

/// A redirect that sends what is wanted from a node, or `None` when this server should send
/// it itself. The caller has done every check, and taken the stream place.
pub fn hand_over(
    app: &App,
    viewer: &Viewer,
    asking: &Asking<'_>,
    held: Option<&Held>,
    wanted: Wanted<'_>,
) -> Option<Response> {
    let Wanted { file, file_id, access, convert } = wanted;
    let primary = app.nodes.0.as_ref()?;
    if asking.method != Method::GET || asking.headers.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let limits = app.instance.settings().limits;
    // One queue paces everything this server sends, which nodes would go round.
    if file.provider != "local"
        || limits.max_bytes_per_second.is_some()
        || app.instance.check_transfer().is_err()
    {
        return None;
    }
    let mut state = primary.state();
    primary.sweep(&mut state).ok()?;
    let mut grant = Grant {
        node: 0,
        user_id: viewer.user_id.clone(),
        session_id: viewer.session_id.clone(),
        file_id: file_id.to_owned(),
        access,
        convert,
        held: held.cloned(),
        made: Instant::now(),
        expires: now_ms() / 1000 + i64::try_from(primary.lifetime.as_secs()).ok()?,
        opened: false,
        passed_over: false,
        opens: 0,
    };
    // A node that was sent this and never asked about it could not be reached.
    // Its address keeps working, as a player may only have asked twice at once.
    let mut avoid = HashSet::new();
    for old in state.grants.values_mut() {
        if !old.opened && !old.passed_over && old.same_thing(&grant) {
            old.passed_over = true;
            avoid.insert(old.node);
        }
    }
    grant.node = primary.choose(&state, &file.root, asking.ip, convert.is_some(), &avoid)?;
    if !asking.may_go_to(&primary.specs[grant.node].host) {
        return None;
    }
    let address = HeaderValue::from_str(&primary.grant(&mut state, grant)).ok()?;
    let headers =
        [(header::LOCATION, address), (header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    Some((StatusCode::TEMPORARY_REDIRECT, headers).into_response())
}

/// Whether what a grant was made for may still be sent, and where the file is now.
async fn allowed(app: &App, grant: &Grant) -> Result<(Viewer, FileLocation)> {
    if let Some(suspension) = &app.instance.settings().suspension {
        return Err(AppError::suspended(suspension.message.as_deref()));
    }
    app.instance.check_transfer()?;
    // A limit set since the address was made: only this server's own queue can keep to it.
    if app.instance.settings().limits.max_bytes_per_second.is_some() {
        return Err(gone());
    }
    if grant.held.as_ref().is_some_and(Held::cut) {
        return Err(AppError::conflict("stream_limit", "This account is playing too many things at once."));
    }
    let viewer = match &grant.access {
        Access::SignedIn => {
            app.auth.viewer_of(&grant.session_id).await?.ok_or_else(AppError::unauthorized)?
        }
        Access::Listening(id) => listening::recording(&app.db, &app.auth, id).await?.0,
    };
    if viewer.user_id != grant.user_id {
        return Err(AppError::unauthorized());
    }
    let file = catalog::file_location(&app.db.read, &viewer, &grant.file_id).await?;
    Ok((viewer, file))
}

/// What `open` needs to know about a file.
async fn facts(app: &App, file: &FileLocation) -> Result<(u64, String)> {
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = shelfphonic_storage::ObjectKey::new(file.path.clone()).map_err(AppError::internal)?;
    let meta = storage.stat(&key).await.map_err(storage_error)?;
    Ok((meta.size, delivery::etag(&meta)))
}

fn gone() -> AppError {
    AppError::not_found("address_gone", "This address has ended. Ask for the file again.")
}

/// A node asks about a request it has had.
async fn open(app: &App, node: usize, ticket: &str) -> Result<wire::Opened> {
    let primary = app.nodes.0.as_ref().ok_or_else(gone)?;
    let grant = {
        let mut state = primary.state();
        primary.sweep(&mut state)?;
        let name = &primary.specs[node].name;
        let signing = &state.signing;
        let keys: Vec<ticket::Key> =
            std::iter::once(&signing.current).chain(&signing.previous).map(|k| for_node(k, name)).collect();
        let claims = ticket::verify(&keys, ticket, now_ms() / 1000).map_err(|_| gone())?;
        let grant = state.grants.get_mut(&claims.grant).ok_or_else(gone)?;
        if grant.node != node || claims.node != *name || grant.file_id != claims.file {
            return Err(gone());
        }
        grant.opened = true;
        grant.opens = grant.opens.saturating_add(1);
        if grant.convert.is_some() && grant.opens > CONVERSIONS_PER_GRANT {
            return Err(gone());
        }
        (claims.grant, grant.clone())
    };
    let (id, mut grant) = grant;
    let (viewer, file) = allowed(app, &grant).await?;
    // Each request takes its place again, so that a limit set or lowered since counts.
    if let Some(held) = &grant.held
        && held.claimed()
        && viewer.max_streams().is_some()
    {
        let held = app.streams.claim(&viewer, held.thing())?;
        grant.held = Some(held.clone());
        if let Some(kept) = primary.state().grants.get_mut(&id) {
            kept.held = Some(held);
        }
    }
    let (size, etag) = facts(app, &file).await?;
    let conversion = match grant.convert {
        None => None,
        Some(convert) => {
            if matches!(convert, Convert::Segment { .. }) {
                let state = primary.state();
                let running = state.transfers.values().filter(|t| {
                    t.grant.user_id == grant.user_id
                        && matches!(t.grant.convert, Some(Convert::Segment { .. }))
                });
                if running.count() >= SEGMENTS_EACH {
                    return Err(AppError::busy());
                }
            }
            Some(app.instance.conversion().ok_or_else(AppError::busy)?)
        }
    };
    if let Some(held) = &grant.held {
        held.carries(&Media::file(&file, grant.convert.is_some()));
    }
    let transfer = new_id();
    let opened = wire::Opened {
        transfer: transfer.clone(),
        root: file.root,
        path: file.path,
        format: file.format,
        size,
        etag,
        convert: grant.convert,
    };
    // What it can send at the very most, whatever the node goes on to say.
    let most = match grant.convert {
        None => size,
        Some(Convert::Segment { length_ms, .. }) => u64::try_from(length_ms / 1000)
            .unwrap_or(0)
            .saturating_add(5)
            .saturating_mul(CONVERTED_PER_SECOND)
            .min(crate::transcode::MOST),
        Some(Convert::Stream { .. }) => crate::transcode::MOST,
    };
    let entry = Transfer { grant, sent: 0, most, seen: Instant::now(), _conversion: conversion };
    let mut state = primary.state();
    let user = state.transfers.values().filter(|t| t.grant.user_id == entry.grant.user_id);
    let (mut theirs, mut same) = (0, 0);
    for other in user {
        theirs += 1;
        same += usize::from(other.grant.same_thing(&entry.grant));
    }
    if theirs >= OPEN_EACH || same >= OPEN_PER_GRANT {
        return Err(AppError::busy());
    }
    state.transfers.insert(transfer, entry);
    drop(state);
    Ok(opened)
}

/// Counts what a node says it has sent, and says what it must stop sending.
async fn report(app: &App, node: usize, report: wire::Report) -> wire::Verdict {
    let mut stop = Vec::new();
    let Some(primary) = &app.nodes.0 else { return wire::Verdict { stop } };
    let mut running = Vec::new();
    let mut total = 0;
    {
        let mut state = primary.state();
        for progress in report.transfers {
            let Some(transfer) = state.transfers.get_mut(&progress.transfer).filter(|t| t.grant.node == node)
            else {
                stop.push(progress.transfer);
                continue;
            };
            let sent = progress.sent.min(transfer.most);
            let more = sent.saturating_sub(transfer.sent);
            (transfer.sent, transfer.seen) = (transfer.sent.max(sent), Instant::now());
            if let Some(held) = &transfer.grant.held
                && more > 0
            {
                held.sent(more);
            }
            total += more;
            if progress.done {
                state.transfers.remove(&progress.transfer);
            } else {
                running.push((progress.transfer, transfer.grant.clone()));
            }
        }
        state.seen[node].sent += total;
        state.seen[node].unmeasured += total;
    }
    app.metrics.sent.fetch_add(total, std::sync::atomic::Ordering::Relaxed);
    app.instance.sent(total);
    // Several requests of one kind are asked about once.
    let mut judged: Vec<(Grant, bool)> = Vec::new();
    for (transfer, grant) in running {
        let cut = grant.held.as_ref().is_some_and(Held::cut);
        let known =
            judged.iter().find(|(other, _)| other.same_thing(&grant) && other.user_id == grant.user_id);
        let may = match known {
            Some((_, may)) => *may,
            None => {
                let may = allowed(app, &grant).await.map_err(|error| {
                    tracing::debug!(?error, "cutting off a transfer on a node");
                });
                // A lost place is the transfer's own, so it says nothing about the others.
                if !cut {
                    judged.push((grant.clone(), may.is_ok()));
                }
                may.is_ok()
            }
        };
        if cut || !may {
            primary.state().transfers.remove(&transfer);
            stop.push(transfer);
        }
    }
    wire::Verdict { stop }
}

/// Notes that a node is there, and tells it the keys to check addresses with.
fn heartbeat(app: &App, node: usize, beat: wire::Heartbeat) -> Result<wire::Welcome> {
    let primary = app.nodes.0.as_ref().ok_or_else(gone)?;
    let mut state = primary.state();
    let seen = &mut state.seen[node];
    (seen.at, seen.at_ms) = (Some(Instant::now()), Some(now_ms()));
    (seen.roots, seen.transcodes, seen.leaving) = (beat.roots, beat.transcodes.min(64), beat.leaving);
    primary.sweep(&mut state)?;
    let name = primary.specs[node].name.clone();
    let sent = |key: &ticket::Key| {
        let key = for_node(key, &name);
        wire::SentKey { id: key.id, secret: blake3::Hash::from_bytes(key.secret).to_hex().to_string() }
    };
    let key = sent(&state.signing.current);
    let previous = state.signing.previous.as_ref().map(sent);
    Ok(wire::Welcome { name, key, previous })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, networks: &[&str]) -> Spec {
        Spec {
            name: name.into(),
            url: format!("https://{name}.example.com"),
            origin: format!("https://{name}.example.com"),
            host: format!("{name}.example.com"),
            token: String::new(),
            networks: networks.iter().map(|n| n.parse().unwrap()).collect(),
        }
    }

    fn primary(specs: Vec<Spec>) -> Primary {
        let seen = specs
            .iter()
            .map(|_| Seen { at: Some(Instant::now()), roots: vec!["/books".into()], ..Seen::default() })
            .collect();
        let signing = Signing { current: Signing::fresh(1).unwrap(), previous: None, made: Instant::now() };
        let state = State { signing, seen, grants: HashMap::new(), transfers: HashMap::new() };
        Primary { specs, lifetime: Duration::from_secs(60), state: Mutex::new(state) }
    }

    #[test]
    fn a_folder_is_covered_by_itself_and_what_is_above_it() {
        assert_eq!(inside("/books", "/books"), Some(""));
        assert_eq!(inside("/books/a", "/books/"), Some("/a"));
        assert_eq!(inside(r"C:\books\a", r"C:\books"), Some(r"\a"));
        assert_eq!(inside("/books-old", "/books"), None);
        assert_eq!(inside("/", "/books"), None);
    }

    #[test]
    fn clients_get_their_region_or_the_nodes_for_anyone() {
        let primary =
            primary(vec![spec("lan", &["192.168.0.0/16"]), spec("eu", &["2001:db8::/32"]), spec("any", &[])]);
        let mut state = primary.state();
        let none = HashSet::new();
        let choose = |state: &State, ip: &str, avoid: &HashSet<usize>| {
            primary.choose(state, "/books/x", ip.parse().unwrap(), false, avoid)
        };
        assert_eq!(choose(&state, "192.168.1.5", &none), Some(0));
        assert_eq!(choose(&state, "::ffff:192.168.1.5", &none), Some(0));
        assert_eq!(choose(&state, "2001:db8::7", &none), Some(1));
        assert_eq!(choose(&state, "203.0.113.9", &none), Some(2));
        // Without its own, a region falls back to the nodes for anyone, never to another's.
        assert_eq!(choose(&state, "192.168.1.5", &HashSet::from([0])), Some(2));
        state.seen[2].leaving = true;
        assert_eq!(choose(&state, "203.0.113.9", &none), None);
        // A folder the node can't read, and conversions it doesn't offer.
        assert_eq!(primary.choose(&state, "/other", "192.168.1.5".parse().unwrap(), false, &none), None);
        assert_eq!(primary.choose(&state, "/books", "192.168.1.5".parse().unwrap(), true, &none), None);
        state.seen[0].at = Instant::now().checked_sub(HEARD_WITHIN);
        assert_eq!(choose(&state, "192.168.1.5", &none), None);
    }

    #[test]
    fn a_credential_never_goes_to_a_node() {
        let may = |method: Method, headers: &[(header::HeaderName, &str)]| {
            let headers: HeaderMap =
                headers.iter().map(|(n, v)| (n.clone(), HeaderValue::from_str(v).unwrap())).collect();
            let ip = IpAddr::from([127, 0, 0, 1]);
            Asking { method: &method, headers: &headers, ip }.may_go_to("eu.example.com")
        };
        assert!(may(Method::GET, &[]));
        assert!(!may(Method::HEAD, &[]));
        assert!(!may(Method::GET, &[(header::AUTHORIZATION, "Bearer x")]));
        let cookie = (header::COOKIE, "shelfphonic_access=x");
        assert!(may(Method::GET, &[cookie.clone(), (header::HOST, "books.example.com")]));
        // Cookies go by host name, whatever the port.
        assert!(!may(Method::GET, &[cookie.clone(), (header::HOST, "EU.example.com:8443")]));
        assert!(!may(Method::GET, &[cookie]), "nothing to compare with");
    }
}
