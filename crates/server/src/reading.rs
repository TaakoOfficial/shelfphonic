//! Where each person is in each ebook or comic. The same rule as for listening decides
//! between devices: the newest action wins. See docs/decisions/0006-progress.md and
//! docs/decisions/0010-reading.md.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};

const MAX_LOCATION: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, FromRow, ToSchema)]
pub struct ReadingProgress {
    /// Where the reader was, in its own terms. EPUB: `chapter:character`, both from 0.
    /// PDF and comics: the page, from 1.
    pub location: String,
    /// How much of the book, from 0 to 1.
    pub fraction: f64,
    pub finished: bool,
    /// When the person was at this place.
    pub updated_at: i64,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadingReport {
    #[schema(max_length = 200)]
    location: String,
    #[schema(minimum = 0, maximum = 1)]
    fraction: f64,
    /// Leave out to let the server decide: reaching the end finishes the book.
    finished: Option<bool>,
    /// How long ago the person was at this place. Reports kept while offline set this, so
    /// that they cannot replace anything newer.
    #[serde(default)]
    #[schema(minimum = 0)]
    age_ms: i64,
}

async fn check(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<()> {
    if catalog::edition_length(&db.read, viewer, edition_id).await?.0 != EditionKind::Ebook {
        return Err(AppError::invalid("not_an_ebook", "Only ebooks and comics have a reading position."));
    }
    Ok(())
}

async fn load(
    conn: &mut SqliteConnection,
    viewer: &Viewer,
    edition_id: &str,
) -> sqlx::Result<Option<ReadingProgress>> {
    sqlx::query_as(
        "SELECT location, fraction, finished, updated_at FROM reading WHERE user_id = ? AND edition_id = ?",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .fetch_optional(conn)
    .await
}

pub async fn get(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<Option<ReadingProgress>> {
    check(db, viewer, edition_id).await?;
    Ok(load(&mut *db.read.acquire().await?, viewer, edition_id).await?)
}

/// Stores a report unless something newer is known. Returns what holds afterwards.
pub async fn report(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    report: ReadingReport,
) -> Result<ReadingProgress> {
    if report.location.len() > MAX_LOCATION || !(0.0..=1.0).contains(&report.fraction) || report.age_ms < 0 {
        return Err(AppError::invalid("invalid_progress", "That is not a place in a book."));
    }
    check(db, viewer, edition_id).await?;
    let at = now_ms().saturating_sub(report.age_ms);
    let finished = report.finished.unwrap_or(report.fraction >= 1.0);
    let mut tx = db.write.begin().await?;
    sqlx::query(
        "INSERT INTO reading (user_id, edition_id, location, fraction, finished, updated_at, started_at,
                              finished_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, CASE WHEN ?5 THEN ?6 END)
         ON CONFLICT (user_id, edition_id) DO UPDATE SET location = excluded.location,
           fraction = excluded.fraction, finished = excluded.finished, updated_at = excluded.updated_at,
           finished_at = CASE WHEN excluded.finished THEN COALESCE(reading.finished_at, excluded.finished_at) END
         WHERE excluded.updated_at >= reading.updated_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(&report.location)
    .bind(report.fraction)
    .bind(finished)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let current =
        load(&mut tx, viewer, edition_id).await?.ok_or_else(|| AppError::internal("progress vanished"))?;
    tx.commit().await?;
    Ok(current)
}

pub async fn forget(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<()> {
    check(db, viewer, edition_id).await?;
    sqlx::query("DELETE FROM reading WHERE user_id = ? AND edition_id = ?")
        .bind(&viewer.user_id)
        .bind(edition_id)
        .execute(&db.write)
        .await?;
    Ok(())
}
