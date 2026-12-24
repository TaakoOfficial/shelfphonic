//! Where each person is in each ebook or comic. The same rule as for listening decides
//! between devices: the newest action wins. See docs/decisions/0006-progress.md and
//! docs/decisions/0010-reading.md.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, QueryBuilder, SqliteConnection};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};

const MAX_LOCATION: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, FromRow, ToSchema)]
pub struct ReadingProgress {
    /// PDF and comic pages start at 1. EPUB uses `chapter:character`, both from 0.
    /// EPUB positions from KOReader or a compatible app are estimates, written as
    /// `chapter:~fraction` or `~fraction`. The fraction covers the whole book.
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
    let at = now_ms().saturating_sub(report.age_ms);
    let finished = report.finished.unwrap_or(report.fraction >= 1.0);
    let place = Update {
        location: report.location,
        fraction: report.fraction,
        finished: Some(finished),
        updated_at: at,
    };
    Ok(store(db, viewer, edition_id, place, None, true).await?.0)
}

/// Stores a place reached at `at`, unless something newer is known. For places that arrive
/// by another protocol; reaching the end finishes the book.
pub async fn record(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    location: &str,
    fraction: f64,
    at: i64,
) -> Result<ReadingProgress> {
    let place =
        Update { location: location.to_owned(), fraction, finished: Some(fraction >= 1.0), updated_at: at };
    Ok(store(db, viewer, edition_id, place, None, true).await?.0)
}

pub(crate) struct Update {
    pub location: String,
    pub fraction: f64,
    /// Apps may change only the place, leaving completion as it was.
    pub finished: Option<bool>,
    pub updated_at: i64,
}

/// Return the place that holds afterwards and whether this report won.
pub(crate) async fn store(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    place: Update,
    app_location: Option<&str>,
    accept_tie: bool,
) -> Result<(ReadingProgress, bool)> {
    check(db, viewer, edition_id).await?;
    let mut tx = db.write.begin().await?;
    let result = sqlx::query(
        "INSERT INTO reading (user_id, edition_id, location, fraction, finished, updated_at, started_at,
                              finished_at, app_location)
         VALUES (?1, ?2, ?3, ?4, COALESCE(?5, 0), ?6, ?6, CASE WHEN ?5 THEN ?6 END, ?7)
         ON CONFLICT (user_id, edition_id) DO UPDATE SET location = excluded.location,
           app_location = excluded.app_location,
           fraction = excluded.fraction, finished = COALESCE(?5, reading.finished), updated_at = excluded.updated_at,
           finished_at = CASE WHEN ?5 IS NULL THEN reading.finished_at
                              WHEN ?5 THEN COALESCE(reading.finished_at, excluded.finished_at) END
         WHERE excluded.updated_at > reading.updated_at
            OR (excluded.updated_at = reading.updated_at AND ?8)",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(place.location)
    .bind(place.fraction)
    .bind(place.finished)
    .bind(place.updated_at)
    .bind(app_location)
    .bind(accept_tie)
    .execute(&mut *tx)
    .await?;
    let current =
        load(&mut tx, viewer, edition_id).await?.ok_or_else(|| AppError::internal("progress vanished"))?;
    tx.commit().await?;
    Ok((current, result.rows_affected() > 0))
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

/// A place as apps know it: by the book, not the ebook file. A book with audio is its
/// audiobook editions, each carrying the first ebook; one without is its oldest ebook.
#[derive(Debug, Clone, FromRow)]
pub struct Place {
    pub item_id: String,
    pub location: String,
    pub app_location: Option<String>,
    /// The ebook's format, which says what `location` means.
    pub format: String,
    pub fraction: f64,
    pub finished: bool,
    pub updated_at: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// The viewer's places in books they may still see, or in just one.
pub async fn places(db: &Db, viewer: &Viewer, item_id: Option<&str>) -> Result<Vec<Place>> {
    let mut query = QueryBuilder::new(
        "SELECT i.id AS item_id, r.location, r.app_location, f.format, r.fraction, r.finished, r.updated_at, r.started_at,
                r.finished_at
         FROM reading r
         JOIN editions b ON b.id = r.edition_id
         JOIN media_files f ON f.id = (SELECT x.id FROM media_files x JOIN editions y ON y.id = x.edition_id
             WHERE y.work_id = b.work_id AND y.kind = 'ebook' AND y.status = 'present'
             ORDER BY y.id, x.position LIMIT 1) AND f.edition_id = b.id
         JOIN works w ON w.id = b.work_id
         JOIN editions i ON i.work_id = w.id AND (i.kind = 'audiobook' OR NOT EXISTS (SELECT 1 FROM editions z
             WHERE z.work_id = w.id AND (z.kind = 'audiobook' OR z.id < i.id)))
         WHERE (r.fraction > 0 OR r.finished OR r.app_location IS NOT NULL) AND r.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    if let Some(id) = item_id {
        query.push(" AND i.id = ").push_bind(id.to_owned());
    }
    catalog::push_scope(&mut query, viewer, "w.library_id");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

/// The books, as apps know them, that show the place in this ebook.
pub async fn items_of(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<Vec<String>> {
    let mut query = QueryBuilder::new(
        "SELECT i.id FROM editions b JOIN works w ON w.id = b.work_id JOIN editions i ON i.work_id = w.id
         WHERE (i.kind = 'audiobook' OR i.id = b.id) AND b.id = ",
    );
    query.push_bind(edition_id.to_owned());
    catalog::push_scope(&mut query, viewer, "w.library_id");
    Ok(query.build_query_scalar().fetch_all(&db.read).await?)
}
