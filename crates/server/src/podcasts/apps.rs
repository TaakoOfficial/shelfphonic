//! What the app layer needs from podcasts: whole shows and episodes at once, and playback
//! sessions. Podcasts belong to no library, so every signed-in person sees all of them.

use crate::db;
use crate::db::QueryBuilder;
use std::collections::HashMap;

use serde_json::{Value, to_string};
use sqlx::FromRow;

use super::download::file_name;
use super::{NoteBlock, folder, no_episode, stored_notes};
use crate::App;
use crate::auth::{Auth, Viewer};
use crate::catalog::FileLocation;
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use crate::listening::utc_day;

/// No more episodes of one podcast than a feed may hold.
const MOST_EPISODES: i64 = shelfphonic_media::feed::MAX_EPISODES as i64;
/// An open session that nothing has been heard from for this long no longer streams.
const IDLE_MS: i64 = 24 * 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, FromRow)]
pub struct Show {
    pub id: String,
    pub title: String,
    pub author: String,
    description: String,
    pub cover_hash: Option<String>,
    pub created_at: i64,
    pub checked_at: Option<i64>,
    pub episode_count: i64,
    pub latest_at: Option<i64>,
    pub size: i64,
}

impl Show {
    pub fn notes(&self) -> Vec<NoteBlock> {
        stored_notes(&self.description)
    }
}

const SHOWS: &str = "SELECT p.id, p.title, p.author, p.description, p.cover_hash, p.created_at, p.checked_at,
        COUNT(e.id) AS episode_count, MAX(e.published_at) AS latest_at,
        CAST(COALESCE(SUM(COALESCE(e.file_size, e.size)), 0) AS BIGINT) AS size
     FROM podcasts p LEFT JOIN episodes e ON e.podcast_id = p.id";

