//! Corrections made by people. Every edited field is locked against later scans.

use crate::db;
use crate::db::{Conn, QueryBuilder};
use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer, Serialize};
use shelfphonic_media::cover::StoredCover;
use shelfphonic_media::text;
use utoipa::ToSchema;

use super::{parse_locks, push_scope, work_not_found, write};
use crate::auth::Viewer;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

/// Tells an absent field (leave it) from an explicit null (clear it).
fn present<'de, D, T>(deserializer: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SeriesInput {
    pub name: String,
    pub sequence: Option<String>,
}

/// Fields left out stay as they are; null clears.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct WorkPatch {
    pub title: Option<String>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub subtitle: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub description: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub published_year: Option<Option<i64>>,
    pub authors: Option<Vec<String>>,
    pub series: Option<Vec<SeriesInput>>,
    pub genres: Option<Vec<String>>,
    /// The youngest age the book suits, from 0 to 18; null is unrated. Not for accounts
    /// that have a rating limit of their own.
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub age_rating: Option<Option<i64>>,
    /// Fields that scans may overwrite again.
    pub unlock: Vec<String>,
}

/// Fields left out stay as they are; null clears.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct EditionPatch {
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub publisher: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    pub published_year: Option<Option<i64>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub language: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub isbn: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    #[schema(value_type = Option<String>)]
    pub asin: Option<Option<String>>,
    pub narrators: Option<Vec<String>>,
    /// Fields that scans may overwrite again.
    pub unlock: Vec<String>,
}

fn short(value: Option<String>) -> Result<Option<String>> {
    let value = value.as_deref().and_then(text::clean);
    if value.as_ref().is_some_and(|v| v.len() > 1000) {
        return Err(AppError::invalid("too_long", "That text is too long."));
    }
    Ok(value)
}

fn names(values: Vec<String>) -> Result<Vec<String>> {
    if values.len() > 100 {
        return Err(AppError::invalid("too_many", "Use at most 100 names."));
    }
    values.into_iter().map(|v| short(Some(v))).filter_map(Result::transpose).collect()
}

fn year(value: Option<i64>) -> Result<Option<i64>> {
    match value {
        Some(y) if !(-4000..=2200).contains(&y) => {
            Err(AppError::invalid("invalid_year", "That year doesn't look right."))
        }
        y => Ok(y),
    }
}

/// Finds a work's library, refusing works the viewer cannot see.
async fn library_of(conn: &mut Conn, viewer: &Viewer, work_id: &str) -> Result<String> {
    let mut query = QueryBuilder::new("SELECT w.library_id FROM works w WHERE w.id = ");
    query.push_bind(work_id.to_owned());
    push_scope(&mut query, viewer);
    query.build_query_scalar().fetch_optional(conn).await?.ok_or_else(work_not_found)
}

fn update_locks(current: &str, edited: &[&str], unlock: &[String]) -> String {
    let mut locks: BTreeSet<String> = parse_locks(current).into_iter().collect();
    locks.retain(|field| !unlock.contains(field));
    locks.extend(edited.iter().map(|f| (*f).to_owned()));
    serde_json::to_string(&locks).unwrap_or_else(|_| "[]".to_owned())
}

pub async fn edit_work(db: &Db, viewer: &Viewer, id: &str, patch: WorkPatch) -> Result<()> {
    // Whoever is held to a rating must not be the one who decides what a book's rating is.
    let rates = patch.age_rating.is_some() || patch.unlock.iter().any(|f| f == "age_rating");
    if rates && viewer.rating_limit().is_some() {
        return Err(AppError::forbidden());
    }
    let mut tx = db.write.begin().await?;
    let library_id = library_of(&mut tx, viewer, id).await?;
    write_work(&mut tx, &library_id, id, patch).await?;
    tx.commit().await?;
    Ok(())
}

