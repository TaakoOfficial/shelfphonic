//! Plugins: separate services that an administrator installs by address. See ADR 0044 and
//! docs/development/plugins.md.
//!
//! No plugin code runs here. A plugin is asked things over HTTP, through [`Outbound`], with
//! signed requests, and is told only what its approved permissions name. Everything it
//! answers is hostile. Every request is made by [`Plugins::prepare`], which checks approval,
//! permission and settings every time.

use crate::db;
mod content;
mod events;
mod manifest;
mod metadata;
mod storage;
mod tools;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use shelfphonic_storage::{FetchError, Fetched, Outbound, OutboundError};
use sqlx::FromRow;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use url::Url;
use utoipa::ToSchema;

pub use events::{RunReport, run, schedule, work};
pub use manifest::{Kind, Permission, Setting, SettingType};
pub use metadata::{
    MetadataSource, PluginMatch, Unanswered, cover as metadata_cover, providers as metadata_providers,
    search as metadata_search, search_many as metadata_search_many,
};
pub use storage::{PluginStorage, key as path_key};
pub use tools::{ImportPreview, export, import};

use manifest::Manifest;

use crate::config::Config;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use crate::webhooks;

const MAX_PLUGINS: i64 = 20;
const MAX_ADDRESS: usize = 2048;
const MAX_MANIFEST: usize = 64 * 1024;
/// Of an ordinary answer.
const MAX_ANSWER: usize = 1024 * 1024;
const CALL_WITHIN: Duration = Duration::from_secs(15);
/// Requests one plugin has in hand at once.
const AT_ONCE: usize = 4;
/// How long to wait for one of those places.
const PLACE_WITHIN: Duration = Duration::from_secs(5);
/// Failures in a row before a plugin is left alone.
const FAILURES: u32 = 5;
const FIRST_REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(600);
const AGENT: &str = concat!("Shelfphonic/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting for an administrator to approve what it asks for.
    Pending,
    /// Approved and ready to be used.
    On,
    Off,
    /// A required setting has not been filled in.
    NeedsSettings,
    /// It speaks no protocol version this server does.
    Incompatible,
}

/// How the latest request to a plugin went.
#[derive(Debug, Serialize, ToSchema)]
pub struct LastCall {
    pub at: i64,
    pub operation: String,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Plugin {
    pub id: String,
    /// The plugin's own name for itself, the same across versions.
    pub plugin_key: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub kinds: Vec<Kind>,
    /// Everything it asks for. Once approved, this is what it has.
    pub permissions: Vec<Permission>,
    pub status: Status,
    /// The scheme and host of its address. The rest may hold a token.
    pub address: Option<String>,
    /// Names the description that approval would be given to.
    pub digest: String,
    pub settings: Vec<Setting>,
    /// What has been chosen. Secrets are never included.
    pub values: BTreeMap<String, Value>,
    /// Secret settings that have a value.
    pub secrets_set: Vec<String>,
    pub every_minutes: Option<u32>,
    pub export_file_name: Option<String>,
    pub created_at: i64,
    pub last_call: Option<LastCall>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    address: Vec<u8>,
    manifest: String,
    approved: Option<String>,
    enabled: bool,
    secret: Option<Vec<u8>>,
    settings: Option<Vec<u8>>,
    created_at: i64,
    last_at: Option<i64>,
    last_operation: Option<String>,
    last_ok: Option<bool>,
    last_error: Option<String>,
}

impl Row {
    /// Stored manifests were checked when they arrived, and a refresh checks them again.
    fn manifest(&self) -> Result<Manifest> {
        serde_json::from_str(&self.manifest).map_err(AppError::internal)
    }

