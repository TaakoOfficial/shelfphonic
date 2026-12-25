//! Copies of episodes in the data folder, one download at a time. The queue is the
//! `download` column, so it survives restarts.

use crate::db;
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::time::Duration;

use shelfphonic_media::feed::MEDIA_TYPES;
use sqlx::FromRow;
use tokio::io::AsyncWriteExt;

use super::{folder, no_episode};
use crate::App;
use crate::db::now_ms;
use crate::error::{AppError, Result};

const MB: u64 = 1024 * 1024;
const WITHIN: Duration = Duration::from_secs(2 * 60 * 60);
/// How often a running download looks whether it is still wanted.
const LOOK_EVERY: u64 = 4 * MB;
const MAX_QUEUED: i64 = 500;

/// The file an episode is kept in.
pub(super) fn file_name(episode_id: &str, audio_type: &str) -> String {
    let ending = MEDIA_TYPES.iter().find(|(kind, _)| *kind == audio_type).map_or("mp3", |(_, e)| e);
    format!("{episode_id}.{ending}")
}

/// Asks for a copy of an episode. Asking again after a failure tries again.
pub async fn queue(app: &App, episode_id: &str) -> Result<()> {
    let waiting: i64 = db::query_scalar("SELECT COUNT(*) FROM episodes WHERE download = 'queued'")
        .fetch_one(&app.db.write)
        .await?;
    if waiting >= MAX_QUEUED {
        return Err(AppError::conflict("queue_full", "Wait for the downloads in the queue to finish."));
    }
    // A person's wish outranks the setting, so retention leaves it alone from here on.
    let done = db::query(
        "UPDATE episodes SET download_auto = FALSE,
                queued_at = CASE WHEN download IN ('none', 'failed') THEN ?2 ELSE queued_at END,
                download_error = CASE WHEN download = 'failed' THEN NULL ELSE download_error END,
                download = CASE WHEN download IN ('none', 'failed') THEN 'queued' ELSE download END
         WHERE id = ?1",
    )
    .bind(episode_id)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    if done.rows_affected() == 0 {
        return Err(no_episode());
    }
    app.podcasts.downloads_waiting.notify_one();
    Ok(())
}

pub(super) async fn queue_automatic(app: &App, episode_id: &str) -> Result<()> {
    db::query(
        "UPDATE episodes SET download = 'queued', download_auto = TRUE, queued_at = ?2
         WHERE id = ?1 AND download = 'none'",
    )
    .bind(episode_id)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    app.podcasts.downloads_waiting.notify_one();
    Ok(())
}

async fn delete_file(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "cannot remove a downloaded episode");
    }
}

/// Removes the server's copy, or takes an episode out of the queue. A running download
/// notices and stops.
pub async fn discard(app: &App, episode_id: &str) -> Result<()> {
    let (podcast_id, audio_type): (String, String) =
        db::query_as("SELECT podcast_id, audio_type FROM episodes WHERE id = ?")
            .bind(episode_id)
            .fetch_optional(&app.db.read)
            .await?
            .ok_or_else(no_episode)?;
    db::query(
        "UPDATE episodes SET download = 'none', download_auto = FALSE, download_error = NULL, file_size = NULL
         WHERE id = ?",
    )
    .bind(episode_id)
    .execute(&app.db.write)
    .await?;
    delete_file(&folder(&app.config, &podcast_id).join(file_name(episode_id, &audio_type))).await;
    Ok(())
}

