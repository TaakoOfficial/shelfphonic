//! Each person's place in an episode, and their listening to podcasts. The rules are those
//! of audiobooks: the newest report wins (docs/decisions/0006-progress.md).

use crate::db;
use crate::db::Conn;
use serde::Deserialize;
use serde_json::Value;
use sqlx::FromRow;
use utoipa::ToSchema;

use super::no_episode;
use crate::auth::Viewer;
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use crate::listening::utc_day;
use crate::progress::{Progress, is_end};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EpisodeReport {
    position_ms: i64,
    /// Leave out to let the server decide: the last moments count as finished.
    finished: Option<bool>,
    /// How long ago the person was at this position.
    #[serde(default)]
    #[schema(minimum = 0)]
    age_ms: i64,
    /// The length as the player measured it, which feeds often get wrong.
    duration_ms: Option<i64>,
}

impl EpisodeReport {
    /// A report from somewhere that does not measure the episode's length.
    pub fn at(position_ms: i64, finished: Option<bool>, age_ms: i64) -> Self {
        Self { position_ms, finished, age_ms, duration_ms: None }
    }
}

async fn length(db: &Db, id: &str) -> Result<Option<i64>> {
    db::query_scalar("SELECT duration_ms FROM episodes WHERE id = ?")
        .bind(id)
        .fetch_optional(&db.read)
        .await?
        .ok_or_else(no_episode)
}

async fn load(conn: &mut Conn, viewer: &Viewer, id: &str) -> sqlx::Result<Option<Progress>> {
    db::query_as(
        "SELECT position_ms, finished, updated_at FROM episode_progress WHERE user_id = ? AND episode_id = ?",
    )
    .bind(&viewer.user_id)
    .bind(id)
    .fetch_optional(conn)
    .await
}

pub async fn progress(db: &Db, viewer: &Viewer, id: &str) -> Result<Option<Progress>> {
    length(db, id).await?;
    Ok(load(&mut *db.read.acquire().await?, viewer, id).await?)
}

/// Stores a report unless something newer is known. Returns what holds afterwards.
pub async fn report(db: &Db, viewer: &Viewer, id: &str, report: EpisodeReport) -> Result<Progress> {
    if report.position_ms < 0 || report.age_ms < 0 {
        return Err(AppError::invalid("invalid_progress", "Position and age can't be negative."));
    }
    let listed = length(db, id).await?;
    let measured = report.duration_ms.filter(|d| (1..=14 * DAY_MS).contains(d));
    let at = now_ms().saturating_sub(report.age_ms);
    let mut tx = db.write.begin().await?;
    let measured_before: Option<i64> = db::query_scalar::<Option<i64>>(
        "SELECT duration_ms FROM episode_progress WHERE user_id = ? AND episode_id = ?",
    )
    .bind(&viewer.user_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    let measured = measured.or(measured_before);
    let duration = measured.or(listed).unwrap_or(0);
    // Only a measured length may cut a position short: the feed's is often wrong.
    let position = measured.map_or(report.position_ms, |d| report.position_ms.min(d));
    let finished = report.finished.unwrap_or_else(|| is_end(position, duration));
    db::query(
        "INSERT INTO episode_progress (user_id, episode_id, position_ms, finished, updated_at, started_at,
                finished_at, duration_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, CASE WHEN ?4 THEN ?5 END, ?6)
         ON CONFLICT (user_id, episode_id) DO UPDATE SET position_ms = excluded.position_ms,
           finished = excluded.finished, updated_at = excluded.updated_at, duration_ms = excluded.duration_ms,
           finished_at = CASE WHEN excluded.finished
               THEN COALESCE(episode_progress.finished_at, excluded.finished_at) END
         WHERE excluded.updated_at >= episode_progress.updated_at",
    )
    .bind(&viewer.user_id)
    .bind(id)
    .bind(position)
    .bind(finished)
    .bind(at)
    .bind(measured)
    .execute(&mut *tx)
    .await?;
    let current = load(&mut tx, viewer, id).await?.ok_or_else(|| AppError::internal("progress vanished"))?;
    tx.commit().await?;
    Ok(current)
}

pub async fn forget(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    length(db, id).await?;
    db::query("DELETE FROM episode_progress WHERE user_id = ? AND episode_id = ?")
        .bind(&viewer.user_id)
        .bind(id)
        .execute(&db.write)
        .await?;
    Ok(())
}