    /// What it may be given: what was approved, as far as it still asks for it.
    fn permissions(&self, manifest: &Manifest) -> Vec<Permission> {
        let approved: Vec<Permission> =
            self.approved.as_deref().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
        manifest.permissions.iter().copied().filter(|p| approved.contains(p)).collect()
    }
}

fn not_found() -> AppError {
    AppError::not_found("plugin_not_found", "That plugin does not exist.")
}

/// What holds while the server runs, for one plugin.
struct Live {
    places: Arc<Semaphore>,
    health: Mutex<Health>,
}

#[derive(Default)]
struct Health {
    failures: u32,
    until: Option<Instant>,
    rests: u32,
}

impl Default for Live {
    fn default() -> Self {
        Self { places: Arc::new(Semaphore::new(AT_ONCE)), health: Mutex::default() }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why a plugin could not be asked, or did not answer usably.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct CallError {
    pub message: String,
    /// What the plugin said about it. It may name its own secrets or workings, so only the
    /// administrator's view of the plugin shows it.
    pub said: Option<String>,
    /// Whether trying again might help.
    pub again: bool,
    /// What it answered with, if it answered with a failure.
    pub status: Option<u16>,
}

impl CallError {
    fn in_full(&self) -> String {
        match &self.said {
            Some(said) => format!("{} {said}", self.message),
            None => self.message.clone(),
        }
    }
}

impl From<CallError> for AppError {
    fn from(error: CallError) -> Self {
        AppError::upstream("plugin_failed", error.message)
    }
}

/// A request ready to be made: who to, and signed.
struct Prepared {
    name: String,
    request: http::Request<Vec<u8>>,
    live: Arc<Live>,
}

pub struct Plugins {
    db: Db,
    secrets: Secrets,
    outbound: Outbound,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// Says that there is a new event to tell.
    wake: Arc<Notify>,
}

fn owner(what: &str, id: &str) -> String {
    format!("plugin-{what}:{id}")
}

/// `address` with more of a path.
fn below(address: &str, part: &str) -> Option<Url> {
    let mut url = Url::parse(address).ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(part);
    Some(url)
}

/// Text from a plugin, on one line and not without end.
fn tidy(value: &str, most: usize) -> Option<String> {
    let text = shelfphonic_media::text::clean(value)?;
    Some(text.chars().take(most).collect())
}

/// Reads an answer within a size.
async fn read(mut found: Fetched, most: usize) -> std::result::Result<Vec<u8>, &'static str> {
    let mut body = Vec::new();
    while let Some(piece) = found.chunk().await.map_err(|_| "broke off while answering")? {
        if body.len() + piece.len() > most {
            return Err("sent more than is accepted");
        }
        body.extend_from_slice(&piece);
    }
    Ok(body)
}

fn unreachable(error: &FetchError) -> &'static str {
    match error {
        FetchError::Refused(_) => {
            "can't be connected to. A private address has to be listed in SHELFPHONIC_PLUGIN_ALLOW, \
             and plain http only reaches listed ones"
        }
        FetchError::TimedOut => "did not answer in time",
        FetchError::Encoded => "sent a compressed answer that wasn't asked for",
        _ => "can't be reached",
    }
}

impl Plugins {
    pub fn new(config: &Config, db: Db) -> anyhow::Result<Self> {
        Ok(Self {
            db,
            secrets: Secrets::new(&config.secrets_key_path())?,
            outbound: Outbound::new(config.plugin_networks()?),
            live: Mutex::default(),
            wake: Arc::default(),
        })
    }

    fn live(&self, id: &str) -> Arc<Live> {
        lock(&self.live).entry(id.to_owned()).or_default().clone()
    }

    fn open_text(&self, sealed: &[u8], what: &str, id: &str) -> Option<String> {
        String::from_utf8(self.secrets.open(sealed, &owner(what, id))?).ok()
    }

    fn seal(&self, plain: &[u8], what: &str, id: &str) -> Result<Vec<u8>> {
        self.secrets.seal(plain, &owner(what, id)).map_err(AppError::internal)
    }

    fn stored_settings(&self, row: &Row) -> BTreeMap<String, Value> {
        row.settings
            .as_deref()
            .and_then(|sealed| self.secrets.open(sealed, &owner("settings", &row.id)))
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .unwrap_or_default()
    }

