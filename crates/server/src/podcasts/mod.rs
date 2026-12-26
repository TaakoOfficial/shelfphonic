//! Podcasts: feeds that are subscribed to, their episodes, and copies of episodes kept in
//! the data folder. See docs/decisions/0013-podcasts.md.
//!
//! A feed and everything it names is hostile. All of it is fetched through [`Outbound`].

use crate::db;
use crate::db::QueryBuilder;
pub mod apps;
mod download;
mod listen;
mod refresh;
mod stream;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use shelfphonic_media::feed;
use shelfphonic_storage::{Outbound, OutboundError};
use sqlx::FromRow;
use tokio::sync::{Notify, Semaphore};
use utoipa::ToSchema;

use crate::App;
use crate::auth::Viewer;
use crate::catalog::{Cover, cover};
use crate::config::Config;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::progress::Progress;

pub use download::{discard, queue, work as download_work};
pub use listen::{EpisodeReport, Heard, days, forget, history, keep, progress, report};
pub use refresh::{refresh, work as refresh_work};
pub use stream::{playable, relay, stream};

pub const PAGE: i64 = 50;
const MAX_PODCASTS: i64 = 1000;
const MAX_KEEP: i64 = 100;
/// Feeds fetched at once.
const FETCHES: usize = 3;
/// Episodes passed on from their servers at once.
const STREAMS: usize = 32;

/// What the server holds for podcasts while it runs.
pub struct Podcasts {
    outbound: Outbound,
    fetching: Semaphore,
    streaming: Arc<Semaphore>,
    /// How many streams each person has open.
    listeners: Arc<Mutex<HashMap<String, usize>>>,
    /// Separate from the rest, so that a waiting worker does not keep the server alive.
    pub downloads_waiting: Arc<Notify>,
    pub feeds_waiting: Arc<Notify>,
}

impl Podcasts {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            outbound: Outbound::new(config.podcast_networks()?),
            fetching: Semaphore::new(FETCHES),
            streaming: Arc::new(Semaphore::new(STREAMS)),
            listeners: Arc::default(),
            downloads_waiting: Arc::default(),
            feeds_waiting: Arc::default(),
        })
    }
}

