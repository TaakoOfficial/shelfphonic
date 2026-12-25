//! Tells addresses that an administrator gave about things that happen. See ADR 0033. Each
//! event is also offered to the plugins approved for it.
//!
//! [`Webhooks::emit`] writes a delivery for each webhook that asked and returns: nothing is
//! sent while it waits. What is waiting is in the database, so a restart loses none of it.
//! Each webhook's deliveries are sent by a task of its own, so that a slow receiver delays
//! only itself. Events for plugins are only held in memory.

use crate::db;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::db::Json;
use aws_lc_rs::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shelfphonic_storage::{Outbound, OutboundError};
use sqlx::FromRow;
use tokio::sync::{Notify, mpsc};
use url::Url;
use utoipa::ToSchema;

use crate::App;
use crate::config::Config;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::plugins;
use crate::secrets::Secrets;

const MAX_WEBHOOKS: i64 = 20;
/// Announcements one person can set off in an hour, so that asking and withdrawing over and
/// over can't flood a receiver or crowd out other events.
const PER_PERSON: u32 = 10;
const HOUR: Duration = Duration::from_secs(3600);
const MAX_NAME: usize = 100;
const MAX_URL: usize = 2048;
/// Events not yet handed to plugins, and deliveries waiting for one webhook.
const EVENTS_WAITING: usize = 256;
const DELIVERIES_WAITING: i64 = 100;
/// A delivery this old is no longer news, and is dropped. It also bounds what a restored
/// backup sends again.
const GOOD_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// Waits before the second and third attempts.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
const TIMEOUT: Duration = Duration::from_secs(10);
/// Of an answer, which is read and thrown away.
const MAX_ANSWER: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum Event {
    #[serde(rename = "books.added")]
    BooksAdded,
    #[serde(rename = "scan.finished")]
    ScanFinished,
    #[serde(rename = "request.created")]
    RequestCreated,
    #[serde(rename = "request.answered")]
    RequestAnswered,
    #[serde(rename = "backup.failed")]
    BackupFailed,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Self::BooksAdded => "books.added",
            Self::ScanFinished => "scan.finished",
            Self::RequestCreated => "request.created",
            Self::RequestAnswered => "request.answered",
            Self::BackupFailed => "backup.failed",
        }
    }
}

/// How the latest attempt went.
#[derive(Debug, Serialize, ToSchema)]
pub struct Delivery {
    pub at: i64,
    /// The event's name, or `test`.
    pub event: String,
    pub ok: bool,
    /// What the receiver answered, if it did.
    pub status: Option<i64>,
    /// Why it failed.
    pub error: Option<String>,
    /// Which attempt this was, from 1.
    pub attempts: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Webhook {
    pub id: String,
    pub name: String,
    /// The scheme and host of the address. The rest may hold a token, so it is not shown.
    /// Null if it can no longer be read and has to be entered again.
    pub address: Option<String>,
    pub events: Vec<Event>,
    pub enabled: bool,
    pub created_at: i64,
    pub last_delivery: Option<Delivery>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    name: String,
    url: Vec<u8>,
    secret: Vec<u8>,
    events: Json<Vec<Event>>,
    enabled: bool,
    created_at: i64,
    last_at: Option<i64>,
    last_event: Option<String>,
    last_ok: Option<bool>,
    last_status: Option<i64>,
    last_error: Option<String>,
    last_attempts: Option<i64>,
}

#[derive(Default)]
pub struct Change {
    pub name: Option<String>,
    pub url: Option<String>,
    pub events: Option<Vec<Event>>,
    pub enabled: Option<bool>,
}

/// One thing to be told to one webhook.
#[derive(FromRow)]
struct Job {
    #[sqlx(rename = "id")]
    delivery: String,
    event: String,
    body: String,
    attempts: i64,
    created_at: i64,
}

struct Emitted {
    event: Event,
    at: i64,
    data: Value,
}

struct Attempt {
    status: Option<u16>,
    error: Option<String>,
    /// Whether trying again might help.
    again: bool,
}

pub struct Webhooks {
    db: Db,
    /// Says that there is something new to send.
    wake: Arc<Notify>,
    secrets: Secrets,
    outbound: Outbound,
    events: mpsc::Sender<Emitted>,
    /// Taken by the task that hands events to plugins.
    receiver: Mutex<Option<mpsc::Receiver<Emitted>>>,
    /// What each person has set off since when.
    set_off: Mutex<HashMap<String, (Instant, u32)>>,
}

/// Counts one more for `user_id` and says whether it is still within the allowance.
fn allowed(set_off: &mut HashMap<String, (Instant, u32)>, user_id: &str) -> bool {
    let entry = set_off.entry(user_id.to_owned()).or_insert((Instant::now(), 0));
    if entry.0.elapsed() >= HOUR {
        *entry = (Instant::now(), 0);
    }
    entry.1 = entry.1.saturating_add(1);
    entry.1 <= PER_PERSON
}

fn not_found() -> AppError {
    AppError::not_found("webhook_not_found", "That webhook does not exist.")
}

fn url_owner(id: &str) -> String {
    format!("webhook-url:{id}")
}

fn secret_owner(id: &str) -> String {
    format!("webhook-secret:{id}")
}

/// A signing secret, marked with what it is for.
pub fn new_secret(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(AppError::internal)?;
    Ok(format!("{prefix}{}", blake3::Hash::from(bytes).to_hex()))
}

/// `sha256=` and the HMAC of the timestamp, a dot and the body.
pub fn signature(secret: &str, timestamp: i64, body: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, format!("{timestamp}.{body}").as_bytes());
    let hex: String = tag.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256={hex}")
}

