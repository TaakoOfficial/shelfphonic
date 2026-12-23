//! Where each person is in each audiobook. See docs/decisions/0006-progress.md.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};

#[derive(Debug, Clone, PartialEq, Serialize, FromRow, ToSchema)]
pub struct Progress {
    pub position_ms: i64,
    pub finished: bool,
    /// When the person was at this position.
    pub updated_at: i64,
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
}

/// Closing credits rarely get played to the last second.
fn is_end(position: i64, duration: i64) -> bool {
    duration > 0 && position >= duration - (duration / 50).min(30_000)
}

async fn load(
    conn: &mut SqliteConnection,
    viewer: &Viewer,
    edition_id: &str,
) -> sqlx::Result<Option<Progress>> {
    sqlx::query_as(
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
    let (kind, duration) = catalog::edition_length(&db.read, viewer, edition_id).await?;
    if kind != EditionKind::Audiobook {
        return Err(AppError::invalid("not_an_audiobook", "Only audiobooks have a listening position."));
    }
    let duration = duration.unwrap_or(0);
    let position = if duration > 0 { report.position_ms.min(duration) } else { report.position_ms };
    let finished = report.finished.unwrap_or_else(|| is_end(position, duration));
    let mut tx = db.write.begin().await?;
    sqlx::query(
        "INSERT INTO progress (user_id, edition_id, position_ms, finished, updated_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (user_id, edition_id) DO UPDATE SET position_ms = excluded.position_ms,
           finished = excluded.finished, updated_at = excluded.updated_at
         WHERE excluded.updated_at >= progress.updated_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(position)
    .bind(finished)
    .bind(now_ms().saturating_sub(report.age_ms))
    .execute(&mut *tx)
    .await?;
    let current = load(&mut tx, viewer, edition_id).await?;
    tx.commit().await?;
    current.ok_or_else(|| AppError::internal("progress vanished"))
}

pub async fn forget(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<()> {
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    sqlx::query("DELETE FROM progress WHERE user_id = ? AND edition_id = ?")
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