/// A paragraph of show notes.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NoteBlock {
    pub kind: NoteKind,
    pub runs: Vec<NoteRun>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    Paragraph,
    Item,
    Heading,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NoteRun {
    pub text: String,
    /// An `http` or `https` address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

fn stored_notes(json: &str) -> Vec<NoteBlock> {
    serde_json::from_str(json).unwrap_or_default()
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Podcast {
    pub id: String,
    pub title: String,
    pub author: String,
    pub cover: Option<Cover>,
    pub episode_count: i64,
    /// When the newest episode was published.
    pub latest_at: Option<i64>,
    /// When the feed was last read successfully. None until the first time.
    pub refreshed_at: Option<i64>,
    /// Why the last refresh failed. Only for those who manage podcasts.
    pub last_error: Option<String>,
}

#[derive(FromRow)]
struct PodcastRow {
    id: String,
    title: String,
    author: String,
    cover_hash: Option<String>,
    cover_width: Option<i64>,
    cover_height: Option<i64>,
    episode_count: i64,
    latest_at: Option<i64>,
    refreshed_at: Option<i64>,
    last_error: Option<String>,
}

impl PodcastRow {
    fn shown(self, viewer: &Viewer) -> Podcast {
        Podcast {
            id: self.id,
            title: self.title,
            author: self.author,
            cover: cover(self.cover_hash, self.cover_width, self.cover_height),
            episode_count: self.episode_count,
            latest_at: self.latest_at,
            refreshed_at: self.refreshed_at,
            last_error: self.last_error.filter(|_| viewer.can_manage_podcasts()),
        }
    }
}

const PODCASTS: &str = "SELECT p.id, p.title, p.author, p.cover_hash, p.cover_width, p.cover_height,
        (SELECT COUNT(*) FROM episodes WHERE podcast_id = p.id) AS episode_count,
        (SELECT MAX(published_at) FROM episodes WHERE podcast_id = p.id AND published_at > 0) AS latest_at,
        p.refreshed_at, p.last_error
     FROM podcasts p";

/// Every podcast, by title.
pub async fn list(db: &Db, viewer: &Viewer) -> Result<Vec<Podcast>> {
    let mut query = QueryBuilder::new(PODCASTS);
    query.push(" ORDER BY p.title COLLATE NOCASE, p.id");
    let rows: Vec<PodcastRow> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(rows.into_iter().map(|row| row.shown(viewer)).collect())
}

fn not_found() -> AppError {
    AppError::not_found("podcast_not_found", "That podcast does not exist.")
}

fn no_episode() -> AppError {
    AppError::not_found("episode_not_found", "That episode does not exist.")
}

async fn summary(db: &Db, viewer: &Viewer, id: &str) -> Result<Podcast> {
    let mut query = QueryBuilder::new(PODCASTS);
    query.push(" WHERE p.id = ").push_bind(id.to_owned());
    let row: Option<PodcastRow> = query.build_query_as().fetch_optional(&db.read).await?;
    Ok(row.ok_or_else(not_found)?.shown(viewer))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Download {
    None,
    Queued,
    Downloading,
    Done,
    Failed,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Episode {
    pub id: String,
    pub podcast_id: String,
    pub title: String,
    /// Milliseconds since the Unix epoch, or 0 if the feed does not say.
    pub published_at: i64,
    pub duration_ms: Option<i64>,
    pub season: Option<i64>,
    pub number: Option<i64>,
    /// What the episode is, such as `audio/mpeg`, or `video/mp4` for one that is only video.
    pub audio_type: String,
    /// Whether the server keeps a copy.
    pub download: Download,
    /// Why downloading failed. Only for those who manage podcasts.
    pub download_error: Option<String>,
    /// Size of the server's copy, or else what the feed says.
    pub size: Option<i64>,
    /// Your own.
    pub progress: Option<Progress>,
}

#[derive(FromRow)]
struct EpisodeRow {
    id: String,
    podcast_id: String,
    title: String,
    published_at: i64,
    duration_ms: Option<i64>,
    season: Option<i64>,
    number: Option<i64>,
    audio_type: String,
    download: Download,
    download_error: Option<String>,
    size: Option<i64>,
    position_ms: Option<i64>,
    finished: Option<bool>,
    updated_at: Option<i64>,
}

impl EpisodeRow {
    fn shown(self, viewer: &Viewer) -> Episode {
        Episode {
            progress: match (self.position_ms, self.finished, self.updated_at) {
                (Some(position_ms), Some(finished), Some(updated_at)) => {
                    Some(Progress { position_ms, finished, updated_at })
                }
                _ => None,
            },
            id: self.id,
            podcast_id: self.podcast_id,
            title: self.title,
            published_at: self.published_at,
            duration_ms: self.duration_ms,
            season: self.season,
            number: self.number,
            audio_type: self.audio_type,
            download: self.download,
            download_error: self.download_error.filter(|_| viewer.can_manage_podcasts()),
            size: self.size,
        }
    }
}

/// Episodes with the viewer's place in each. The first binding is the viewer's id.
fn episodes(viewer: &Viewer) -> QueryBuilder {
    let mut query = QueryBuilder::new(
        "SELECT e.id, e.podcast_id, e.title, e.published_at,
                COALESCE(p.duration_ms, e.duration_ms) AS duration_ms, e.season, e.number, e.audio_type,
                e.download, e.download_error, COALESCE(e.file_size, e.size) AS size,
                p.position_ms, p.finished, p.updated_at
         FROM episodes e LEFT JOIN episode_progress p ON p.episode_id = e.id AND p.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    query
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PodcastDetail {
    pub podcast: Podcast,
    pub description: Vec<NoteBlock>,
    pub site_url: Option<String>,
    /// Only for those who manage podcasts, as it may hold a secret.
    pub feed_url: Option<String>,
    pub auto_download: bool,
    /// How many automatically downloaded episodes are kept; 0 keeps all.
    pub keep: i64,
    /// Newest first, 50 to a page.
    pub episodes: Vec<Episode>,
    /// Whether there is an older page.
    pub more: bool,
}

#[derive(FromRow)]
struct Settings {
    description: String,
    site_url: Option<String>,
    feed_url: String,
    auto_download: bool,
    keep: i64,
}

pub async fn detail(db: &Db, viewer: &Viewer, id: &str, page: i64) -> Result<PodcastDetail> {
    let podcast = summary(db, viewer, id).await?;
    let settings: Settings = db::query_as(
        "SELECT description, site_url, feed_url, auto_download, keep FROM podcasts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&db.read)
    .await?
    .ok_or_else(not_found)?;
    let offset = page.max(0).saturating_mul(PAGE);
    let mut query = episodes(viewer);
    query.push(" WHERE e.podcast_id = ").push_bind(id.to_owned());
    query.push(" ORDER BY e.published_at DESC, e.id LIMIT ").push_bind(PAGE);
    query.push(" OFFSET ").push_bind(offset);
    let rows: Vec<EpisodeRow> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(PodcastDetail {
        more: podcast.episode_count > offset.saturating_add(PAGE),
        podcast,
        description: stored_notes(&settings.description),
        site_url: settings.site_url,
        feed_url: viewer.can_manage_podcasts().then_some(settings.feed_url),
        auto_download: settings.auto_download,
        keep: settings.keep,
        episodes: rows.into_iter().map(|row| row.shown(viewer)).collect(),
    })
}

#[derive(Debug, Serialize, ToSchema)]
pub struct EpisodeDetail {
    pub episode: Episode,
    pub podcast_title: String,
    pub cover: Option<Cover>,
    pub notes: Vec<NoteBlock>,
}

#[derive(FromRow)]
struct Around {
    notes: String,
    title: String,
    cover_hash: Option<String>,
    cover_width: Option<i64>,
    cover_height: Option<i64>,
}

pub async fn episode(db: &Db, viewer: &Viewer, id: &str) -> Result<EpisodeDetail> {
    let mut query = episodes(viewer);
    query.push(" WHERE e.id = ").push_bind(id.to_owned());
    let row: Option<EpisodeRow> = query.build_query_as().fetch_optional(&db.read).await?;
    let episode = row.ok_or_else(no_episode)?.shown(viewer);
    let around: Around = db::query_as(
        "SELECT e.notes, p.title, p.cover_hash, p.cover_width, p.cover_height
         FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE e.id = ?",
    )
    .bind(id)
    .fetch_optional(&db.read)
    .await?
    .ok_or_else(no_episode)?;
    Ok(EpisodeDetail {
        episode,
        podcast_title: around.title,
        cover: cover(around.cover_hash, around.cover_width, around.cover_height),
        notes: stored_notes(&around.notes),
    })
}

/// Episodes the viewer has begun and not finished, the one heard last first.
pub async fn started(db: &Db, viewer: &Viewer) -> Result<Vec<EpisodeDetail>> {
    let ids: Vec<String> = db::query_scalar(
        "SELECT episode_id FROM episode_progress WHERE user_id = ? AND position_ms > 0 AND NOT finished
         ORDER BY updated_at DESC LIMIT 12",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let mut found = episode(db, viewer, &id).await?;
        // Not shown in the list, and they can be long.
        found.notes.clear();
        out.push(found);
    }
    Ok(out)
}

fn address(error: OutboundError) -> AppError {
    match error {
        OutboundError::NotAllowed(host) => AppError::invalid(
            "address_not_allowed",
            format!(
                "Connecting to {host} isn't allowed. An administrator can allow addresses on your own \
                 network with SHELFPHONIC_PODCAST_ALLOW."
            ),
        ),
        _ => AppError::invalid(
            "invalid_feed_address",
            "Type the address of the feed. It begins with http:// or https:// and holds no password.",
        ),
    }
}

fn check_keep(keep: i64) -> Result<i64> {
    if (0..=MAX_KEEP).contains(&keep) {
        Ok(keep)
    } else {
        Err(AppError::invalid("invalid_keep", "Keep between 1 and 100 episodes, or 0 for all."))
    }
}

async fn room_for(db: &Db) -> Result<i64> {
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM podcasts").fetch_one(&db.write).await?;
    if count >= MAX_PODCASTS {
        return Err(AppError::conflict("too_many_podcasts", "Remove a podcast before adding another."));
    }
    Ok(MAX_PODCASTS - count)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPodcast {
    feed_url: String,
    /// Download new episodes to the server.
    #[serde(default)]
    auto_download: bool,
    /// How many of those to keep; 0 keeps all.
    #[serde(default)]
    keep: i64,
}

fn already() -> AppError {
    AppError::conflict("already_subscribed", "That podcast is already here.")
}

/// Subscribes to a feed. It is read first, so a wrong address adds nothing.
pub async fn add(app: &App, viewer: &Viewer, new: NewPodcast) -> Result<Podcast> {
    let keep = check_keep(new.keep)?;
    let url = app.podcasts.outbound.check_resource(new.feed_url.trim()).map_err(address)?;
    room_for(&app.db).await?;
    let known: bool = db::query_scalar("SELECT EXISTS (SELECT 1 FROM podcasts WHERE feed_url = ?)")
        .bind(url.as_str())
        .fetch_one(&app.db.read)
        .await?;
    if known {
        return Err(already());
    }
    let read = refresh::read(app, url.as_str(), None, None)
        .await
        .map_err(|why| AppError::invalid("feed_unreadable", why))?
        .ok_or_else(|| AppError::invalid("feed_unreadable", "The feed gave no content."))?;
    let id = new_id();
    db::query(
        "INSERT INTO podcasts (id, feed_url, title, auto_download, keep, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(url.as_str())
    .bind(&read.feed.title)
    .bind(new.auto_download)
    .bind(keep)
    .bind(now_ms())
    .execute(&app.db.write)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => already(),
        _ => error.into(),
    })?;
    refresh::apply(app, &id, read).await?;
    summary(&app.db, viewer, &id).await
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PodcastPatch {
    auto_download: Option<bool>,
    keep: Option<i64>,
}

pub async fn update(app: &App, id: &str, patch: PodcastPatch) -> Result<()> {
    let keep = patch.keep.map(check_keep).transpose()?;
    let mut tx = app.db.write.begin().await?;
    let before: bool = db::query_scalar("SELECT auto_download FROM podcasts WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(not_found)?;
    db::query(
        "UPDATE podcasts SET auto_download = COALESCE(?2, auto_download), keep = COALESCE(?3, keep) WHERE id = ?1",
    )
    .bind(id)
    .bind(patch.auto_download)
    .bind(keep)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // Turned on just now: begin with the newest episode, not the whole back catalogue.
    if !before && patch.auto_download == Some(true) {
        let newest: Option<String> = db::query_scalar(
            "SELECT id FROM episodes WHERE podcast_id = ? ORDER BY published_at DESC, id LIMIT 1",
        )
        .bind(id)
        .fetch_optional(&app.db.read)
        .await?;
        if let Some(episode) = newest {
            download::queue_automatic(app, &episode).await?;
        }
    }
    download::retain(app, id).await
}

/// Where a podcast's downloaded episodes are.
fn folder(config: &Config, podcast_id: &str) -> PathBuf {
    config.podcasts_dir().join(podcast_id)
}

/// Unsubscribes. Episodes, places, history and downloaded copies go with it.
pub async fn remove(app: &App, id: &str) -> Result<()> {
    let done = db::query("DELETE FROM podcasts WHERE id = ?").bind(id).execute(&app.db.write).await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    if let Err(error) = tokio::fs::remove_dir_all(folder(&app.config, id)).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(podcast = id, %error, "cannot remove downloaded episodes");
    }
    Ok(())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Imported {
    /// Feeds added. Their episodes appear as each is read.
    pub added: usize,
    /// Already subscribed to.
    pub already: usize,
    /// Addresses that may not be connected to.
    pub refused: usize,
}

pub async fn import_opml(app: &App, opml: &str) -> Result<Imported> {
    let outlines = feed::parse_opml(opml).map_err(|_| {
        AppError::invalid("not_opml", "This isn't an OPML file. Export one from your podcast app.")
    })?;
    if outlines.is_empty() {
        return Err(AppError::invalid("no_feeds", "The file names no podcast feeds."));
    }
    let mut room = room_for(&app.db).await?;
    let mut done = Imported { added: 0, already: 0, refused: 0 };
    let mut tx = app.db.write.begin().await?;
    for outline in outlines {
        let Ok(url) = app.podcasts.outbound.check_resource(&outline.feed) else {
            done.refused += 1;
            continue;
        };
        if room <= 0 {
            return Err(AppError::conflict(
                "too_many_podcasts",
                "The list would make more than 1000 podcasts.",
            ));
        }
        let title =
            if outline.title.is_empty() { url.host_str().unwrap_or("Podcast") } else { &outline.title };
        let inserted = db::query(
            "INSERT INTO podcasts (id, feed_url, title, created_at) VALUES (?, ?, ?, ?)
             ON CONFLICT (feed_url) DO NOTHING",
        )
        .bind(new_id())
        .bind(url.as_str())
        .bind(title)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 1 {
            done.added += 1;
            room -= 1;
        } else {
            done.already += 1;
        }
    }
    tx.commit().await?;
    app.podcasts.feeds_waiting.notify_one();
    Ok(done)
}

pub async fn export_opml(db: &Db) -> Result<String> {
    let rows: Vec<(String, String)> =
        db::query_as("SELECT title, feed_url FROM podcasts ORDER BY title COLLATE NOCASE, id")
            .fetch_all(&db.read)
            .await?;
    Ok(feed::write_opml(rows.iter().map(|(title, url)| (title.as_str(), url.as_str()))))
}

/// The hash of a podcast's artwork.
pub async fn cover_hash(db: &Db, id: &str) -> Result<String> {
    let found: Option<Option<String>> = db::query_scalar("SELECT cover_hash FROM podcasts WHERE id = ?")
        .bind(id)
        .fetch_optional(&db.read)
        .await?;
    found
        .ok_or_else(not_found)?
        .ok_or_else(|| AppError::not_found("no_cover", "This podcast has no artwork."))
}