    async fn row(&self, id: &str) -> Result<Row> {
        db::query_as("SELECT * FROM plugins WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db.read)
            .await?
            .ok_or_else(not_found)
    }

    async fn rows(&self) -> Result<Vec<Row>> {
        Ok(db::query_as("SELECT * FROM plugins ORDER BY created_at, id").fetch_all(&self.db.read).await?)
    }

    fn status(&self, row: &Row, manifest: &Manifest) -> Status {
        if !manifest.compatible() {
            Status::Incompatible
        } else if row.approved.is_none() {
            Status::Pending
        } else if !row.enabled {
            Status::Off
        } else if manifest::effective(&manifest.settings, &self.stored_settings(row)).is_none() {
            Status::NeedsSettings
        } else {
            Status::On
        }
    }

    fn view(&self, row: Row) -> Result<Plugin> {
        let manifest = row.manifest()?;
        let status = self.status(&row, &manifest);
        let mut values = self.stored_settings(&row);
        let mut secrets_set = Vec::new();
        for setting in &manifest.settings {
            if setting.kind == SettingType::Secret && values.remove(&setting.key).is_some() {
                secrets_set.push(setting.key.clone());
            }
        }
        // Nothing the schema doesn't name is shown: it might have been a secret once.
        values.retain(|key, _| manifest.settings.iter().any(|s| &s.key == key));
        Ok(Plugin {
            address: self.open_text(&row.address, "address", &row.id).and_then(|a| webhooks::shown(&a)),
            digest: blake3::hash(row.manifest.as_bytes()).to_hex().to_string(),
            plugin_key: manifest.id,
            name: manifest.name,
            version: manifest.version,
            description: manifest.description,
            kinds: manifest.kinds,
            permissions: manifest.permissions,
            status,
            settings: manifest.settings,
            values,
            secrets_set,
            every_minutes: manifest.every_minutes,
            export_file_name: manifest.export.map(|e| e.file_name),
            created_at: row.created_at,
            last_call: row.last_at.map(|at| LastCall {
                at,
                operation: row.last_operation.unwrap_or_default(),
                ok: row.last_ok.unwrap_or_default(),
                error: row.last_error,
            }),
            id: row.id,
        })
    }

    pub async fn list(&self) -> Result<Vec<Plugin>> {
        self.rows().await?.into_iter().map(|row| self.view(row)).collect()
    }

    pub async fn get(&self, id: &str) -> Result<Plugin> {
        self.view(self.row(id).await?)
    }

    fn check_address(&self, address: &str) -> Result<String> {
        let address = address.trim();
        let checked = if address.len() > MAX_ADDRESS {
            Err(OutboundError::BadAddress)
        } else {
            self.outbound.check(address).and_then(|url| {
                if url.scheme() == "http" { self.outbound.only_listed().check(address) } else { Ok(url) }
            })
        };
        checked.map(String::from).map_err(|error| match error {
            OutboundError::NotAllowed(host) => AppError::invalid(
                "address_not_allowed",
                format!(
                    "Connecting to {host} isn't allowed. A private address has to be listed in \
                     SHELFPHONIC_PLUGIN_ALLOW, and plain http only reaches listed ones."
                ),
            ),
            _ => AppError::invalid(
                "invalid_address",
                "Enter an address that begins with https:// or http://, without a user name or query.",
            ),
        })
    }

    /// Fetches and checks the description at an address. Nothing is told to the plugin.
    async fn describe(&self, address: &str) -> Result<(Manifest, String)> {
        let failed = |why: &str| AppError::upstream("plugin_failed", format!("The plugin {why}."));
        let url = below(address, "manifest").ok_or_else(|| failed("has an address that can't be used"))?;
        let request = http::Request::get(url.as_str())
            .header("user-agent", AGENT)
            .body(Vec::new())
            .map_err(AppError::internal)?;
        let exchange = async {
            let found = self.outbound.send(request).await.map_err(|e| failed(unreachable(&e)))?;
            if found.status() != 200 {
                return Err(failed(&format!("answered with status {} for its description", found.status())));
            }
            read(found, MAX_MANIFEST).await.map_err(failed)
        };
        let body = tokio::time::timeout(CALL_WITHIN, exchange)
            .await
            .map_err(|_| failed("did not answer in time"))??;
        let manifest = Manifest::read(&body)?;
        let stored = serde_json::to_string(&manifest).map_err(AppError::internal)?;
        Ok((manifest, stored))
    }

    /// Reads a plugin's description and keeps it, waiting for approval.
    pub async fn add(&self, address: &str) -> Result<Plugin> {
        let address = self.check_address(address)?;
        let (manifest, stored) = self.describe(&address).await?;
        let id = new_id();
        let sealed = self.seal(address.as_bytes(), "address", &id)?;
        let added = db::query(
            "INSERT INTO plugins (id, plugin_key, address, manifest, enabled, created_at)
             SELECT ?1, ?2, ?3, ?4, FALSE, ?5 WHERE (SELECT COUNT(*) FROM plugins) < ?6",
        )
        .bind(&id)
        .bind(&manifest.id)
        .bind(sealed)
        .bind(stored)
        .bind(now_ms())
        .bind(MAX_PLUGINS)
        .execute(&self.db.write)
        .await
        .map_err(|error| match &error {
            sqlx::Error::Database(d) if d.is_unique_violation() => AppError::conflict(
                "plugin_installed",
                "That plugin is already installed. Remove it first to add it again.",
            ),
            _ => error.into(),
        })?;
        if added.rows_affected() == 0 {
            return Err(AppError::conflict("too_many_plugins", "There can be 20 plugins. Remove one first."));
        }
        self.get(&id).await
    }

    /// Grants what the description with this digest asks for. Returns the signing secret the
    /// first time, which is never shown again.
    pub async fn approve(&self, id: &str, digest: &str) -> Result<(Plugin, Option<String>)> {
        let row = self.row(id).await?;
        let manifest = row.manifest()?;
        if blake3::hash(row.manifest.as_bytes()).to_hex().as_str() != digest {
            return Err(AppError::conflict(
                "plugin_changed",
                "The plugin's description has changed. Look at it again before approving.",
            ));
        }
        if !manifest.compatible() {
            return Err(AppError::conflict("incompatible_plugin", "This server can't speak to it."));
        }
        let secret = match row.secret {
            Some(_) => None,
            None => Some(webhooks::new_secret("plsec_")?),
        };
        let sealed = secret.as_ref().map(|s| self.seal(s.as_bytes(), "secret", id)).transpose()?;
        let approved = serde_json::to_string(&manifest.permissions).map_err(AppError::internal)?;
        // Only the description that was looked at.
        let done = db::query(
            "UPDATE plugins SET approved = ?, enabled = TRUE, secret = COALESCE(secret, ?)
             WHERE id = ? AND manifest = ?",
        )
        .bind(approved)
        .bind(sealed)
        .bind(id)
        .bind(&row.manifest)
        .execute(&self.db.write)
        .await?;
        if done.rows_affected() == 0 {
            return Err(AppError::conflict("plugin_changed", "The plugin changed meanwhile. Try again."));
        }
        Ok((self.get(id).await?, secret))
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<Plugin> {
        let done = db::query("UPDATE plugins SET enabled = ?1 WHERE id = ?2 AND approved IS NOT NULL")
            .bind(enabled)
            .bind(id)
            .execute(&self.db.write)
            .await?;
        if done.rows_affected() == 0 {
            self.row(id).await?;
            return Err(AppError::conflict("not_approved", "Approve the plugin first."));
        }
        self.rested(id);
        self.get(id).await
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        let libraries: Vec<String> = db::query_scalar(
            "SELECT DISTINCT l.name FROM plugin_locations p
             JOIN storage_locations s ON s.id = p.location_id JOIN libraries l ON l.id = s.library_id
             WHERE p.plugin_id = ? ORDER BY l.name",
        )
        .bind(id)
        .fetch_all(&self.db.read)
        .await?;
        if !libraries.is_empty() {
            return Err(AppError::conflict(
                "plugin_in_use",
                format!(
                    "Books are read from it. First remove its folder from, or delete, {}.",
                    libraries.join(", ")
                ),
            ));
        }
        let done = db::query("DELETE FROM plugins WHERE id = ?").bind(id).execute(&self.db.write).await?;
        if done.rows_affected() == 0 {
            return Err(not_found());
        }
        lock(&self.live).remove(id);
        Ok(())
    }

    pub async fn set_settings(&self, id: &str, given: &Map<String, Value>) -> Result<Plugin> {
        let row = self.row(id).await?;
        let manifest = row.manifest()?;
        let next = manifest::apply_settings(&manifest.settings, &self.stored_settings(&row), given)?;
        let plain = serde_json::to_vec(&next).map_err(AppError::internal)?;
        let sealed = self.seal(&plain, "settings", id)?;
        db::query("UPDATE plugins SET settings = ? WHERE id = ?")
            .bind(sealed)
            .bind(id)
            .execute(&self.db.write)
            .await?;
        self.rested(id);
        self.get(id).await
    }

    /// Reads the description again. A plugin that now asks for anything more waits for
    /// approval again and is given nothing until then.
    pub async fn refresh(&self, id: &str) -> Result<Plugin> {
        let row = self.row(id).await?;
        let old = row.manifest()?;
        let address = self.open_text(&row.address, "address", id).ok_or_else(unreadable)?;
        let (manifest, stored) = self.describe(&address).await?;
        if manifest.id != old.id {
            return Err(AppError::conflict(
                "different_plugin",
                "A different plugin answers at that address. Remove this one and add the new one.",
            ));
        }
        let granted = row.permissions(&old);
        // What it may write is part of what was approved, too.
        let writes = |m: &Manifest| {
            (m.content.as_ref().map(|c| c.contents), m.export.as_ref().map(|e| e.file_name.clone()))
        };
        let more = manifest.permissions.iter().any(|p| !granted.contains(p))
            || manifest.kinds.iter().any(|k| !old.kinds.contains(k))
            || writes(&manifest) != writes(&old);
        // A value stays only while its setting is of the same type, so that what was stored as a
        // secret is never shown because a new description calls it text.
        let mut settings = self.stored_settings(&row);
        settings.retain(|key, _| {
            let kind = |m: &Manifest| m.settings.iter().find(|s| &s.key == key).map(|s| s.kind);
            kind(&old) == kind(&manifest)
        });
        let plain = serde_json::to_vec(&settings).map_err(AppError::internal)?;
        let sealed = self.seal(&plain, "settings", id)?;
        db::query(
            "UPDATE plugins SET manifest = ?1, settings = ?4,
                    approved = CASE WHEN ?2 THEN NULL ELSE approved END,
                    enabled = CASE WHEN ?2 THEN FALSE ELSE enabled END
             WHERE id = ?3",
        )
        .bind(stored)
        .bind(more)
        .bind(id)
        .bind(sealed)
        .execute(&self.db.write)
        .await?;
        self.rested(id);
        self.get(id).await
    }

    /// Replaces the signing secret and returns the new one, which is never shown again.
    pub async fn renew_secret(&self, id: &str) -> Result<String> {
        let secret = webhooks::new_secret("plsec_")?;
        let sealed = self.seal(secret.as_bytes(), "secret", id)?;
        let done = db::query("UPDATE plugins SET secret = ? WHERE id = ? AND approved IS NOT NULL")
            .bind(sealed)
            .bind(id)
            .execute(&self.db.write)
            .await?;
        if done.rows_affected() == 0 {
            self.row(id).await?;
            return Err(AppError::conflict("not_approved", "Approve the plugin first."));
        }
        self.rested(id);
        Ok(secret)
    }

    /// Asks whether it is there and accepts our signature. Works while it is off too.
    pub async fn test(&self, id: &str) -> Result<Plugin> {
        self.rested(id);
        let prepared = self.prepare(id, "ping", None, json!({})).await?;
        let _ = self.finish::<Value>(id, "ping", prepared, MAX_ANSWER, CALL_WITHIN).await;
        self.get(id).await
    }

    /// Whether a plugin is being left alone after failing.
    fn resting(&self, id: &str) -> bool {
        let live = lock(&self.live).get(id).cloned();
        live.is_some_and(|live| lock(&live.health).until.is_some_and(|until| until > Instant::now()))
    }

    /// Forgets earlier failures.
    fn rested(&self, id: &str) {
        if let Some(live) = lock(&self.live).get(id) {
            *lock(&live.health) = Health::default();
        }
    }

    /// Checks that a plugin may be asked this, and signs the request. `need` is the
    /// permission the operation takes; `None` is only for a test, which carries nothing.
    async fn prepare(
        &self,
        id: &str,
        operation: &str,
        need: Option<Permission>,
        input: Value,
    ) -> Result<Prepared> {
        let row = self.row(id).await?;
        let manifest = row.manifest()?;
        let name = manifest.name.clone();
        let off =
            || AppError::conflict("plugin_off", format!("{name} is not ready. Check it under Plugins."));
        match self.status(&row, &manifest) {
            Status::On => {}
            Status::Off | Status::NeedsSettings if need.is_none() => {}
            _ => return Err(off()),
        }
        if need.is_some_and(|need| !row.permissions(&manifest).contains(&need)) {
            return Err(off());
        }
        let address = self.open_text(&row.address, "address", id).ok_or_else(unreadable)?;
        let secret =
            row.secret.as_deref().and_then(|s| self.open_text(s, "secret", id)).ok_or_else(unreadable)?;
        // A test carries no settings: the plugin may not have the new secret right yet.
        let config = match need {
            Some(_) => {
                manifest::effective(&manifest.settings, &self.stored_settings(&row)).ok_or_else(off)?
            }
            None => Map::new(),
        };
        let request_id = new_id();
        let body = json!({
            "protocol": manifest::PROTOCOLS[0],
            "id": request_id,
            "operation": operation,
            "config": config,
            "input": input,
        })
        .to_string();
        let url = below(&address, "call").ok_or_else(unreadable)?;
        let timestamp = now_ms() / 1000;
        let request = http::Request::post(url.as_str())
            .header("content-type", "application/json")
            .header("user-agent", AGENT)
            .header("x-shelfphonic-operation", operation)
            .header("x-shelfphonic-delivery", request_id.as_str())
            .header("x-shelfphonic-timestamp", timestamp)
            .header("x-shelfphonic-signature", webhooks::signature(&secret, timestamp, &body))
            .body(body.into_bytes())
            .map_err(AppError::internal)?;
        Ok(Prepared { name, request, live: self.live(id) })
    }

    /// One of the plugin's places, unless it is being left alone.
    async fn place(&self, live: &Live, name: &str) -> std::result::Result<OwnedSemaphorePermit, CallError> {
        if let Some(until) = lock(&live.health).until
            && until > Instant::now()
        {
            return Err(CallError {
                message: format!(
                    "{name} failed several times in a row, so it is left alone for a while. \
                     Send it a test to try now."
                ),
                said: None,
                again: false,
                status: None,
            });
        }
        tokio::time::timeout(PLACE_WITHIN, live.places.clone().acquire_owned())
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .ok_or_else(|| CallError {
                message: format!("{name} is busy. Try again shortly."),
                said: None,
                again: true,
                status: None,
            })
    }

    /// Sends a prepared request and returns a successful answer, unread.
    async fn answer(
        &self,
        name: &str,
        request: http::Request<Vec<u8>>,
    ) -> std::result::Result<Fetched, CallError> {
        let found = self.outbound.send(request).await.map_err(|error| CallError {
            message: format!("{name} {}.", unreachable(&error)),
            said: None,
            again: !matches!(error, FetchError::Refused(_)),
            status: None,
        })?;
        let status = found.status();
        if status == 200 {
            return Ok(found);
        }
        // What the plugin has to say about it, for the person who can act on it.
        let said = match read(found, 4096).await {
            Ok(body) => serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).and_then(|e| tidy(e, 200))),
            Err(_) => None,
        };
        let message = if (300..400).contains(&status) {
            format!("{name} answered with status {status}. Redirects are not followed.")
        } else {
            format!("{name} answered with status {status}.")
        };
        let again = status >= 500 || matches!(status, 408 | 429);
        Err(CallError { message, said, again, status: Some(status) })
    }

