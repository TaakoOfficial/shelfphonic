//! Time spent reading in the web reader. The browser counts only time in which the person was
//! doing something, and sends each stretch's total so far; see web/src/lib/reader/reading-time.ts
//! and docs/decisions/0036-reading-comfort-and-goals.md. The server holds it to what can be true.

use serde::Deserialize;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind};
use crate::db::{self, Db, now_ms};
use crate::error::{AppError, Result};
use crate::listening::{DAY_MS, day_number, utc_day};

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadingTime {
    edition_id: String,
    /// The reader's calendar day, `YYYY-MM-DD`.
    day: String,
    /// Time spent reading in the whole stretch so far.
    #[schema(minimum = 0)]
    read_ms: i64,
    /// How long ago the stretch began. It can't hold more reading than that.
    #[schema(minimum = 0)]
    began_age_ms: i64,
}

/// Keeps a stretch. Sending it again with more replaces it; with less changes nothing.
pub async fn report(db: &Db, viewer: &Viewer, id: &str, report: ReadingTime) -> Result<()> {
    let invalid = || AppError::invalid("invalid_reading_time", "That is not a stretch of reading.");
    if uuid::Uuid::try_parse(id).is_err() || report.read_ms < 0 || report.began_age_ms < 0 {
        return Err(invalid());
    }
    let now = now_ms();
    // A calendar day is never more than a day from the day it is in UTC.
    let began = day_number(&utc_day(now.saturating_sub(report.began_age_ms).max(0))).unwrap_or_default();
    let today = day_number(&utc_day(now)).unwrap_or_default();
    match day_number(&report.day) {
        Some(day) if (began - 1..=today + 1).contains(&day) => {}
        _ => return Err(invalid()),
    }
    if catalog::edition_length(&db.read, viewer, &report.edition_id).await?.0 != EditionKind::Ebook {
        return Err(AppError::invalid("not_an_ebook", "Only ebooks and comics are read."));
    }
    db::query(
        "INSERT INTO reading_time (id, user_id, edition_id, day, read_ms, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (id) DO UPDATE SET read_ms = MAX(reading_time.read_ms, excluded.read_ms),
            updated_at = excluded.updated_at
         WHERE reading_time.user_id = excluded.user_id AND reading_time.edition_id = excluded.edition_id
           AND reading_time.day = excluded.day",
    )
    .bind(id)
    .bind(&viewer.user_id)
    .bind(&report.edition_id)
    .bind(&report.day)
    .bind(report.read_ms.min(report.began_age_ms).min(DAY_MS))
    .bind(now)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// Every day with reading, oldest first. Never more than a whole day in one.
pub async fn days(db: &Db, viewer: &Viewer) -> Result<Vec<(String, i64)>> {
    let days: Vec<(String, i64)> = db::query_as(
        "SELECT day, CAST(SUM(read_ms) AS BIGINT) FROM reading_time
         WHERE user_id = ? AND read_ms > 0 GROUP BY day ORDER BY day",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?;
    Ok(days.into_iter().map(|(day, read_ms)| (day, read_ms.min(DAY_MS))).collect())
}
