//! Reads feeds and brings the stored episodes up to date.

use crate::db;
use std::collections::HashSet;
use std::sync::Weak;
use std::time::Duration;

use shelfphonic_media::cover;
use shelfphonic_media::feed::{self, Feed};
use shelfphonic_storage::{FetchError, Fetched, OutboundError};
use sqlx::FromRow;

use super::{download, not_found};
use crate::App;
use crate::db::{new_id, now_ms};
use crate::email::notify;
use crate::error::Result;

const MAX_FEED_BYTES: usize = 20 * 1024 * 1024;
const MAX_ARTWORK_BYTES: usize = 10 * 1024 * 1024;
/// For the whole answer, however slowly it trickles in.
const WITHIN: Duration = Duration::from_secs(90);
/// At most this many new episodes are downloaded by one refresh.
const AUTOMATIC: i64 = 3;
/// Rows kept per podcast, so that a feed that renames its episodes forever cannot grow
/// without limit.
const MAX_ROWS: i64 = 5000;

/// A feed that has just been read.
pub(super) struct Read {
    pub feed: Feed,
    etag: Option<String>,
    last_modified: Option<String>,
}

/// What to tell a person. Never holds the address, which may be secret.
pub(super) fn why(error: &FetchError) -> String {
    match error {
        FetchError::Refused(OutboundError::NotAllowed(host)) => format!(
            "The feed leads to {host}, which may not be connected to. An administrator can allow \
             addresses on your own network with SHELFPHONIC_PODCAST_ALLOW."
        ),
        FetchError::Refused(_) => "The feed leads to an address that can't be used.".into(),
        other => format!("Could not fetch it: {other}."),
    }
}

/// The whole body, if it is no longer than `limit`.
async fn body(found: &mut Fetched, limit: usize) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(piece) = found.chunk().await.map_err(|e| why(&e))? {
        if out.len() + piece.len() > limit {
            return Err(format!("It is larger than {} MB.", limit / (1024 * 1024)));
        }
        out.extend_from_slice(&piece);
    }
    Ok(out)
}