    /// Notes how a request went, for the administrator and for whether to go on asking.
    async fn note(&self, id: &str, live: &Live, operation: &str, error: Option<&CallError>) {
        {
            let mut health = lock(&live.health);
            match error {
                Some(error) if error.again => {
                    health.failures += 1;
                    if health.failures >= FAILURES {
                        let rest =
                            FIRST_REST.saturating_mul(2u32.saturating_pow(health.rests)).min(LONGEST_REST);
                        health.until = Some(Instant::now() + rest);
                        health.rests += 1;
                        // One more failure after the rest starts another.
                        health.failures = FAILURES - 1;
                    }
                }
                _ => *health = Health::default(),
            }
        }
        self.record(id, operation, error.map(CallError::in_full).as_deref()).await;
    }

    /// Writes down how the latest request went.
    async fn record(&self, id: &str, operation: &str, error: Option<&str>) {
        let written = db::query(
            "UPDATE plugins SET last_at = ?, last_operation = ?, last_ok = ?, last_error = ? WHERE id = ?",
        )
        .bind(now_ms())
        .bind(operation)
        .bind(error.is_none())
        .bind(error)
        .bind(id)
        .execute(&self.db.write)
        .await;
        if let Err(error) = written {
            tracing::error!(%error, "cannot record a call to a plugin");
        }
    }

