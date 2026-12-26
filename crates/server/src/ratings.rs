//! Age ratings that online sources suggest. A suggestion limits nothing: an administrator
//! accepts or dismisses it. See docs/decisions/0049-lookup-sources.md.

use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::edit;
use crate::db::{self, Db, now_ms};
use crate::error::{AppError, Result};
use crate::matching::{Known, suggested_age};
use crate::metadata::{Match, Source};

const PAGE: i64 = 20;

/// Keeps what `source` says about the age of a book, if any result that is this book says it.
/// A dismissed suggestion stays dismissed until the source says another age.
pub async fn suggest(
    db: &Db,
    work_id: &str,
    source: Source,
    known: &Known<'_>,
    found: &[Match],
) -> Result<()> {
    let Some((age, statement)) = suggested_age(known, found) else { return Ok(()) };
    db::query(
        "INSERT INTO rating_suggestions (work_id, source, age, statement, found_at)
         SELECT id, ?, ?, ?, ? FROM works WHERE id = ?
         ON CONFLICT (work_id, source) DO UPDATE SET
           dismissed = CASE WHEN rating_suggestions.age = excluded.age
                            THEN rating_suggestions.dismissed ELSE excluded.dismissed END,
           age = excluded.age, statement = excluded.statement, found_at = excluded.found_at",
    )
    .bind(source.id())
    .bind(age)
    .bind(statement)
    .bind(now_ms())
    .bind(work_id)
    .execute(&db.write)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RatingSuggestion {
    pub work_id: String,
    pub title: String,
    pub source: Source,
    pub source_name: String,
    pub age: i64,
    /// The words of the source that the age was read from.
    pub statement: String,
    /// The age the book has now; absent when it is unrated.
    pub current: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RatingSuggestionPage {
    pub items: Vec<RatingSuggestion>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(FromRow)]
struct Row {
    work_id: String,
    title: String,
    source: String,
    age: i64,
    statement: String,
    current: Option<i64>,
}

/// Suggestions that would change something, of one book or of all.
pub async fn list(db: &Db, work_id: Option<&str>, page: i64) -> Result<RatingSuggestionPage> {
    const FROM: &str = "FROM rating_suggestions s JOIN works w ON w.id = s.work_id
         WHERE NOT s.dismissed AND (w.age_rating IS NULL OR w.age_rating <> s.age)
           AND (CAST(? AS TEXT) IS NULL OR w.id = ?)";
    let page = page.clamp(1, 10_000);
    let total: i64 = db::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) {FROM}")))
        .bind(work_id)
        .bind(work_id)
        .fetch_one(&db.read)
        .await?;
    let rows: Vec<Row> = db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT s.work_id, w.title, s.source, s.age, s.statement, w.age_rating AS current
         {FROM} ORDER BY w.sort_title, w.id, s.source LIMIT ? OFFSET ?"
    )))
    .bind(work_id)
    .bind(work_id)
    .bind(PAGE)
    .bind((page - 1) * PAGE)
    .fetch_all(&db.read)
    .await?;
    let items = rows
        .into_iter()
        .filter_map(|row| {
            let source = Source::from_id(&row.source)?;
            Some(RatingSuggestion {
                work_id: row.work_id,
                title: row.title,
                source,
                source_name: source.name().to_owned(),
                age: row.age,
                statement: row.statement,
                current: row.current,
            })
        })
        .collect();
    Ok(RatingSuggestionPage { items, total, page, page_size: PAGE })
}

fn gone() -> AppError {
    AppError::not_found("suggestion_not_found", "That suggestion is no longer there.")
}

/// Gives the book the suggested age. `expected` is the age the person saw, so that one which
/// changed meanwhile isn't applied unread.
pub async fn accept(
    db: &Db,
    viewer: &Viewer,
    work_id: &str,
    source: Source,
    expected: i64,
    allow_lower: bool,
) -> Result<()> {
    let age: i64 = db::query_scalar(
        "SELECT age FROM rating_suggestions WHERE work_id = ? AND source = ? AND NOT dismissed",
    )
    .bind(work_id)
    .bind(source.id())
    .fetch_optional(&db.write)
    .await?
    .filter(|age| *age == expected)
    .ok_or_else(gone)?;
    edit::rate_work(db, viewer, work_id, age, allow_lower).await
}

pub async fn dismiss(db: &Db, work_id: &str, source: Source) -> Result<()> {
    let done = db::query("UPDATE rating_suggestions SET dismissed = ? WHERE work_id = ? AND source = ?")
        .bind(true)
        .bind(work_id)
        .bind(source.id())
        .execute(&db.write)
        .await?;
    if done.rows_affected() == 0 {
        return Err(gone());
    }
    Ok(())
}