pub fn shown(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    let port = url.port().map(|port| format!(":{port}")).unwrap_or_default();
    let more = if url.path() == "/" && url.query().is_none() { "" } else { "/…" };
    Some(format!("{}://{host}{port}{more}", url.scheme()))
}

fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(AppError::invalid("invalid_name", "Give it a name of up to 100 characters."));
    }
    Ok(name)
}

fn check_events(events: &[Event]) -> Result<Vec<Event>> {
    let mut chosen: Vec<Event> = Vec::new();
    for event in events {
        if !chosen.contains(event) {
            chosen.push(*event);
        }
    }
    if chosen.is_empty() {
        return Err(AppError::invalid("no_events", "Choose at least one thing to be told about."));
    }
    Ok(chosen)
}

impl Webhooks {
    pub fn new(config: &Config, db: Db) -> anyhow::Result<Self> {
        let (events, receiver) = mpsc::channel(EVENTS_WAITING);
        Ok(Self {
            db,
            wake: Arc::default(),
            secrets: Secrets::new(&config.secrets_key_path())?,
            outbound: Outbound::new(config.webhook_networks()?),
            events,
            receiver: Mutex::new(Some(receiver)),
            set_off: Mutex::default(),
        })
    }

    /// As [`Webhooks::emit`], for what anyone signed in can cause as often as they like.
    pub async fn emit_for(&self, user_id: &str, event: Event, data: Value) {
        let within = allowed(&mut self.set_off.lock().unwrap_or_else(PoisonError::into_inner), user_id);
        if within {
            self.emit(event, data).await;
        }
    }

    /// Never fails and never waits for a receiver: whatever caused the event carries on
    /// regardless. Must not be called while a write transaction is open.
    pub async fn emit(&self, event: Event, data: Value) {
        let at = now_ms();
        if let Err(error) = self.keep(event, at, &data).await {
            tracing::error!(event = event.name(), %error, "cannot queue a webhook event");
        }
        if self.events.try_send(Emitted { event, at, data }).is_err() {
            tracing::warn!(event = event.name(), "too many events are waiting for plugins; one was dropped");
        }
    }