    async fn finish_bytes(
        &self,
        id: &str,
        operation: &str,
        prepared: Prepared,
        most: usize,
        within: Duration,
    ) -> std::result::Result<Vec<u8>, CallError> {
        let Prepared { name, request, live } = prepared;
        let _place = self.place(&live, &name).await?;
        let exchange = async {
            let found = self.answer(&name, request).await?;
            read(found, most).await.map_err(|why| CallError {
                message: format!("{name} {why}."),
                said: None,
                again: false,
                status: None,
            })
        };
        let result = tokio::time::timeout(within, exchange).await.unwrap_or_else(|_| {
            let message = format!("{name} did not answer in time.");
            Err(CallError { message, said: None, again: true, status: None })
        });
        if let Err(error) = &result {
            tracing::warn!(plugin = %id, operation, error = %error.message, "a plugin call failed");
        }
        self.note(id, &live, operation, result.as_ref().err()).await;
        result
    }

    async fn finish<T: DeserializeOwned>(
        &self,
        id: &str,
        operation: &str,
        prepared: Prepared,
        most: usize,
        within: Duration,
    ) -> std::result::Result<T, CallError> {
        let name = prepared.name.clone();
        let body = self.finish_bytes(id, operation, prepared, most, within).await?;
        match serde_json::from_slice(&body) {
            Ok(value) => Ok(value),
            Err(_) => {
                let error = CallError {
                    message: format!("{name} sent an answer that can't be read."),
                    said: None,
                    again: false,
                    status: None,
                };
                self.note(id, &self.live(id), operation, Some(&error)).await;
                Err(error)
            }
        }
    }