/// A stretch of listening to an episode, as the player reports it.
pub struct Heard<'a> {
    pub id: &'a str,
    pub episode_id: &'a str,
    pub device: &'a Value,
    pub day: &'a str,
    pub start_ms: i64,
    pub position_ms: i64,
    /// The whole stretch so far.
    pub listened_ms: i64,
    pub started_at: i64,
    pub updated_at: i64,
}

/// Adds a stretch to the history, or brings the copy there up to date.
pub async fn keep(db: &Db, viewer: &Viewer, heard: &Heard<'_>) -> Result<()> {
    if uuid::Uuid::try_parse(heard.id).is_err() {
        return Err(AppError::invalid("invalid_session", "A session needs a UUID."));
    }
    length(db, heard.episode_id).await?;
    let updated_at = heard.updated_at.clamp(0, now_ms());
    let day = if heard.day.len() == 10 && heard.day.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        heard.day.to_owned()
    } else {
        utc_day(updated_at)
    };
    db::query(
        "INSERT INTO episode_sessions (id, user_id, episode_id, device, day, start_ms, position_ms,
                listened_ms, started_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET position_ms = excluded.position_ms,
                listened_ms = excluded.listened_ms,
                updated_at = MAX(episode_sessions.updated_at, excluded.updated_at)
         WHERE episode_sessions.user_id = excluded.user_id
           AND episode_sessions.episode_id = excluded.episode_id
           -- What the server itself is streaming is not replaced by a report.
           AND episode_sessions.auth_session_id IS NULL
           AND (episode_sessions.updated_at <= excluded.updated_at
                OR episode_sessions.listened_ms < excluded.listened_ms)",
    )
    .bind(heard.id)
    .bind(&viewer.user_id)
    .bind(heard.episode_id)
    .bind(heard.device.to_string())
    .bind(day)
    .bind(heard.start_ms.max(0))
    .bind(heard.position_ms.max(0))
    .bind(heard.listened_ms.clamp(0, 7 * DAY_MS))
    .bind(heard.started_at.clamp(0, updated_at))
    .bind(updated_at)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// One entry in the history: of a book's edition, or of an episode.
#[derive(FromRow)]
pub struct Listened {
    pub id: String,
    pub edition_id: Option<String>,
    pub episode_id: Option<String>,
    #[sqlx(try_from = "db::Json<Value>")]
    pub device: Value,
    pub day: String,
    pub listened_ms: i64,
    pub updated_at: i64,
}

/// Books and episodes together, newest first, and how many entries there are.
pub async fn history(db: &Db, viewer: &Viewer, limit: i64, offset: i64) -> Result<(Vec<Listened>, i64)> {
    Ok(tokio::try_join!(
        db::query_as(
            "SELECT id, edition_id, NULL AS episode_id, device, day, listened_ms, updated_at
             FROM listening_sessions WHERE user_id = ?1 AND listened_ms > 0
             UNION ALL
             SELECT id, NULL, episode_id, device, day, listened_ms, updated_at
             FROM episode_sessions WHERE user_id = ?1 AND listened_ms > 0
             ORDER BY updated_at DESC, id LIMIT ?2 OFFSET ?3",
        )
        .bind(&viewer.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&db.read),
        db::query_scalar(
            "SELECT (SELECT COUNT(*) FROM listening_sessions WHERE user_id = ?1 AND listened_ms > 0)
                  + (SELECT COUNT(*) FROM episode_sessions WHERE user_id = ?1 AND listened_ms > 0)",
        )
        .bind(&viewer.user_id)
        .fetch_one(&db.read),
    )?)
}

/// Milliseconds listened to books and podcasts on each calendar day, oldest first.
pub async fn days(db: &Db, viewer: &Viewer) -> Result<Vec<(String, i64)>> {
    Ok(db::query_as(
        "SELECT day, CAST(SUM(listened_ms) AS BIGINT) FROM (
             SELECT day, listened_ms FROM listening_sessions WHERE user_id = ?1 AND listened_ms > 0
             UNION ALL
             SELECT day, listened_ms FROM episode_sessions WHERE user_id = ?1 AND listened_ms > 0
         ) GROUP BY day ORDER BY day",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?)
}