/// Gives a book the age a source suggested. Lowering the age a book has would show it to
/// accounts that can't see it now, so that takes `allow_lower`, decided in the same
/// transaction that writes.
pub async fn rate_work(db: &Db, viewer: &Viewer, id: &str, age: i64, allow_lower: bool) -> Result<()> {
    if viewer.rating_limit().is_some() {
        return Err(AppError::forbidden());
    }
    let mut tx = db.write.begin().await?;
    let library_id = library_of(&mut tx, viewer, id).await?;
    let current: Option<i64> =
        db::query_scalar("SELECT age_rating FROM works WHERE id = ?").bind(id).fetch_one(&mut *tx).await?;
    if !allow_lower && current.is_some_and(|current| age < current) {
        return Err(AppError::conflict(
            "rating_would_loosen",
            "That is lower than the book's age rating, so more accounts would see it. Confirm to lower it.",
        ));
    }
    let patch = WorkPatch { age_rating: Some(Some(age)), ..WorkPatch::default() };
    write_work(&mut tx, &library_id, id, patch).await?;
    tx.commit().await?;
    Ok(())
}

/// Copies what a lookup found into a book, deciding in the same transaction that writes.
/// Fields edited by hand are never written; with `only_gaps`, nor are fields that already
/// say something. What is written is locked like any edit.
pub async fn fill_work(
    db: &Db,
    viewer: &Viewer,
    id: &str,
    mut patch: WorkPatch,
    only_gaps: bool,
) -> Result<()> {
    let mut tx = db.write.begin().await?;
    let library_id = library_of(&mut tx, viewer, id).await?;
    let (subtitle, description, year, locks, authors, genres): (bool, bool, bool, String, bool, bool) =
        db::query_as(
            "SELECT subtitle IS NOT NULL, description IS NOT NULL, published_year IS NOT NULL, locked_fields,
                    EXISTS (SELECT 1 FROM work_authors WHERE work_id = works.id),
                    EXISTS (SELECT 1 FROM work_genres WHERE work_id = works.id)
             FROM works WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let locks = parse_locks(&locks);
    let kept = |field: &str, filled: bool| locks.iter().any(|l| l == field) || (only_gaps && filled);
    // A book always has a title.
    patch.title = patch.title.filter(|_| !kept("title", true));
    patch.subtitle = patch.subtitle.filter(|_| !kept("subtitle", subtitle));
    patch.description = patch.description.filter(|_| !kept("description", description));
    patch.published_year = patch.published_year.filter(|_| !kept("published_year", year));
    patch.authors = patch.authors.filter(|_| !kept("authors", authors));
    patch.genres = patch.genres.filter(|_| !kept("genres", genres));
    patch.series = None;
    patch.age_rating = None;
    patch.unlock.clear();
    write_work(&mut tx, &library_id, id, patch).await?;
    tx.commit().await?;
    Ok(())
}

async fn write_work(tx: &mut Conn, library_id: &str, id: &str, patch: WorkPatch) -> Result<()> {
    let mut edited = Vec::new();

    if let Some(title) = patch.title {
        let title = short(Some(title))?
            .ok_or_else(|| AppError::invalid("title_required", "A book needs a title."))?;
        db::query("UPDATE works SET title = ?, sort_title = ? WHERE id = ?")
            .bind(&title)
            .bind(text::sort_title(&title))
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("title");
    }
    if let Some(subtitle) = patch.subtitle {
        db::query("UPDATE works SET subtitle = ? WHERE id = ?")
            .bind(short(subtitle)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("subtitle");
    }
    if let Some(description) = patch.description {
        let description = description.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty());
        if description.as_ref().is_some_and(|d| d.len() > 50_000) {
            return Err(AppError::invalid("too_long", "That description is too long."));
        }
        db::query("UPDATE works SET description = ? WHERE id = ?")
            .bind(description)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("description");
    }
    if let Some(value) = patch.published_year {
        db::query("UPDATE works SET published_year = ? WHERE id = ?")
            .bind(year(value)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("published_year");
    }
    if let Some(authors) = patch.authors {
        write::set_authors(tx, id, &names(authors)?).await?;
        edited.push("authors");
    }
    if let Some(series) = patch.series {
        let mut clean = Vec::new();
        for entry in series.into_iter().take(20) {
            if let Some(name) = short(Some(entry.name))? {
                clean.push((name, short(entry.sequence)?));
            }
        }
        write::set_series(tx, library_id, id, &clean).await?;
        edited.push("series");
    }
    if let Some(genres) = patch.genres {
        write::set_genres(tx, id, &names(genres)?).await?;
        edited.push("genres");
    }
    if let Some(rating) = patch.age_rating {
        if rating.is_some_and(|age| !(0..=18).contains(&age)) {
            return Err(AppError::invalid("invalid_age_rating", "An age rating is from 0 to 18."));
        }
        db::query("UPDATE works SET age_rating = ? WHERE id = ?")
            .bind(rating)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("age_rating");
    }

    let locks: String =
        db::query_scalar("SELECT locked_fields FROM works WHERE id = ?").bind(id).fetch_one(&mut *tx).await?;
    db::query("UPDATE works SET locked_fields = ?, updated_at = ? WHERE id = ?")
        .bind(update_locks(&locks, &edited, &patch.unlock))
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    write::reindex(tx, id).await?;
    write::delete_orphans(tx).await?;
    Ok(())
}

async fn work_of_edition(conn: &mut Conn, viewer: &Viewer, edition_id: &str) -> Result<String> {
    let missing = || AppError::not_found("edition_not_found", "That edition does not exist.");
    let work_id: String = db::query_scalar("SELECT work_id FROM editions WHERE id = ?")
        .bind(edition_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(missing)?;
    library_of(conn, viewer, &work_id).await.map_err(|_| missing())?;
    Ok(work_id)
}

/// Returns the id of the work the edition belongs to.
pub async fn edit_edition(db: &Db, viewer: &Viewer, id: &str, patch: EditionPatch) -> Result<String> {
    let mut tx = db.write.begin().await?;
    let work_id = work_of_edition(&mut tx, viewer, id).await?;
    let mut edited = Vec::new();

    let isbn = match patch.isbn {
        Some(Some(raw)) if !raw.trim().is_empty() => Some(Some(text::isbn(&raw).ok_or_else(|| {
            AppError::invalid("invalid_isbn", "That ISBN isn't valid. Check it for a typing mistake.")
        })?)),
        Some(_) => Some(None),
        None => None,
    };
    let asin = match patch.asin {
        Some(Some(raw)) if !raw.trim().is_empty() => Some(Some(
            text::asin(&raw)
                .ok_or_else(|| AppError::invalid("invalid_asin", "An ASIN is 10 letters and digits."))?,
        )),
        Some(_) => Some(None),
        None => None,
    };
    for (field, value, statement) in [
        (
            "publisher",
            patch.publisher.map(short).transpose()?,
            "UPDATE editions SET publisher = ? WHERE id = ?",
        ),
        ("language", patch.language.map(short).transpose()?, "UPDATE editions SET language = ? WHERE id = ?"),
        ("isbn", isbn, "UPDATE editions SET isbn = ? WHERE id = ?"),
        ("asin", asin, "UPDATE editions SET asin = ? WHERE id = ?"),
    ] {
        if let Some(value) = value {
            db::query(statement).bind(value).bind(id).execute(&mut *tx).await?;
            edited.push(field);
        }
    }
    if let Some(value) = patch.published_year {
        db::query("UPDATE editions SET published_year = ? WHERE id = ?")
            .bind(year(value)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        edited.push("published_year");
    }
    if let Some(narrators) = patch.narrators {
        write::set_narrators(&mut tx, id, &names(narrators)?).await?;
        edited.push("narrators");
    }
    let locks: String = db::query_scalar("SELECT locked_fields FROM editions WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    db::query("UPDATE editions SET locked_fields = ?, updated_at = ? WHERE id = ?")
        .bind(update_locks(&locks, &edited, &patch.unlock))
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    write::reindex(&mut tx, &work_id).await?;
    write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    Ok(work_id)
}

/// Gives a work a cover that a person chose, which scans then leave alone.
pub async fn set_cover(db: &Db, viewer: &Viewer, id: &str, cover: &StoredCover) -> Result<()> {
    let mut tx = db.write.begin().await?;
    library_of(&mut tx, viewer, id).await?;
    write_cover(&mut tx, id, cover).await?;
    tx.commit().await?;
    Ok(())
}

/// Gives a work a cover that a lookup found, unless a person chose its cover, or it has one
/// and only gaps are being filled.
pub async fn fill_cover(
    db: &Db,
    viewer: &Viewer,
    id: &str,
    cover: &StoredCover,
    only_gaps: bool,
) -> Result<()> {
    let mut tx = db.write.begin().await?;
    library_of(&mut tx, viewer, id).await?;
    let (locks, has_cover): (String, bool) =
        db::query_as("SELECT locked_fields, cover_hash IS NOT NULL FROM works WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if parse_locks(&locks).iter().any(|l| l == "cover") || (only_gaps && has_cover) {
        return Ok(());
    }
    write_cover(&mut tx, id, cover).await?;
    tx.commit().await?;
    Ok(())
}

async fn write_cover(tx: &mut Conn, id: &str, cover: &StoredCover) -> Result<()> {
    let locks: String =
        db::query_scalar("SELECT locked_fields FROM works WHERE id = ?").bind(id).fetch_one(&mut *tx).await?;
    db::query(
        "UPDATE works SET cover_hash = ?, cover_width = ?, cover_height = ?, locked_fields = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&cover.hash)
    .bind(i64::from(cover.width))
    .bind(i64::from(cover.height))
    .bind(update_locks(&locks, &["cover"], &[]))
    .bind(now_ms())
    .bind(id)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Moves every edition of `sources` into `target`. The target's own details win.
pub async fn merge(db: &Db, viewer: &Viewer, target: &str, sources: &[String]) -> Result<()> {
    if sources.is_empty() || sources.len() > 50 || sources.iter().any(|s| s == target) {
        return Err(AppError::invalid("invalid_merge", "Choose 1 to 50 other books to merge."));
    }
    let mut tx = db.write.begin().await?;
    let library_id = library_of(&mut tx, viewer, target).await?;
    for source in sources {
        if library_of(&mut tx, viewer, source).await? != library_id {
            return Err(AppError::invalid(
                "different_libraries",
                "Books in different libraries can't be merged.",
            ));
        }
        db::query("UPDATE editions SET work_id = ?, work_pinned = TRUE WHERE work_id = ?")
            .bind(target)
            .bind(source)
            .execute(&mut *tx)
            .await?;
        db::query(
            "UPDATE works SET (cover_hash, cover_width, cover_height) =
               (SELECT cover_hash, cover_width, cover_height FROM works WHERE id = ?2),
               description = COALESCE(description, (SELECT description FROM works WHERE id = ?2))
             WHERE id = ?1 AND cover_hash IS NULL",
        )
        .bind(target)
        .bind(source)
        .execute(&mut *tx)
        .await?;
        // The joined book takes the higher of the two ratings, so that merging never lets
        // more people see either. A rating set by hand stays locked.
        db::query(db::either(
            "UPDATE works SET
               age_rating = (SELECT MAX(age_rating) FROM works WHERE id IN (?1, ?2)),
               locked_fields = CASE
                 WHEN instr(locked_fields, '\"age_rating\"') = 0
                      AND EXISTS (SELECT 1 FROM works WHERE id = ?2 AND instr(locked_fields, '\"age_rating\"') > 0)
                 THEN json_insert(locked_fields, '$[#]', 'age_rating') ELSE locked_fields END
             WHERE id = ?1",
            "UPDATE works SET
               age_rating = (SELECT MAX(age_rating) FROM works WHERE id IN (?1, ?2)),
               locked_fields = CASE
                 WHEN instr(locked_fields, '\"age_rating\"') = 0
                      AND EXISTS (SELECT 1 FROM works WHERE id = ?2 AND instr(locked_fields, '\"age_rating\"') > 0)
                 THEN CAST(CAST(locked_fields AS jsonb) || CAST('[\"age_rating\"]' AS jsonb) AS text)
                 ELSE locked_fields END
             WHERE id = ?1",
        ))
        .bind(target)
        .bind(source)
        .execute(&mut *tx)
        .await?;
        // Ages that sources gave for either book stay up for an administrator to decide.
        db::query(
            "INSERT INTO rating_suggestions (work_id, source, age, statement, dismissed, found_at)
             SELECT ?1, source, age, statement, dismissed, found_at FROM rating_suggestions WHERE work_id = ?2
             ON CONFLICT (work_id, source) DO NOTHING",
        )
        .bind(target)
        .bind(source)
        .execute(&mut *tx)
        .await?;
        // A request answered by this book now points at the one it became.
        db::query("UPDATE book_requests SET work_id = ? WHERE work_id = ?")
            .bind(target)
            .bind(source)
            .execute(&mut *tx)
            .await?;
        // Who did not want the joined book suggested does not want this one either.
        db::query(
            "INSERT INTO dismissed_recommendations (user_id, work_id, dismissed_at)
             SELECT user_id, ?1, dismissed_at FROM dismissed_recommendations WHERE work_id = ?2
             ON CONFLICT (user_id, work_id) DO NOTHING",
        )
        .bind(target)
        .bind(source)
        .execute(&mut *tx)
        .await?;
        write::delete_if_empty(&mut tx, source).await?;
    }
    db::query("UPDATE editions SET work_pinned = TRUE WHERE work_id = ?")
        .bind(target)
        .execute(&mut *tx)
        .await?;
    db::query("UPDATE works SET updated_at = ? WHERE id = ?")
        .bind(now_ms())
        .bind(target)
        .execute(&mut *tx)
        .await?;
    write::reindex(&mut tx, target).await?;
    write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Moves one edition into a new work that starts as a copy of the old one. Returns the
/// new work's id.
pub async fn split(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<String> {
    let mut tx = db.write.begin().await?;
    let old = work_of_edition(&mut tx, viewer, edition_id).await?;
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM editions WHERE work_id = ?")
        .bind(&old)
        .fetch_one(&mut *tx)
        .await?;
    if count < 2 {
        return Err(AppError::invalid("only_edition", "This is the book's only edition."));
    }
    let new = new_id();
    db::query(
        "INSERT INTO works (id, library_id, title, sort_title, subtitle, description, published_year,
                            cover_hash, cover_width, cover_height, age_rating, locked_fields,
                            created_at, updated_at)
         SELECT ?1, library_id, title, sort_title, subtitle, description, published_year,
                cover_hash, cover_width, cover_height, age_rating,
                CASE WHEN instr(locked_fields, '\"age_rating\"') > 0 THEN '[\"age_rating\"]' ELSE '[]' END,
                ?2, ?2 FROM works WHERE id = ?3",
    )
    .bind(&new)
    .bind(now_ms())
    .bind(&old)
    .execute(&mut *tx)
    .await?;
    for statement in [
        "INSERT INTO work_authors SELECT ?1, person_id, position FROM work_authors WHERE work_id = ?2",
        "INSERT INTO work_series SELECT ?1, series_id, sequence, sequence_sort FROM work_series WHERE work_id = ?2",
        "INSERT INTO work_genres SELECT ?1, genre_id FROM work_genres WHERE work_id = ?2",
    ] {
        db::query(statement).bind(&new).bind(&old).execute(&mut *tx).await?;
    }
    db::query("UPDATE editions SET work_id = ?, work_pinned = TRUE WHERE id = ?")
        .bind(&new)
        .bind(edition_id)
        .execute(&mut *tx)
        .await?;
    write::reindex(&mut tx, &old).await?;
    write::reindex(&mut tx, &new).await?;
    tx.commit().await?;
    Ok(new)
}

/// Forgets editions whose files are gone. Returns how many were removed.
pub async fn purge_missing(db: &Db, library_id: &str) -> Result<u64> {
    let mut tx = db.write.begin().await?;
    let works: Vec<String> = db::query_scalar(
        "SELECT DISTINCT e.work_id FROM editions e JOIN works w ON w.id = e.work_id
         WHERE w.library_id = ? AND e.status = 'missing'",
    )
    .bind(library_id)
    .fetch_all(&mut *tx)
    .await?;
    let removed = db::query(
        "DELETE FROM editions WHERE status = 'missing'
           AND work_id IN (SELECT id FROM works WHERE library_id = ?)",
    )
    .bind(library_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    for work in &works {
        if !write::delete_if_empty(&mut tx, work).await? {
            write::reindex(&mut tx, work).await?;
        }
    }
    write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    Ok(removed)
}