/// Fetches and parses a feed. `None` if it has not changed since `etag` or `last_modified`.
/// The error is a sentence for a person.
pub(super) async fn read(
    app: &App,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> std::result::Result<Option<Read>, String> {
    let Ok(Ok(_turn)) = tokio::time::timeout(Duration::from_secs(30), app.podcasts.fetching.acquire()).await
    else {
        return Err("The server is busy reading other feeds. Try again shortly.".into());
    };
    let fetched = async {
        let mut headers = vec![("accept", "application/rss+xml, application/xml;q=0.9, */*;q=0.5")];
        if let Some(etag) = etag {
            headers.push(("if-none-match", etag));
        }
        if let Some(date) = last_modified {
            headers.push(("if-modified-since", date));
        }
        let mut found = app.podcasts.outbound.fetch(url, &headers).await.map_err(|e| why(&e))?;
        match found.status() {
            304 => return Ok(None),
            200 => {}
            status => return Err(format!("The feed's server answered with error {status}.")),
        }
        let remembered = |name| found.header(name).filter(|v| v.len() <= 500).map(str::to_owned);
        let (etag, last_modified) = (remembered("etag"), remembered("last-modified"));
        let bytes = body(&mut found, MAX_FEED_BYTES).await?;
        Ok(Some((bytes, etag, last_modified)))
    };
    let Some((bytes, etag, last_modified)) = tokio::time::timeout(WITHIN, fetched)
        .await
        .map_err(|_| "The feed took too long to arrive.".to_owned())??
    else {
        return Ok(None);
    };
    let feed = tokio::task::spawn_blocking(move || feed::parse(&bytes))
        .await
        .map_err(|_| "The feed could not be read.".to_owned())?
        .map_err(|_| "That address doesn't give a podcast feed.".to_owned())?;
    Ok(Some(Read { feed, etag, last_modified }))
}

/// Stores the artwork if it can be had. A podcast without it is shown with a plain cover.
async fn artwork(app: &App, url: &str) -> Option<cover::StoredCover> {
    let fetched = async {
        let mut found = app.podcasts.outbound.fetch(url, &[("accept", "image/*")]).await.ok()?;
        if found.status() != 200 {
            return None;
        }
        body(&mut found, MAX_ARTWORK_BYTES).await.ok()
    };
    let bytes = tokio::time::timeout(WITHIN, fetched).await.ok()??;
    let dir = app.config.covers_dir();
    tokio::task::spawn_blocking(move || cover::store(&dir, &bytes).ok()).await.ok()?
}

#[derive(FromRow)]
struct Known {
    auto_download: bool,
    keep: i64,
    artwork_url: Option<String>,
    cover_hash: Option<String>,
    refreshed_at: Option<i64>,
}

pub(super) async fn apply(app: &App, id: &str, read: Read) -> Result<()> {
    let Read { feed, etag, last_modified } = read;
    let known: Known = db::query_as(
        "SELECT auto_download, keep, artwork_url, cover_hash, refreshed_at FROM podcasts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&app.db.read)
    .await?
    .ok_or_else(not_found)?;
    let changed = feed.image != known.artwork_url || known.cover_hash.is_none();
    let image = match &feed.image {
        Some(url) if changed => artwork(app, url).await,
        _ => None,
    };
    let guids: HashSet<String> = db::query_scalar("SELECT guid FROM episodes WHERE podcast_id = ?")
        .bind(id)
        .fetch_all(&app.db.read)
        .await?
        .into_iter()
        .collect();
    let now = now_ms();
    // Newest first, as the parser leaves them.
    let mut new = Vec::new();
    let mut tx = app.db.write.begin().await?;
    let updated = db::query(
        "UPDATE podcasts SET title = ?2, author = ?3, description = ?4, site_url = ?5, artwork_url = ?6,
                etag = ?7, last_modified = ?8, checked_at = ?9, refreshed_at = ?9, last_error = NULL
         WHERE id = ?1",
    )
    .bind(id)
    .bind(&feed.title)
    .bind(&feed.author)
    .bind(serde_json::to_string(&feed.description).unwrap_or_else(|_| "[]".into()))
    .bind(&feed.site)
    .bind(&feed.image)
    .bind(etag)
    .bind(last_modified)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(not_found());
    }
    if let Some(image) = image {
        db::query("UPDATE podcasts SET cover_hash = ?2, cover_width = ?3, cover_height = ?4 WHERE id = ?1")
            .bind(id)
            .bind(image.hash)
            .bind(i64::from(image.width))
            .bind(i64::from(image.height))
            .execute(&mut *tx)
            .await?;
    }
    for episode in &feed.episodes {
        let new_row = new_id();
        // Stored before identifiers were shortened: renamed, so that it keeps its progress.
        let before =
            episode.uncut_guid.as_ref().filter(|g| guids.contains(*g) && !guids.contains(&episode.guid));
        if let Some(before) = before {
            db::query("UPDATE episodes SET guid = ?3 WHERE podcast_id = ?1 AND guid = ?2")
                .bind(id)
                .bind(before)
                .bind(&episode.guid)
                .execute(&mut *tx)
                .await?;
        }
        db::query(
            "INSERT INTO episodes (id, podcast_id, guid, title, notes, audio_url, audio_type, size,
                    duration_ms, published_at, season, number, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (podcast_id, guid) DO UPDATE SET title = excluded.title, notes = excluded.notes,
                    audio_url = excluded.audio_url, audio_type = excluded.audio_type, size = excluded.size,
                    duration_ms = excluded.duration_ms, published_at = excluded.published_at,
                    season = excluded.season, number = excluded.number",
        )
        .bind(&new_row)
        .bind(id)
        .bind(&episode.guid)
        .bind(&episode.title)
        .bind(serde_json::to_string(&episode.notes).unwrap_or_else(|_| "[]".into()))
        .bind(&episode.audio)
        .bind(episode.audio_type)
        .bind(episode.size)
        .bind(episode.duration_ms)
        .bind(episode.published)
        .bind(episode.season)
        .bind(episode.number)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if before.is_none() && !guids.contains(&episode.guid) {
            new.push(new_row);
        }
    }
    db::query(
        "DELETE FROM episodes WHERE id IN (
             SELECT id FROM episodes WHERE podcast_id = ?1 ORDER BY published_at DESC, created_at DESC
             LIMIT 9223372036854775807 OFFSET ?2)
           AND download = 'none'
           AND NOT EXISTS (SELECT 1 FROM episode_progress WHERE episode_id = episodes.id)
           AND NOT EXISTS (SELECT 1 FROM episode_sessions WHERE episode_id = episodes.id)",
    )
    .bind(id)
    .bind(MAX_ROWS)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // The first reading brings the whole back catalogue, which is not news.
    if known.refreshed_at.is_some() {
        notify::new_episodes(app, id, &new).await;
    }

    if known.auto_download {
        // The first reading brings the whole back catalogue, of which only the newest is wanted.
        let mut wanted = if known.refreshed_at.is_none() { 1 } else { AUTOMATIC };
        if known.keep > 0 {
            wanted = wanted.min(known.keep);
        }
        for episode in new.iter().take(usize::try_from(wanted).unwrap_or(1)) {
            download::queue_automatic(app, episode).await?;
        }
    }
    download::retain(app, id).await
}