    /// Writes down a delivery for each webhook that asked to be told.
    async fn keep(&self, event: Event, at: i64, data: &Value) -> sqlx::Result<()> {
        let hooks: Vec<Subscription> =
            db::query_as("SELECT id, events FROM webhooks WHERE enabled").fetch_all(&self.db.read).await?;
        for (id, _) in hooks.iter().filter(|(_, wanted)| wanted.0.contains(&event)) {
            let delivery = new_id();
            let body = payload(&delivery, event.name(), at, data);
            let added = db::query(
                "INSERT INTO webhook_deliveries (id, webhook_id, event, body, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5
                 WHERE (SELECT COUNT(*) FROM webhook_deliveries WHERE webhook_id = ?2) < ?6",
            )
            .bind(&delivery)
            .bind(id)
            .bind(event.name())
            .bind(body)
            .bind(at)
            .bind(DELIVERIES_WAITING)
            .execute(&self.db.write)
            .await?;
            if added.rows_affected() == 0 {
                tracing::warn!(webhook = %id, "too many deliveries are waiting; one was dropped");
            }
        }
        self.wake.notify_one();
        Ok(())
    }

    fn check_url(&self, address: &str) -> Result<String> {
        let address = address.trim();
        let url = if address.len() > MAX_URL {
            Err(OutboundError::BadAddress)
        } else {
            self.outbound.check_resource(address)
        };
        url.map(String::from).map_err(|error| match error {
            OutboundError::NotAllowed(host) => AppError::invalid(
                "address_not_allowed",
                format!(
                    "Connecting to {host} isn't allowed. A private address has to be listed in \
                     SHELFPHONIC_WEBHOOK_ALLOW."
                ),
            ),
            _ => AppError::invalid(
                "invalid_address",
                "Enter an address that begins with https:// or http://, without a user name.",
            ),
        })
    }

    fn open(&self, sealed: &[u8], owner: &str) -> Option<String> {
        String::from_utf8(self.secrets.open(sealed, owner)?).ok()
    }

    fn view(&self, row: Row) -> Webhook {
        Webhook {
            address: self.open(&row.url, &url_owner(&row.id)).and_then(|url| shown(&url)),
            last_delivery: row.last_at.map(|at| Delivery {
                at,
                event: row.last_event.unwrap_or_default(),
                ok: row.last_ok.unwrap_or_default(),
                status: row.last_status,
                error: row.last_error,
                attempts: row.last_attempts.unwrap_or(1),
            }),
            id: row.id,
            name: row.name,
            events: row.events.0,
            enabled: row.enabled,
            created_at: row.created_at,
        }
    }
}

