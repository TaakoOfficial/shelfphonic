//! Puts the dashboard together from what the server knows now.

use crate::db;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures::future::join_all;
use serde::Serialize;
use shelfphonic_media::audio::CONVERTED_BITRATE;
use shelfphonic_storage::StorageError;
use utoipa::ToSchema;

use super::host::{self, Disk, Machine};
use super::{Failure, history, lock};
use crate::App;
use crate::db::now_ms;
use crate::error::Result;
use crate::jobs::{Job, JobState};
use crate::nodes::NodeStatus;
use crate::streams::{Key, Playback, Source};

/// How long storage may take to answer before it is said not to.
const PATIENCE: Duration = Duration::from_secs(5);
/// Storage is asked at most this often, however often the dashboard is.
const PROBE_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Serialize, ToSchema)]
pub struct Report {
    /// When this was put together.
    pub taken_at: i64,
    pub version: &'static str,
    pub uptime_seconds: i64,
    /// Days that traffic and failures are kept in the database.
    pub history_days: u32,
    pub playing: Vec<ActivePlayback>,
    pub bandwidth: Bandwidth,
    /// Streaming nodes. Empty unless some are configured.
    pub nodes: Vec<NodeStatus>,
    pub machine: Machine,
    /// None if the system could not be asked.
    pub disks: Option<Vec<Disk>>,
    pub cache: CacheUse,
    pub storage: Vec<StorageHealth>,
    pub work: Work,
    pub database: DatabaseHealth,
    pub requests: Requests,
    pub stream_errors: Vec<Failure>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ActivePlayback {
    pub account: String,
    /// The app's name, or else what the sign-in called itself, such as a browser's name.
    pub client: Option<String>,
    /// As an app described the device it runs on. Browsers don't.
    pub device: Option<String>,
    /// The format of the file. None until something of it has been sent from here.
    pub format: Option<String>,
    /// Whether it is converted as it is sent. None until something has been sent.
    pub converted: Option<bool>,
    /// Bits a second the server converts to.
    pub converted_bitrate: Option<u32>,
    /// Bits a second of the original, as read from the file.
    pub file_bitrate: Option<i64>,
    pub source: Option<PlayingFrom>,
    pub paused: bool,
    pub started_at: i64,
    pub sent_bytes: u64,
    /// Over the last measured interval. A player may fetch far ahead of what is heard.
    pub bytes_per_second: Option<u64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PlayingFrom {
    /// `local`, `s3`, `webdav`, `download` (the server's copy of an episode) or `feed`.
    pub kind: String,
    pub library: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Bandwidth {
    /// Bytes a second over the last interval, or None before the first one is over.
    pub now: Option<u64>,
    pub interval_seconds: Option<f64>,
    /// The fastest interval since the server started.
    pub peak: Option<u64>,
    /// The fastest interval in what is kept in the database.
    pub kept_peak: Option<i64>,
    pub sent_bytes: u64,
    pub kept_sent_bytes: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CacheUse {
    pub used_bytes: u64,
    pub limit_bytes: u64,
    pub copies: u64,
    /// Times a local copy was wanted and there, and not there, since startup.
    pub hits: u64,
    pub misses: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StorageState {
    Reachable,
    Unreachable,
    /// Left alone after failing several times in a row.
    Resting,
    NoAnswer,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StorageHealth {
    pub library: String,
    pub kind: String,
    pub path: String,
    pub state: StorageState,
    /// How long it took to answer, when it did.
    pub latency_ms: Option<f64>,
    pub checked_at: i64,
    pub detail: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Waiting {
    pub waiting: i64,
    pub failed: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Work {
    /// Scans that have not ended.
    pub scans: Vec<Job>,
    /// The latest scans that failed, among the last fifty.
    pub failed_scans: Vec<Job>,
    pub conversions: u64,
    pub conversions_limit: u64,
    pub episode_downloads: Waiting,
    pub book_downloads: Waiting,
    /// Runs looking up details of many books.
    pub lookups: i64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Sqlite,
    Postgresql,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DatabaseHealth {
    pub engine: DatabaseEngine,
    /// None if it could not be read, or written to.
    pub read_ms: Option<f64>,
    pub write_ms: Option<f64>,
    pub bytes: Option<u64>,
    /// Changes not yet folded into the database file.
    pub wal_bytes: Option<u64>,
    /// Space inside the file that is free to be used again. SQLite only.
    pub free_bytes: Option<i64>,
    pub backup_interval_hours: u32,
    pub last_backup_at: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Requests {
    /// Since the server started.
    pub answered: u64,
    pub refused: u64,
    pub failed: u64,
    pub recent: Vec<Failure>,
}

/// The last answers from storage.
#[derive(Default)]
pub struct Probes(tokio::sync::Mutex<Option<(Instant, Vec<StorageHealth>)>>);

fn millis(since: Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

pub async fn report(app: &App) -> Result<Report> {
    let (recent, stream_errors) = history::failures(app).await?;
    let (kept_sent_bytes, kept_peak) = history::traffic(app).await?;
    let (answered, refused, failed) = app.metrics.totals();
    let (now, peak) = {
        let meter = lock(&app.dashboard.meter);
        (meter.now, meter.peak)
    };
    Ok(Report {
        taken_at: now_ms(),
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: (now_ms() - app.started_at) / 1000,
        history_days: app.config.history_days,
        playing: playing(app).await?,
        nodes: app.nodes.status(),
        bandwidth: Bandwidth {
            now: now.map(|n| n.0),
            interval_seconds: now.map(|n| n.1.as_secs_f64()),
            peak,
            kept_peak,
            sent_bytes: app.metrics.sent.load(Ordering::Relaxed),
            kept_sent_bytes,
        },
        machine: app.dashboard.host.machine(),
        disks: host::disks(folders(app).await?).await,
        cache: cache(app).await?,
        storage: storage(app).await?,
        work: work(app).await?,
        database: database(app).await,
        requests: Requests { answered, refused, failed, recent },
        stream_errors,
    })
}

async fn playing(app: &App) -> Result<Vec<ActivePlayback>> {
    let mut all = Vec::new();
    for (key, playback) in app.streams.playing() {
        all.push(describe(app, key, playback).await?);
    }
    Ok(all)
}

/// What an app said about itself and its device when it began playing.
async fn app_said(app: &App, key: &Key) -> Result<(Option<String>, Option<String>)> {
    let said: Option<String> = db::query_scalar(
        "SELECT device FROM (
             SELECT device, updated_at FROM listening_sessions WHERE auth_session_id = ?1 AND edition_id = ?2
             UNION ALL
             SELECT device, updated_at FROM episode_sessions WHERE auth_session_id = ?1 AND episode_id = ?2)
         ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(&key.device)
    .bind(&key.thing)
    .fetch_optional(&app.db.read)
    .await?;
    let said: serde_json::Value = said.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let words = |names: [&str; 2]| {
        let joined: Vec<&str> =
            names.iter().filter_map(|name| said[*name].as_str()).filter(|word| !word.is_empty()).collect();
        (!joined.is_empty()).then(|| joined.join(" "))
    };
    let named = said["deviceName"].as_str().filter(|name| !name.is_empty()).map(str::to_owned);
    Ok((words(["clientName", "clientVersion"]), named.or_else(|| words(["manufacturer", "model"]))))
}

async fn describe(app: &App, key: Key, playback: Playback) -> Result<ActivePlayback> {
    let (app_client, device) = app_said(app, &key).await?;
    let client = match app_client {
        Some(client) => Some(client),
        None => {
            db::query_scalar("SELECT client_name FROM sessions WHERE id = ?")
                .bind(&key.device)
                .fetch_optional(&app.db.read)
                .await?
        }
    };
    let mut file_bitrate = None;
    let mut source = None;
    if let Some(media) = &playback.media {
        let (kind, library) = match &media.source {
            Source::Library { location_id, path } => {
                file_bitrate = db::query_scalar::<Option<i64>>(
                    "SELECT bitrate FROM media_files WHERE location_id = ? AND path = ?",
                )
                .bind(location_id)
                .bind(path)
                .fetch_optional(&app.db.read)
                .await?
                .flatten();
                let found: Option<(String, String)> = db::query_as(
                    "SELECT s.provider, l.name FROM storage_locations s
                     JOIN libraries l ON l.id = s.library_id WHERE s.id = ?",
                )
                .bind(location_id)
                .fetch_optional(&app.db.read)
                .await?;
                found.map_or((None, None), |(kind, library)| (Some(kind), Some(library)))
            }
            Source::Download => (Some("download".into()), None),
            Source::Feed => (Some("feed".into()), None),
        };
        source = kind.map(|kind| PlayingFrom { kind, library });
    }
    let converted = playback.media.as_ref().map(|m| m.converted);
    Ok(ActivePlayback {
        account: playback.username,
        client,
        device,
        format: playback.media.map(|m| m.format),
        converted,
        converted_bitrate: (converted == Some(true)).then_some(CONVERTED_BITRATE),
        file_bitrate,
        source,
        paused: playback.paused,
        started_at: playback.started_at,
        sent_bytes: playback.sent,
        bytes_per_second: playback.bytes_per_second,
    })
}

/// The folders on this machine that the server uses.
async fn folders(app: &App) -> Result<Vec<(String, PathBuf)>> {
    let libraries: Vec<(String, String)> = db::query_as(
        "SELECT l.name, s.path FROM storage_locations s JOIN libraries l ON l.id = s.library_id
         WHERE s.provider = 'local' ORDER BY l.name, s.path",
    )
    .fetch_all(&app.db.read)
    .await?;
    let mut folders = vec![("Server data".to_owned(), app.config.data_dir.clone())];
    folders.extend(libraries.into_iter().map(|(name, path)| (name, path.into())));
    Ok(folders)
}

async fn cache(app: &App) -> Result<CacheUse> {
    let cache = app.storage.cache();
    let stats =
        tokio::task::spawn_blocking(move || cache.stats()).await.map_err(crate::error::AppError::internal)?;
    Ok(CacheUse {
        used_bytes: stats.used_bytes,
        limit_bytes: stats.limit_bytes,
        copies: stats.copies,
        hits: stats.hits,
        misses: stats.misses,
    })
}

async fn probe(app: &App, id: String, library: String, kind: String, path: String) -> StorageHealth {
    let asked = async {
        let storage = app.storage.open(&app.db.read, &id, &kind, &path).await?;
        let started = Instant::now();
        storage.health().await?;
        Ok::<_, StorageError>(millis(started))
    };
    let (state, latency_ms, detail) = match tokio::time::timeout(PATIENCE, asked).await {
        Ok(Ok(latency)) => (StorageState::Reachable, Some(latency), None),
        Ok(Err(error @ StorageError::Resting { .. })) => {
            (StorageState::Resting, None, Some(error.to_string()))
        }
        Ok(Err(error)) => (StorageState::Unreachable, None, Some(error.to_string())),
        Err(_) => (StorageState::NoAnswer, None, None),
    };
    StorageHealth { library, kind, path, state, latency_ms, checked_at: now_ms(), detail }
}

async fn storage(app: &App) -> Result<Vec<StorageHealth>> {
    let mut last = app.dashboard.probes.0.lock().await;
    let locations: Vec<(String, String, String, String)> = db::query_as(
        "SELECT s.id, l.name, s.provider, s.path FROM storage_locations s
         JOIN libraries l ON l.id = s.library_id ORDER BY l.name, s.path",
    )
    .fetch_all(&app.db.read)
    .await?;
    // A folder added or removed since is a reason to ask again.
    let same = |found: &[StorageHealth]| {
        found.len() == locations.len()
            && found.iter().zip(&locations).all(|(a, b)| a.library == b.1 && a.path == b.3)
    };
    if let Some((at, found)) = &*last
        && at.elapsed() < PROBE_EVERY
        && same(found)
    {
        return Ok(found.clone());
    }
    let asked = locations.into_iter().map(|(id, library, kind, path)| probe(app, id, library, kind, path));
    let found = join_all(asked).await;
    *last = Some((Instant::now(), found.clone()));
    Ok(found)
}

/// Waiting and failed rows of a queue, by the names of its states.
async fn queue(app: &App, statement: &'static str) -> Result<Waiting> {
    let (waiting, failed): (i64, i64) = db::query_as(statement).fetch_one(&app.db.read).await?;
    Ok(Waiting { waiting, failed })
}

async fn work(app: &App) -> Result<Work> {
    let mut scans = app.jobs.list().await?;
    let failed_scans = scans.extract_if(.., |job| job.state == JobState::Failed).take(5).collect();
    scans.retain(|job| matches!(job.state, JobState::Queued | JobState::Running | JobState::Paused));
    let lookups = db::query_scalar("SELECT COUNT(*) FROM match_runs WHERE state = 'looking'")
        .fetch_one(&app.db.read)
        .await?;
    Ok(Work {
        scans,
        failed_scans,
        conversions: app.config.max_transcodes.saturating_sub(app.transcodes.available_permits()) as u64,
        conversions_limit: app.config.max_transcodes as u64,
        episode_downloads: queue(
            app,
            "SELECT COUNT(*) FILTER (WHERE download IN ('queued', 'downloading')),
                    COUNT(*) FILTER (WHERE download = 'failed')
             FROM episodes WHERE download <> 'none'",
        )
        .await?,
        book_downloads: queue(
            app,
            "SELECT COUNT(*) FILTER (WHERE state IN ('queued', 'downloading')),
                    COUNT(*) FILTER (WHERE state = 'failed')
             FROM content_downloads",
        )
        .await?,
        lookups,
    })
}

async fn database(app: &App) -> DatabaseHealth {
    let started = Instant::now();
    let read_ms =
        db::query("SELECT 1 FROM users LIMIT 1").execute(&app.db.read).await.ok().map(|_| millis(started));
    let started = Instant::now();
    // Takes and releases the write lock without changing anything.
    let write_ms =
        db::query("DELETE FROM jobs WHERE 1 = 0").execute(&app.db.write).await.ok().map(|_| millis(started));
    // PostgreSQL manages its own files, and says only how large the database is.
    let path = app.config.database_path();
    let bytes = app.db.size(&path).await.ok();
    let (wal_bytes, free_bytes) = if app.db.is_postgres() {
        (None, None)
    } else {
        let size = |path: PathBuf| async move { tokio::fs::metadata(path).await.ok().map(|m| m.len()) };
        let mut wal = path.clone().into_os_string();
        wal.push("-wal");
        let free = db::query_scalar(
            "SELECT freelist_count * page_size FROM pragma_freelist_count, pragma_page_size",
        )
        .fetch_one(&app.db.read)
        .await
        .ok();
        (size(wal.into()).await, free)
    };
    let last_backup = app.backups.latest_ms.load(Ordering::Relaxed);
    DatabaseHealth {
        engine: if app.db.is_postgres() { DatabaseEngine::Postgresql } else { DatabaseEngine::Sqlite },
        read_ms,
        write_ms,
        bytes,
        wal_bytes,
        free_bytes,
        backup_interval_hours: app.config.backup_interval_hours,
        last_backup_at: Some(last_backup).filter(|&at| at > 0),
    }
}