/// Reads a podcast's feed again. The error says why it could not be read.
pub async fn refresh(app: &App, id: &str) -> Result<std::result::Result<(), String>> {
    let (url, etag, last_modified): (String, Option<String>, Option<String>) =
        db::query_as("SELECT feed_url, etag, last_modified FROM podcasts WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db.read)
            .await?
            .ok_or_else(not_found)?;
    match read(app, &url, etag.as_deref(), last_modified.as_deref()).await {
        Ok(Some(found)) => apply(app, id, found).await?,
        Ok(None) => {
            db::query(
                "UPDATE podcasts SET checked_at = ?2, refreshed_at = ?2, last_error = NULL WHERE id = ?1",
            )
            .bind(id)
            .bind(now_ms())
            .execute(&app.db.write)
            .await?;
        }
        Err(why) => {
            db::query("UPDATE podcasts SET checked_at = ?2, last_error = ?3 WHERE id = ?1")
                .bind(id)
                .bind(now_ms())
                .bind(&why)
                .execute(&app.db.write)
                .await?;
            return Ok(Err(why));
        }
    }
    Ok(Ok(()))
}

/// The feed that has waited longest, among those never read and those due again.
async fn due(app: &App) -> Result<Option<String>> {
    let every = i64::try_from(app.config.podcast_refresh_minutes).unwrap_or(i64::MAX);
    Ok(db::query_scalar(
        "SELECT id FROM podcasts
         WHERE checked_at IS NULL OR (?1 > 0 AND ?2 - checked_at >= ?1 * 60000)
         ORDER BY checked_at NULLS FIRST, created_at LIMIT 1",
    )
    .bind(every)
    .bind(now_ms())
    .fetch_optional(&app.db.read)
    .await?)
}

/// Keeps feeds up to date while the server runs, one at a time.
pub async fn work(app: Weak<App>) {
    let Some(wake) = app.upgrade().map(|app| app.podcasts.feeds_waiting.clone()) else { return };
    loop {
        let Some(app) = app.upgrade() else { return };
        let next = if app.instance.suspended() { Ok(None) } else { due(&app).await };
        match next {
            Ok(Some(id)) => {
                if let Err(error) = refresh(&app, &id).await {
                    tracing::warn!(podcast = %id, %error, "cannot refresh a podcast");
                    // Stamped anyway, so that one broken podcast cannot hold up the rest.
                    let _ = db::query("UPDATE podcasts SET checked_at = ? WHERE id = ?")
                        .bind(now_ms())
                        .bind(&id)
                        .execute(&app.db.write)
                        .await;
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "cannot look for podcasts to refresh"),
        }
        drop(app);
        let _ = tokio::time::timeout(Duration::from_secs(60), wake.notified()).await;
    }
}