async fn load(app: &App, id: &str) -> Result<Row> {
    db::query_as("SELECT * FROM webhooks WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.db.read)
        .await?
        .ok_or_else(not_found)
}

pub async fn list(app: &App) -> Result<Vec<Webhook>> {
    let rows: Vec<Row> =
        db::query_as("SELECT * FROM webhooks ORDER BY created_at, id").fetch_all(&app.db.read).await?;
    Ok(rows.into_iter().map(|row| app.webhooks.view(row)).collect())
}

pub async fn get(app: &App, id: &str) -> Result<Webhook> {
    Ok(app.webhooks.view(load(app, id).await?))
}

/// Returns the new entry and its signing secret, which is never shown again.
pub async fn create(app: &App, name: &str, url: &str, events: &[Event]) -> Result<(Webhook, String)> {
    let hooks = &app.webhooks;
    let (name, url, events) = (check_name(name)?, hooks.check_url(url)?, check_events(events)?);
    let (id, secret) = (new_id(), new_secret("whsec_")?);
    let sealed_url = hooks.secrets.seal(url.as_bytes(), &url_owner(&id)).map_err(AppError::internal)?;
    let sealed = hooks.secrets.seal(secret.as_bytes(), &secret_owner(&id)).map_err(AppError::internal)?;
    let added = db::query(
        "INSERT INTO webhooks (id, name, url, secret, events, enabled, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, TRUE, ?6 WHERE (SELECT COUNT(*) FROM webhooks) < ?7",
    )
    .bind(&id)
    .bind(name)
    .bind(sealed_url)
    .bind(sealed)
    .bind(serde_json::to_string(&events).map_err(AppError::internal)?)
    .bind(now_ms())
    .bind(MAX_WEBHOOKS)
    .execute(&app.db.write)
    .await?;
    if added.rows_affected() == 0 {
        return Err(AppError::conflict("too_many_webhooks", "There can be 20 webhooks. Remove one first."));
    }
    Ok((get(app, &id).await?, secret))
}

pub async fn update(app: &App, id: &str, change: Change) -> Result<Webhook> {
    let hooks = &app.webhooks;
    let name = change.name.as_deref().map(check_name).transpose()?;
    let url = match change.url.as_deref() {
        Some(url) => Some(
            hooks
                .secrets
                .seal(hooks.check_url(url)?.as_bytes(), &url_owner(id))
                .map_err(AppError::internal)?,
        ),
        None => None,
    };
    let events = change.events.as_deref().map(check_events).transpose()?;
    let events =
        events.map(|events| serde_json::to_string(&events)).transpose().map_err(AppError::internal)?;
    // How the old address did says nothing about a new one.
    let done = db::query(
        "UPDATE webhooks SET name = COALESCE(?2, name), url = COALESCE(?3, url),
                events = COALESCE(?4, events), enabled = COALESCE(?5, enabled),
                last_at = CASE WHEN ?3 IS NULL THEN last_at END
         WHERE id = ?1",
    )
    .bind(id)
    .bind(name)
    .bind(url)
    .bind(events)
    .bind(change.enabled)
    .execute(&app.db.write)
    .await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    get(app, id).await
}

/// Replaces the signing secret and returns the new one, which is never shown again.
pub async fn renew_secret(app: &App, id: &str) -> Result<String> {
    let secret = new_secret("whsec_")?;
    let sealed =
        app.webhooks.secrets.seal(secret.as_bytes(), &secret_owner(id)).map_err(AppError::internal)?;
    let done = db::query("UPDATE webhooks SET secret = ? WHERE id = ?")
        .bind(sealed)
        .bind(id)
        .execute(&app.db.write)
        .await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(secret) }
}

pub async fn remove(app: &App, id: &str) -> Result<()> {
    let done = db::query("DELETE FROM webhooks WHERE id = ?").bind(id).execute(&app.db.write).await?;
    if done.rows_affected() == 0 { Err(not_found()) } else { Ok(()) }
}

fn payload(delivery: &str, event: &str, at: i64, data: &Value) -> String {
    json!({ "id": delivery, "event": event, "created_at": at, "data": data }).to_string()
}

/// Sends once, now, and says how it went. Works for a webhook that is turned off too.
pub async fn test(app: &App, id: &str) -> Result<Webhook> {
    let row = load(app, id).await?;
    let delivery = new_id();
    let body = payload(&delivery, "test", now_ms(), &json!({}));
    let job = Job { delivery, event: "test".into(), body, attempts: 0, created_at: now_ms() };
    let attempt = send(app, &row, &job).await;
    record(app, id, &job, &attempt, 1).await?;
    get(app, id).await
}

async fn send(app: &App, row: &Row, job: &Job) -> Attempt {
    let hooks = &app.webhooks;
    let failed = |error: &str, again| Attempt { status: None, error: Some(error.to_owned()), again };
    let (Some(url), Some(secret)) =
        (hooks.open(&row.url, &url_owner(&row.id)), hooks.open(&row.secret, &secret_owner(&row.id)))
    else {
        return failed(
            "The stored address or secret can no longer be read. Enter the address again and \
             renew the secret.",
            false,
        );
    };
    let timestamp = now_ms() / 1000;
    let request = http::Request::post(url.as_str())
        .header("content-type", "application/json")
        .header("user-agent", "Shelfphonic")
        .header("x-shelfphonic-event", job.event.as_str())
        .header("x-shelfphonic-delivery", job.delivery.as_str())
        .header("x-shelfphonic-timestamp", timestamp)
        .header("x-shelfphonic-signature", signature(&secret, timestamp, &job.body))
        .body(job.body.clone().into_bytes());
    let Ok(request) = request else { return failed("The address can't be used.", false) };
    match hooks.outbound.exchange(request, MAX_ANSWER, TIMEOUT).await {
        Ok(answer) => {
            let status = answer.status();
            let error = if status.is_success() {
                None
            } else if status.is_redirection() {
                Some(format!("It answered with status {}. Redirects are not followed.", status.as_u16()))
            } else {
                Some(format!("It answered with status {}.", status.as_u16()))
            };
            let again = status.is_server_error() || matches!(status.as_u16(), 408 | 429);
            Attempt { status: Some(status.as_u16()), error, again }
        }
        // The resolver refuses names that lead somewhere private, inside a client error.
        Err(error @ OutboundError::Client(_)) if !format!("{error:?}").contains("NotAllowed") => {
            failed("The address could not be reached.", true)
        }
        Err(OutboundError::Slow) => failed("It did not answer within 10 seconds.", true),
        Err(OutboundError::TooLarge) => failed("Its answer was too large.", false),
        Err(_) => failed(
            "Connecting there isn't allowed. A private address has to be listed in \
             SHELFPHONIC_WEBHOOK_ALLOW, and plain http only reaches listed ones.",
            false,
        ),
    }
}