/// Every podcast, or those named, by title.
pub async fn shows(db: &Db, ids: Option<&[&str]>) -> Result<Vec<Show>> {
    let mut query = QueryBuilder::new(SHOWS);
    if let Some(ids) = ids {
        query.push(" WHERE p.id IN (SELECT value FROM json_each(");
        query.push_bind(to_string(ids).unwrap_or_default()).push("))");
    }
    query.push(" GROUP BY p.id ORDER BY p.title COLLATE NOCASE, p.id");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

pub async fn show(db: &Db, id: &str) -> Result<Option<Show>> {
    Ok(shows(db, Some(&[id])).await?.pop())
}

pub async fn any(db: &Db) -> Result<bool> {
    Ok(db::query_scalar("SELECT EXISTS (SELECT 1 FROM podcasts)").fetch_one(&db.read).await?)
}

/// An episode, with the length this person's player measured where it has.
#[derive(Debug, Clone, FromRow)]
pub struct Episode {
    pub id: String,
    pub podcast_id: String,
    pub title: String,
    notes: String,
    pub audio_type: String,
    pub size: Option<i64>,
    pub duration_ms: Option<i64>,
    pub published_at: i64,
    pub season: Option<i64>,
    pub number: Option<i64>,
    pub created_at: i64,
}

impl Episode {
    pub fn notes(&self) -> Vec<NoteBlock> {
        stored_notes(&self.notes)
    }

    /// The name its file goes by.
    pub fn file_name(&self) -> String {
        file_name(&self.id, &self.audio_type)
    }
}

fn episodes(viewer: &Viewer) -> QueryBuilder {
    let mut query = QueryBuilder::new(
        "SELECT e.id, e.podcast_id, e.title, e.notes, e.audio_type, COALESCE(e.file_size, e.size) AS size,
                COALESCE(p.duration_ms, e.duration_ms) AS duration_ms, e.published_at, e.season, e.number,
                e.created_at
         FROM episodes e LEFT JOIN episode_progress p ON p.episode_id = e.id AND p.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    query
}

/// A podcast's episodes, newest first.
pub async fn of_show(db: &Db, viewer: &Viewer, podcast_id: &str) -> Result<Vec<Episode>> {
    let mut query = episodes(viewer);
    query.push(" WHERE e.podcast_id = ").push_bind(podcast_id.to_owned());
    query.push(" ORDER BY e.published_at DESC, e.id LIMIT ").push_bind(MOST_EPISODES);
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

/// Those named that exist.
pub async fn by_ids(db: &Db, viewer: &Viewer, ids: &[&str]) -> Result<HashMap<String, Episode>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut query = episodes(viewer);
    query.push(" WHERE e.id IN (SELECT value FROM json_each(");
    query.push_bind(to_string(ids).unwrap_or_default()).push("))");
    let found: Vec<Episode> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(found.into_iter().map(|e| (e.id.clone(), e)).collect())
}

pub async fn episode(db: &Db, viewer: &Viewer, id: &str) -> Result<Episode> {
    by_ids(db, viewer, &[id]).await?.remove(id).ok_or_else(no_episode)
}

/// One page of the newest episodes the viewer has not finished, and how many there are.
pub async fn latest(db: &Db, viewer: &Viewer, limit: i64, offset: i64) -> Result<(Vec<Episode>, i64)> {
    let unfinished = " WHERE NOT COALESCE(p.finished, FALSE)";
    let mut query = episodes(viewer);
    query.push(unfinished).push(" ORDER BY e.published_at DESC, e.id LIMIT ").push_bind(limit);
    query.push(" OFFSET ").push_bind(offset);
    let page = query.build_query_as().fetch_all(&db.read).await?;
    let total = db::query_scalar(
        "SELECT COUNT(*) FROM episodes e LEFT JOIN episode_progress p
             ON p.episode_id = e.id AND p.user_id = ? WHERE NOT COALESCE(p.finished, FALSE)",
    )
    .bind(&viewer.user_id)
    .fetch_one(&db.read)
    .await?;
    Ok((page, total))
}

/// A person's place in an episode, with what goes with it.
#[derive(Debug, Clone, FromRow)]
pub struct Place {
    pub episode_id: String,
    pub podcast_id: String,
    pub duration_ms: Option<i64>,
    pub position_ms: i64,
    pub finished: bool,
    pub updated_at: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// Every episode the viewer has begun or finished, the one heard last first, or just one.
pub async fn places(db: &Db, viewer: &Viewer, episode_id: Option<&str>) -> Result<Vec<Place>> {
    let mut query = QueryBuilder::new(
        "SELECT p.episode_id, e.podcast_id, COALESCE(p.duration_ms, e.duration_ms) AS duration_ms,
                p.position_ms, p.finished, p.updated_at, p.started_at, p.finished_at
         FROM episode_progress p JOIN episodes e ON e.id = p.episode_id
         WHERE (p.position_ms > 0 OR p.finished) AND p.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    if let Some(id) = episode_id {
        query.push(" AND p.episode_id = ").push_bind(id.to_owned());
    }
    query.push(" ORDER BY p.updated_at DESC, p.episode_id");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

#[derive(Debug, Clone, FromRow)]
pub struct Session {
    pub id: String,
    pub episode_id: String,
    #[sqlx(try_from = "db::Json<Value>")]
    pub device: Value,
    pub player: String,
    pub day: String,
    pub start_ms: i64,
    pub position_ms: i64,
    pub listened_ms: i64,
    pub started_at: i64,
    pub updated_at: i64,
}

const SESSIONS: &str = "SELECT s.id, s.episode_id, s.device, s.player, s.day, s.start_ms,
        s.position_ms, s.listened_ms, s.started_at, s.updated_at
     FROM episode_sessions s";

fn ended() -> AppError {
    AppError::not_found("listening_session_not_found", "That playback session has ended.")
}

/// Starts playing from the saved position, or from the beginning of a finished episode.
pub async fn start(
    db: &Db,
    viewer: &Viewer,
    episode_id: &str,
    id: &str,
    device: &Value,
    player: &str,
) -> Result<Session> {
    let position = places(db, viewer, Some(episode_id))
        .await?
        .pop()
        .filter(|p| !p.finished)
        .map_or(0, |p| p.position_ms);
    let now = now_ms();
    db::query(
        "INSERT INTO episode_sessions (id, user_id, episode_id, auth_session_id, device, player, day,
                start_ms, position_ms, listened_ms, started_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, 0, ?9, ?9)",
    )
    .bind(id)
    .bind(&viewer.user_id)
    .bind(episode_id)
    .bind(&viewer.session_id)
    .bind(device.to_string())
    .bind(player)
    .bind(utc_day(now))
    .bind(position)
    .bind(now)
    .execute(&db.write)
    .await?;
    open(db, viewer, id).await?.ok_or_else(ended)
}

/// One of the viewer's open sessions, if this is one.
pub async fn open(db: &Db, viewer: &Viewer, id: &str) -> Result<Option<Session>> {
    Ok(db::query_as(sqlx::AssertSqlSafe(format!(
        "{SESSIONS} WHERE s.id = ? AND s.user_id = ? AND s.closed_at IS NULL AND s.auth_session_id IS NOT NULL"
    )))
    .bind(id)
    .bind(&viewer.user_id)
    .fetch_optional(&db.read)
    .await?)
}

/// Adds listening time to an open session.
pub async fn sync(db: &Db, id: &str, position_ms: i64, listened_ms: i64) -> Result<()> {
    db::query(
        "UPDATE episode_sessions
         SET position_ms = ?2, listened_ms = listened_ms + ?3, updated_at = ?4 WHERE id = ?1",
    )
    .bind(id)
    .bind(position_ms.max(0))
    .bind(listened_ms.clamp(0, DAY_MS))
    .bind(now_ms())
    .execute(&db.write)
    .await?;
    Ok(())
}

/// Ends a session. Its address stops working.
pub async fn close(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    db::query("UPDATE episode_sessions SET closed_at = ? WHERE id = ? AND user_id = ? AND closed_at IS NULL")
        .bind(now_ms())
        .bind(id)
        .bind(&viewer.user_id)
        .execute(&db.write)
        .await?;
    Ok(())
}

/// Who may stream through an open session, and what. The id is the only credential, because
/// players cannot send headers; so this checks that the sign-in behind it is still good.
pub async fn streaming(db: &Db, auth: &Auth, id: &str) -> Result<Option<(Viewer, Session)>> {
    let sign_in: Option<String> = db::query_scalar(
        "SELECT auth_session_id FROM episode_sessions
         WHERE id = ? AND auth_session_id IS NOT NULL AND closed_at IS NULL AND updated_at > ?",
    )
    .bind(id)
    .bind(now_ms() - IDLE_MS)
    .fetch_optional(&db.read)
    .await?;
    let Some(sign_in) = sign_in else { return Ok(None) };
    let viewer = auth.viewer_of(&sign_in).await?.ok_or_else(ended)?;
    let session = open(db, &viewer, id).await?.ok_or_else(ended)?;
    Ok(Some((viewer, session)))
}

/// The server's own copy of an episode, if it has one.
pub async fn copy(app: &App, episode: &Episode) -> Result<Option<FileLocation>> {
    let kept: bool = db::query_scalar("SELECT download = 'done' FROM episodes WHERE id = ?")
        .bind(&episode.id)
        .fetch_optional(&app.db.read)
        .await?
        .ok_or_else(no_episode)?;
    let root = folder(&app.config, &episode.podcast_id);
    let name = episode.file_name();
    // A restored backup may name copies that are not there.
    if !kept || !tokio::fs::try_exists(root.join(&name)).await.unwrap_or(false) {
        return Ok(None);
    }
    Ok(Some(FileLocation {
        location_id: String::new(),
        provider: "local".into(),
        root: root.to_string_lossy().into_owned(),
        format: name.rsplit_once('.').map_or("", |(_, ending)| ending).to_owned(),
        path: name,
    }))
}

/// Milliseconds the viewer has listened to each podcast.
pub async fn listened(db: &Db, viewer: &Viewer) -> Result<Vec<(String, i64)>> {
    Ok(db::query_as(
        "SELECT e.podcast_id, CAST(SUM(s.listened_ms) AS BIGINT) FROM episode_sessions s
         JOIN episodes e ON e.id = s.episode_id
         WHERE s.user_id = ? AND s.listened_ms > 0 GROUP BY e.podcast_id",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?)
}

/// The sessions of the history named, open or not.
pub async fn sessions(db: &Db, viewer: &Viewer, ids: &[&str]) -> Result<HashMap<String, Session>> {
    let mut query = QueryBuilder::new(SESSIONS);
    query.push(" WHERE s.user_id = ").push_bind(viewer.user_id.clone());
    query.push(" AND s.id IN (SELECT value FROM json_each(");
    query.push_bind(to_string(ids).unwrap_or_default()).push("))");
    let found: Vec<Session> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(found.into_iter().map(|s| (s.id.clone(), s)).collect())
}