/// Removes automatic downloads beyond the number this podcast keeps, oldest first.
pub(super) async fn retain(app: &App, podcast_id: &str) -> Result<()> {
    let old: Vec<String> = db::query_scalar(
        "SELECT e.id FROM episodes e JOIN podcasts p ON p.id = e.podcast_id
         WHERE e.podcast_id = ? AND p.keep > 0 AND e.download = 'done' AND e.download_auto
         ORDER BY e.published_at DESC, e.id LIMIT 9223372036854775807
         OFFSET (SELECT keep FROM podcasts WHERE id = ?)",
    )
    .bind(podcast_id)
    .bind(podcast_id)
    .fetch_all(&app.db.read)
    .await?;
    for episode in old {
        discard(app, &episode).await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Waiting {
    id: String,
    podcast_id: String,
    audio_url: String,
    audio_type: String,
    size: Option<i64>,
}

async fn claim(app: &App) -> Result<Option<Waiting>> {
    Ok(db::query_as(
        "UPDATE episodes SET download = 'downloading'
         WHERE id = (SELECT id FROM episodes WHERE download = 'queued' ORDER BY queued_at NULLS FIRST, id LIMIT 1)
         RETURNING id, podcast_id, audio_url, audio_type, size",
    )
    .fetch_optional(&app.db.write)
    .await?)
}

enum Failure {
    /// Someone withdrew the wish for this copy.
    Unwanted,
    Because(String),
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Because(match error.kind() {
            std::io::ErrorKind::StorageFull => "The disk that holds the data folder is full.".into(),
            kind => format!("The file could not be written: {kind}."),
        })
    }
}

async fn wanted(app: &App, episode_id: &str) -> bool {
    db::query_scalar::<bool>("SELECT download = 'downloading' FROM episodes WHERE id = ?")
        .bind(episode_id)
        .fetch_optional(&app.db.read)
        .await
        .is_ok_and(|found| found == Some(true))
}

/// The most this download may take up, and what to say if it needs more.
async fn allowance(app: &App) -> std::result::Result<(u64, String), Failure> {
    let used: i64 = db::query_scalar(
        "SELECT CAST(COALESCE(SUM(file_size), 0) AS BIGINT) FROM episodes WHERE download = 'done'",
    )
    .fetch_one(&app.db.write)
    .await
    .map_err(|_| Failure::Because("The database reported an error.".into()))?;
    let each = app.config.podcast_max_episode_mb.saturating_mul(MB);
    let left = app.config.podcast_max_mb.saturating_mul(MB).saturating_sub(u64::try_from(used).unwrap_or(0));
    let room = crate::instance::usage::room(app)
        .await
        .map_err(|_| Failure::Because("The database reported an error.".into()))?;
    if let Some(room) = room
        && room < left.min(each)
    {
        return Ok((room, "This server's storage limit is reached, so there isn't room.".into()));
    }
    Ok(if left < each {
        let full = format!(
            "Downloads may take {} MB in all, and there isn't room. Remove some, or raise \
             SHELFPHONIC_PODCAST_MAX_MB.",
            app.config.podcast_max_mb
        );
        (left, full)
    } else {
        let long = format!(
            "The episode is larger than {} MB, the most for one (SHELFPHONIC_PODCAST_MAX_EPISODE_MB).",
            app.config.podcast_max_episode_mb
        );
        (each, long)
    })
}

async fn fetch(app: &App, episode: &Waiting, partial: &Path) -> std::result::Result<u64, Failure> {
    let (limit, too_much) = allowance(app).await?;
    let too_much = || Failure::Because(too_much.clone());
    if episode.size.and_then(|s| u64::try_from(s).ok()).is_some_and(|size| size > limit) {
        return Err(too_much());
    }
    let why = |e| Failure::Because(super::refresh::why(&e));
    let mut found = app.podcasts.outbound.fetch(&episode.audio_url, &[]).await.map_err(why)?;
    if found.status() != 200 {
        return Err(Failure::Because(format!("The server answered with error {}.", found.status())));
    }
    if found.header("content-type").is_some_and(|kind| kind.starts_with("text/html")) {
        return Err(Failure::Because("The server sent a web page instead of the episode.".into()));
    }
    let promised: Option<u64> = found.header("content-length").and_then(|v| v.parse().ok());
    if promised.is_some_and(|length| length > limit) {
        return Err(too_much());
    }
    let mut file = tokio::fs::File::create(partial).await?;
    let (mut written, mut looked) = (0u64, 0u64);
    while let Some(piece) = found.chunk().await.map_err(why)? {
        written += piece.len() as u64;
        if written > limit {
            return Err(too_much());
        }
        file.write_all(&piece).await?;
        if written - looked >= LOOK_EVERY {
            looked = written;
            if !wanted(app, &episode.id).await {
                return Err(Failure::Unwanted);
            }
        }
    }
    if written == 0 || promised.is_some_and(|length| length != written) {
        return Err(Failure::Because("The episode arrived incomplete.".into()));
    }
    file.sync_all().await?;
    Ok(written)
}

async fn download(app: &App, episode: Waiting) -> Result<()> {
    let dir = folder(&app.config, &episode.podcast_id);
    let target = dir.join(file_name(&episode.id, &episode.audio_type));
    let partial: PathBuf = target.with_extension("part");
    let outcome = async {
        tokio::fs::create_dir_all(&dir).await?;
        let size = tokio::time::timeout(WITHIN, fetch(app, &episode, &partial))
            .await
            .map_err(|_| Failure::Because("The download took longer than two hours.".into()))??;
        tokio::fs::rename(&partial, &target).await?;
        Ok::<_, Failure>(size)
    }
    .await;
    match outcome {
        Ok(size) => {
            let done = db::query(
                "UPDATE episodes SET download = 'done', download_error = NULL, file_size = ?2
                 WHERE id = ?1 AND download = 'downloading'",
            )
            .bind(&episode.id)
            .bind(i64::try_from(size).unwrap_or(i64::MAX))
            .execute(&app.db.write)
            .await?;
            if done.rows_affected() == 0 {
                delete_file(&target).await;
            }
            retain(app, &episode.podcast_id).await?;
        }
        Err(failure) => {
            delete_file(&partial).await;
            if let Failure::Because(why) = failure {
                db::query(
                    "UPDATE episodes SET download = 'failed', download_error = ?2
                     WHERE id = ?1 AND download = 'downloading'",
                )
                .bind(&episode.id)
                .bind(why)
                .execute(&app.db.write)
                .await?;
            }
        }
    }
    Ok(())
}

/// Puts downloads cut off by a restart back in the queue, without their partial files.
pub async fn recover(app: &App) -> Result<()> {
    let cut: Vec<(String, String, String)> =
        db::query_as("SELECT id, podcast_id, audio_type FROM episodes WHERE download = 'downloading'")
            .fetch_all(&app.db.write)
            .await?;
    for (id, podcast, audio_type) in cut {
        let target = folder(&app.config, &podcast).join(file_name(&id, &audio_type));
        delete_file(&target.with_extension("part")).await;
    }
    db::query("UPDATE episodes SET download = 'queued' WHERE download = 'downloading'")
        .execute(&app.db.write)
        .await?;
    Ok(())
}

pub async fn work(app: Weak<App>) {
    let Some(wake) = app.upgrade().map(|app| app.podcasts.downloads_waiting.clone()) else { return };
    if let Some(app) = app.upgrade()
        && let Err(error) = recover(&app).await
    {
        tracing::error!(%error, "cannot restart downloads");
    }
    loop {
        let Some(app) = app.upgrade() else { return };
        let next = if app.instance.suspended() { Ok(None) } else { claim(&app).await };
        match next {
            Ok(Some(episode)) => {
                let id = episode.id.clone();
                if let Err(error) = download(&app, episode).await {
                    tracing::error!(episode = %id, %error, "cannot record a download");
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "cannot read the download queue"),
        }
        drop(app);
        let _ = tokio::time::timeout(Duration::from_secs(60), wake.notified()).await;
    }
}