async fn record(app: &App, id: &str, job: &Job, attempt: &Attempt, number: i64) -> Result<()> {
    db::query(
        "UPDATE webhooks SET last_at = ?, last_event = ?, last_ok = ?, last_status = ?,
                last_error = ?, last_attempts = ?
         WHERE id = ?",
    )
    .bind(now_ms())
    .bind(&job.event)
    .bind(attempt.error.is_none())
    .bind(attempt.status.map(i64::from))
    .bind(&attempt.error)
    .bind(number)
    .bind(id)
    .execute(&app.db.write)
    .await?;
    Ok(())
}

/// What to do after looking at a webhook's queue.
enum Next {
    /// There may be more to send.
    Again,
    /// The same delivery, after this long.
    After(Duration),
    Empty,
    Stop,
}

async fn discard(app: &App, delivery: &str) -> Result<()> {
    db::query("DELETE FROM webhook_deliveries WHERE id = ?").bind(delivery).execute(&app.db.write).await?;
    Ok(())
}

/// One attempt at the oldest delivery of one webhook.
async fn step(app: &Arc<App>, id: &str) -> Result<Next> {
    if app.jobs.is_stopping() {
        return Ok(Next::Stop);
    }
    let job: Option<Job> = db::query_as(
        "SELECT id, event, body, attempts, created_at FROM webhook_deliveries
         WHERE webhook_id = ? ORDER BY created_at, id LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&app.db.read)
    .await?;
    let Some(job) = job else { return Ok(Next::Empty) };
    // Read each time: it may have been changed, turned off or removed.
    let row = load(app, id).await?;
    if !row.enabled {
        db::query("DELETE FROM webhook_deliveries WHERE webhook_id = ?")
            .bind(id)
            .execute(&app.db.write)
            .await?;
        return Ok(Next::Empty);
    }
    // All its attempts may have been used by runs that ended without saying how they went.
    if job.attempts > RETRY_AFTER.len() as i64 || now_ms() - job.created_at > GOOD_FOR_MS {
        discard(app, &job.delivery).await?;
        return Ok(Next::Again);
    }
    // Held until the outcome is written down, which a shutdown waits for.
    let _sending = app.sending.clone().read_owned().await;
    let number = job.attempts + 1;
    // Counted before it is made, so that one that brings the server down is not tried for ever.
    db::query("UPDATE webhook_deliveries SET attempts = ? WHERE id = ?")
        .bind(number)
        .bind(&job.delivery)
        .execute(&app.db.write)
        .await?;
    let attempt = send(app, &row, &job).await;
    if let Some(error) = &attempt.error {
        tracing::warn!(webhook = %id, event = job.event, attempt = number, %error, "webhook delivery failed");
    }
    let wait = usize::try_from(number - 1).ok().and_then(|n| RETRY_AFTER.get(n));
    let wait = wait.filter(|_| attempt.error.is_some() && attempt.again);
    if wait.is_none() {
        discard(app, &job.delivery).await?;
    }
    record(app, id, &job, &attempt, number).await?;
    Ok(wait.map_or(Next::Again, |wait| Next::After(*wait)))
}

