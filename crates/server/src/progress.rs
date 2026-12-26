//! Where each person is in each audiobook. See docs/decisions/0006-progress.md.

use crate::db;
use crate::db::{Conn, QueryBuilder};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use crate::moves::{self, Since};

#[derive(Debug, Clone, PartialEq, Serialize, FromRow, ToSchema)]
pub struct Progress {
    pub position_ms: i64,
    pub finished: bool,
    /// When the person was at this position.
    pub updated_at: i64,
}

/// A position together with the recording it belongs to and its history.
#[derive(Debug, Clone, FromRow)]
pub struct Entry {
    pub edition_id: String,
    pub duration_ms: Option<i64>,
    pub position_ms: i64,
    pub finished: bool,
    pub updated_at: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// Where someone was, and when, by the server's clock.
pub struct Moment {
    /// None keeps the position already saved.
    pub position_ms: Option<i64>,
    /// None lets the server decide.
    pub finished: Option<bool>,
    pub at: i64,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProgressReport {
    /// Position in the whole recording, across its files.
    position_ms: i64,
    /// Leave out to let the server decide: the last moments of a book count as finished.
    finished: Option<bool>,
    /// How long ago the person was at this position. Reports kept while offline set this,
    /// so that they cannot replace anything newer. An age needs no agreement on the time.
    #[serde(default)]
    #[schema(minimum = 0)]
    age_ms: i64,
    /// The `layout` of the edition the position was measured in, if the player has it. A
    /// position from before the tracks were reordered is then moved with its audio.
    layout: Option<i64>,
}

/// Closing credits rarely get played to the last second.
pub(crate) fn is_end(position: i64, duration: i64) -> bool {
    duration > 0 && position >= duration - (duration / 50).min(30_000)
}

/// Every position the viewer has saved in recordings they may still see, or just one.
pub async fn entries(db: &Db, viewer: &Viewer, edition_id: Option<&str>) -> Result<Vec<Entry>> {
    let mut query = QueryBuilder::new(
        "SELECT p.edition_id, e.duration_ms, p.position_ms, p.finished, p.updated_at, p.started_at,
                p.finished_at
         FROM progress p JOIN editions e ON e.id = p.edition_id JOIN works w ON w.id = e.work_id
         WHERE (p.position_ms > 0 OR p.finished) AND p.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    if let Some(id) = edition_id {
        query.push(" AND p.edition_id = ").push_bind(id.to_owned());
    }
    catalog::push_scope(&mut query, viewer);
    query.push(" ORDER BY p.updated_at DESC");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

async fn load(conn: &mut Conn, viewer: &Viewer, edition_id: &str) -> sqlx::Result<Option<Progress>> {
    db::query_as(
        "SELECT position_ms, finished, updated_at FROM progress WHERE user_id = ? AND edition_id = ?",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .fetch_optional(conn)
    .await
}

pub async fn get(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<Option<Progress>> {
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    Ok(load(&mut *db.read.acquire().await?, viewer, edition_id).await?)
}

/// Stores a report unless something newer is known. Returns what holds afterwards.
pub async fn report(db: &Db, viewer: &Viewer, edition_id: &str, report: ProgressReport) -> Result<Progress> {
    if report.position_ms < 0 || report.age_ms < 0 {
        return Err(AppError::invalid("invalid_progress", "Position and age can't be negative."));
    }
    // Which book it is, and that the viewer may see it, is checked before anything is read.
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    let at = now_ms().saturating_sub(report.age_ms);
    let known = report.layout.map_or(Since::Time(at), Since::Layout);
    let position = moves::current(&db.read, edition_id, known, report.position_ms).await?;
    let moment = Moment { position_ms: Some(position), finished: report.finished, at };
    Ok(record(db, viewer, edition_id, moment).await?.0)
}

/// Stores a moment unless something newer is known. Returns what holds afterwards and
/// whether this moment is it.
pub async fn record(db: &Db, viewer: &Viewer, edition_id: &str, moment: Moment) -> Result<(Progress, bool)> {
    let (kind, duration) = catalog::edition_length(&db.read, viewer, edition_id).await?;
    if kind != EditionKind::Audiobook {
        return Err(AppError::invalid("not_an_audiobook", "Only audiobooks have a listening position."));
    }
    let duration = duration.unwrap_or(0);
    // A clock that runs ahead must not lock out everything reported after it.
    let at = moment.at.min(now_ms());
    let mut tx = db.write.begin().await?;
    let known = load(&mut tx, viewer, edition_id).await?;
    let position = moment.position_ms.or(known.map(|k| k.position_ms)).unwrap_or(0).max(0);
    let position = if duration > 0 { position.min(duration) } else { position };
    let finished = moment.finished.unwrap_or_else(|| is_end(position, duration));
    db::query(
        "INSERT INTO progress (user_id, edition_id, position_ms, finished, updated_at, started_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5, CASE WHEN ?4 THEN ?5 END)
         ON CONFLICT (user_id, edition_id) DO UPDATE SET position_ms = excluded.position_ms,
           finished = excluded.finished, updated_at = excluded.updated_at,
           finished_at = CASE WHEN excluded.finished THEN COALESCE(progress.finished_at, excluded.finished_at) END
         WHERE excluded.updated_at >= progress.updated_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(position)
    .bind(finished)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let current =
        load(&mut tx, viewer, edition_id).await?.ok_or_else(|| AppError::internal("progress vanished"))?;
    tx.commit().await?;
    let applied = current == Progress { position_ms: position, finished, updated_at: at };
    Ok((current, applied))
}

/// A position from another server.
pub struct Past<'a> {
    pub edition_id: &'a str,
    pub position_ms: i64,
    pub finished: bool,
    pub at: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

pub enum Brought {
    Saved,
    /// The same moment is already saved.
    AlreadyHere,
    /// This person was somewhere else in the book more recently.
    NewerHere,
}

/// Stores a position from another server. The newest wins, as for any other, except that a
/// position at the very start gives way: opening a book for a moment saves one.
pub async fn bring(conn: &mut Conn, user_id: &str, past: &Past<'_>) -> Result<Brought> {
    let done = db::query(
        "INSERT INTO progress (user_id, edition_id, position_ms, finished, updated_at, started_at, finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (user_id, edition_id) DO UPDATE SET position_ms = excluded.position_ms,
           finished = excluded.finished, updated_at = excluded.updated_at,
           started_at = MIN(progress.started_at, excluded.started_at), finished_at = excluded.finished_at
         WHERE excluded.updated_at > progress.updated_at
           OR (progress.position_ms = 0 AND NOT progress.finished
               AND (excluded.position_ms > 0 OR excluded.finished))",
    )
    .bind(user_id)
    .bind(past.edition_id)
    .bind(past.position_ms)
    .bind(past.finished)
    .bind(past.at)
    .bind(past.started_at)
    .bind(past.finished_at)
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 1 {
        return Ok(Brought::Saved);
    }
    let here: i64 = db::query_scalar("SELECT updated_at FROM progress WHERE user_id = ? AND edition_id = ?")
        .bind(user_id)
        .bind(past.edition_id)
        .fetch_one(conn)
        .await?;
    Ok(if here == past.at { Brought::AlreadyHere } else { Brought::NewerHere })
}

pub async fn forget(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<()> {
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    db::query("DELETE FROM progress WHERE user_id = ? AND edition_id = ?")
        .bind(&viewer.user_id)
        .bind(edition_id)
        .execute(&db.write)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_end;

    #[test]
    fn the_last_moments_count_as_the_end() {
        let hour = 3_600_000;
        assert!(is_end(10 * hour - 30_000, 10 * hour));
        assert!(!is_end(10 * hour - 31_000, 10 * hour));
        assert!(!is_end(50_000, 60_000), "a short recording has a shorter ending");
        assert!(!is_end(5, 0), "an unknown length has no end");
    }
}