    /// Asks a plugin something and reads its JSON answer.
    async fn call<T: DeserializeOwned>(
        &self,
        id: &str,
        operation: &str,
        need: Permission,
        input: Value,
    ) -> Result<T> {
        let prepared = self.prepare(id, operation, Some(need), input).await?;
        Ok(self.finish(id, operation, prepared, MAX_ANSWER, CALL_WITHIN).await?)
    }

    /// As `call`, for what only an administrator asks for: a refusal says why in the plugin's
    /// words.
    async fn call_for_admin<T: DeserializeOwned>(
        &self,
        id: &str,
        operation: &str,
        need: Permission,
        input: Value,
    ) -> Result<T> {
        let prepared = self.prepare(id, operation, Some(need), input).await?;
        self.finish(id, operation, prepared, MAX_ANSWER, CALL_WITHIN)
            .await
            .map_err(|error| AppError::upstream("plugin_failed", error.in_full()))
    }

    /// Asks a plugin for a file, returned whole.
    async fn call_for_file(
        &self,
        id: &str,
        operation: &str,
        need: Permission,
        input: Value,
        most: usize,
        within: Duration,
    ) -> Result<Vec<u8>> {
        let prepared = self.prepare(id, operation, Some(need), input).await?;
        Ok(self.finish_bytes(id, operation, prepared, most, within).await?)
    }