/// Empties one webhook's queue each time it is told there is something in it.
async fn deliver(app: Weak<App>, id: String, mut signals: mpsc::Receiver<()>) {
    while signals.recv().await.is_some() {
        loop {
            let next = {
                let Some(app) = app.upgrade() else { return };
                step(&app, &id).await
            };
            match next {
                Ok(Next::Again) => {}
                Ok(Next::After(wait)) => tokio::time::sleep(wait).await,
                Ok(Next::Empty) => break,
                Ok(Next::Stop) => return,
                Err(error) => {
                    tracing::warn!(webhook = %id, %error, "cannot send a webhook delivery");
                    break;
                }
            }
        }
    }
}

/// A webhook's id and what it asked for.
type Subscription = (String, Json<Vec<Event>>);

/// Hands events to the plugins approved to be told of them, each through its own queue.
async fn hand_to_plugins(app: Weak<App>, mut events: mpsc::Receiver<Emitted>) {
    while let Some(emitted) = events.recv().await {
        let Some(app) = app.upgrade() else { return };
        plugins::deliver_events(&app, emitted.event.name(), emitted.at, &emitted.data).await;
    }
}

/// Starts a task for each webhook that has something waiting, beginning with what an earlier
/// run left.
pub async fn work(app: Weak<App>) {
    let Some(strong) = app.upgrade() else { return };
    let receiver = strong.webhooks.receiver.lock().ok().and_then(|mut receiver| receiver.take());
    let wake = strong.webhooks.wake.clone();
    drop(strong);
    let Some(events) = receiver else { return };
    tokio::spawn(hand_to_plugins(app.clone(), events));
    let mut queues: HashMap<String, mpsc::Sender<()>> = HashMap::new();
    loop {
        let found = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            let all: sqlx::Result<Vec<String>> =
                db::query_scalar("SELECT id FROM webhooks").fetch_all(&app.db.read).await;
            let waiting: sqlx::Result<Vec<String>> =
                db::query_scalar("SELECT DISTINCT webhook_id FROM webhook_deliveries")
                    .fetch_all(&app.db.read)
                    .await;
            all.and_then(|all| Ok((all, waiting?)))
        };
        match found {
            Ok((all, waiting)) => {
                // Only for one that is gone: two tasks for one webhook would send things twice.
                queues.retain(|id, _| all.contains(id));
                for id in waiting {
                    let queue = queues.entry(id.clone()).or_insert_with(|| {
                        let (sender, signals) = mpsc::channel(1);
                        tokio::spawn(deliver(app.clone(), id.clone(), signals));
                        sender
                    });
                    // Full means that it has not yet looked since it was last told.
                    let _ = queue.try_send(());
                }
            }
            Err(error) => tracing::error!(%error, "cannot read the webhooks"),
        }
        // Also looked at now and then, in case a queue was left by a failing database.
        tokio::select! {
            () = wake.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_person_sets_off_only_so_many_in_an_hour() {
        let mut set_off = HashMap::new();
        assert!((0..PER_PERSON).all(|_| allowed(&mut set_off, "ada")));
        assert!(!allowed(&mut set_off, "ada"));
        assert!(allowed(&mut set_off, "bob"));
    }

    #[test]
    fn signs_the_time_and_the_body() {
        // Computed separately with another HMAC implementation.
        assert_eq!(
            signature("key", 5, "{}"),
            "sha256=9be615aec64f0d044b5ad6854ab1d893ec88617fb728d2149dcd3a3428e8c45d"
        );
        assert_ne!(signature("key", 5, "{}"), signature("key", 6, "{}"));
    }

    #[test]
    fn shows_only_where_an_address_leads() {
        assert_eq!(shown("https://example.com/").as_deref(), Some("https://example.com"));
        assert_eq!(
            shown("https://example.com:8443/hooks/T0K3N?key=1").as_deref(),
            Some("https://example.com:8443/…")
        );
    }
}