    /// Asks a plugin for a file and returns it unread. The caller reads it within its own
    /// limits.
    async fn open(
        &self,
        id: &str,
        operation: &str,
        need: Permission,
        input: Value,
    ) -> Result<std::result::Result<Fetched, CallError>> {
        let Prepared { name, request, live } = self.prepare(id, operation, Some(need), input).await?;
        let _place = match self.place(&live, &name).await {
            Ok(place) => place,
            Err(error) => return Ok(Err(error)),
        };
        let result = self.answer(&name, request).await;
        self.note(id, &live, operation, result.as_ref().err()).await;
        Ok(result)
    }

    /// Approved, turned on and fully set plugins whose granted permissions pass `wanted`:
    /// ids, manifests and what was granted.
    async fn holding_where(
        &self,
        wanted: impl Fn(&[Permission]) -> bool,
    ) -> Result<Vec<(String, Manifest, Vec<Permission>)>> {
        let mut found = Vec::new();
        for row in self.rows().await? {
            let Ok(manifest) = row.manifest() else { continue };
            if self.status(&row, &manifest) != Status::On {
                continue;
            }
            let granted = row.permissions(&manifest);
            if wanted(&granted) {
                found.push((row.id, manifest, granted));
            }
        }
        Ok(found)
    }

    async fn holding(&self, permission: Permission) -> Result<Vec<(String, Manifest)>> {
        let found = self.holding_where(|granted| granted.contains(&permission)).await?;
        Ok(found.into_iter().map(|(id, manifest, _)| (id, manifest)).collect())
    }
}

fn unreadable() -> AppError {
    AppError::conflict(
        "plugin_unreadable",
        "The stored address or secret can no longer be read. Remove the plugin and add it again.",
    )
}
