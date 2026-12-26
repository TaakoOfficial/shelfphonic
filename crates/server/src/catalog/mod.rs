//! Works, editions, people and series. Every read takes a [`Viewer`] and returns only
//! what that viewer may see.

use crate::db;
use crate::db::{Pool, QueryBuilder};
use crate::delivery::{content_type, needs_conversion};
pub mod edit;
pub mod feed;
pub mod items;
pub mod rules;
pub(crate) mod search;
pub mod write;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};

use crate::auth::Viewer;
use crate::error::{AppError, Result};
use crate::progress::Progress;
use crate::reading::ReadingProgress;

type Builder = QueryBuilder;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum EditionKind {
    Audiobook,
    Ebook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum EditionStatus {
    Present,
    Missing,
}

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct NamedRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct SeriesRef {
    pub id: String,
    pub name: String,
    /// Position in the series. Text, because "2.5" and "1-3" occur.
    pub sequence: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Cover {
    /// Changes whenever the image does. Append it to the cover URL to cache forever.
    pub version: String,
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WorkSummary {
    pub id: String,
    pub library_id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub published_year: Option<i64>,
    pub added_at: i64,
    pub cover: Option<Cover>,
    pub authors: Vec<NamedRef>,
    pub series: Vec<SeriesRef>,
    pub kinds: Vec<EditionKind>,
    /// False when none of its editions can be found in storage.
    pub available: bool,
    /// Your place in the edition you listened to or read last.
    pub progress: Option<WorkProgress>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct WorkProgress {
    pub edition_id: String,
    pub duration_ms: Option<i64>,
    #[serde(flatten)]
    pub progress: Progress,
    /// For an ebook or comic, how much is read, from 0 to 1. Its `position_ms` is 0.
    pub fraction: Option<f64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorkPage {
    pub items: Vec<WorkSummary>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    /// The search found little as typed, so close spellings are included, exact matches first.
    pub close_matches: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorkDetail {
    #[serde(flatten)]
    pub summary: WorkSummary,
    pub description: Option<String>,
    pub genres: Vec<NamedRef>,
    /// The youngest age the book suits. Null is unrated.
    pub age_rating: Option<i64>,
    /// Fields a person has edited. Scans leave them alone.
    pub locked_fields: Vec<String>,
    pub editions: Vec<Edition>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Edition {
    pub id: String,
    pub kind: EditionKind,
    pub status: EditionStatus,
    pub publisher: Option<String>,
    pub published_year: Option<i64>,
    pub language: Option<String>,
    pub isbn: Option<String>,
    pub asin: Option<String>,
    pub duration_ms: Option<i64>,
    /// Your place in it, if you have started listening.
    pub progress: Option<Progress>,
    /// Your place in it, if you have started reading.
    pub reading: Option<ReadingProgress>,
    /// Pages of a comic.
    pub page_count: Option<i64>,
    pub size: i64,
    pub narrators: Vec<NamedRef>,
    pub files: Vec<MediaFile>,
    pub chapters: Vec<Chapter>,
    pub locked_fields: Vec<String>,
    /// Goes up when the files are reordered, added, removed, merged or split. A player
    /// sends the number it was given along with positions it reports.
    pub layout: i64,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct MediaFile {
    pub id: String,
    #[serde(skip)]
    pub edition_id: String,
    pub name: String,
    pub format: String,
    pub size: i64,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub codec: Option<String>,
    /// Why the file could not be read, if it could not.
    pub error: Option<String>,
    /// No browser or phone plays this as it is: ask for it converted, from `/converted` or
    /// `/hls`, instead of `/stream`.
    #[sqlx(skip)]
    pub needs_conversion: bool,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Chapter {
    #[serde(skip)]
    pub edition_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub title: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum WorkSort {
    #[default]
    Title,
    Author,
    Added,
    Year,
    /// Position in the series named by `series`.
    Sequence,
    /// Best match first. Needs `q`.
    Relevance,
    /// When you last listened or read.
    Listened,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProgressFilter {
    /// Started and not finished.
    Started,
    Finished,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct WorkQuery {
    /// Words to find in titles, people, series and identifiers. The last may be partial.
    pub q: Option<String>,
    pub library: Option<String>,
    /// Author id.
    pub author: Option<String>,
    /// Narrator id.
    pub narrator: Option<String>,
    /// Series id.
    pub series: Option<String>,
    /// Genre id.
    pub genre: Option<String>,
    #[param(inline)]
    pub kind: Option<EditionKind>,
    /// `true` for works in storage, `false` for works whose files are gone.
    pub available: Option<bool>,
    /// Books you are in the middle of, or have finished.
    #[param(inline)]
    pub progress: Option<ProgressFilter>,
    #[param(inline)]
    pub sort: Option<WorkSort>,
    #[param(inline)]
    pub order: Option<Order>,
    /// From 1.
    pub page: Option<i64>,
    /// 1 to 200. Defaults to 48.
    pub page_size: Option<i64>,
    /// Only books with an ebook in storage. Set by the OPDS catalogue, not by requests.
    #[serde(skip)]
    pub readable: bool,
    /// The rules of a smart collection, with `library` set. Not set by requests.
    #[serde(skip)]
    pub rules: Option<rules::Rules>,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct PersonSummary {
    pub id: String,
    pub name: String,
    pub work_count: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeriesSummary {
    pub id: String,
    pub name: String,
    pub work_count: i64,
    /// Up to three works with covers, in series order.
    pub covers: Vec<SeriesCover>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeriesCover {
    pub work_id: String,
    pub cover: Cover,
}

/// Restricts a query over books, the `works` table as `w`, to those the viewer may see:
/// in their libraries, and within their age rating. This and [`push_library_scope`] are the
/// only places either rule is written; a query that returns anything about a book uses it.
pub fn push_scope(query: &mut Builder, viewer: &Viewer) {
    push_library_scope(query, viewer, "w.library_id");
    if let Some((most, unrated)) = viewer.rating_limit() {
        // A comparison with null is never true, so unrated books are left out unless asked for.
        query.push(if unrated {
            " AND (w.age_rating IS NULL OR w.age_rating <= "
        } else {
            " AND (w.age_rating <= "
        });
        query.push_bind(most).push(")");
    }
}

/// Restricts a query to the viewer's libraries, for what belongs to a library and says
/// nothing about particular books. `column` is always a literal.
pub fn push_library_scope(query: &mut Builder, viewer: &Viewer, column: &'static str) {
    if !viewer.sees_all_libraries() {
        query
            .push(" AND ")
            .push(column)
            .push(" IN (SELECT library_id FROM user_libraries WHERE user_id = ")
            .push_bind(viewer.user_id.clone())
            .push(")");
    }
}

#[derive(FromRow)]
struct WorkRow {
    id: String,
    library_id: String,
    title: String,
    subtitle: Option<String>,
    published_year: Option<i64>,
    created_at: i64,
    cover_hash: Option<String>,
    cover_width: Option<i64>,
    cover_height: Option<i64>,
}

pub(crate) fn cover(hash: Option<String>, width: Option<i64>, height: Option<i64>) -> Option<Cover> {
    Some(Cover { version: hash?, width: width?, height: height? })
}

fn push_work_filters(
    query: &mut Builder,
    viewer: &Viewer,
    filter: &WorkQuery,
    fts: Option<&search::Expression>,
) -> Result<()> {
    query.push(" FROM works w");
    if fts.is_some() {
        query.push(" JOIN works_fts ON works_fts.rowid = w.seq");
    }
    query.push(" WHERE 1 = 1");
    if let Some(expression) = fts {
        query.push(" AND ");
        search::push_match(query, expression);
    }
    push_scope(query, viewer);
    if let Some(id) = &filter.library {
        query.push(" AND w.library_id = ").push_bind(id.clone());
    }
    for (value, clause) in [
        (&filter.author, " AND w.id IN (SELECT work_id FROM work_authors WHERE person_id = "),
        (&filter.series, " AND w.id IN (SELECT work_id FROM work_series WHERE series_id = "),
        (&filter.genre, " AND w.id IN (SELECT work_id FROM work_genres WHERE genre_id = "),
        (
            &filter.narrator,
            " AND w.id IN (SELECT e.work_id FROM edition_narrators n \
             JOIN editions e ON e.id = n.edition_id WHERE n.person_id = ",
        ),
    ] {
        if let Some(id) = value {
            query.push(clause).push_bind(id.clone()).push(")");
        }
    }
    if let Some(kind) = filter.kind {
        query
            .push(" AND EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.kind = ")
            .push_bind(kind)
            .push(")");
    }
    if let Some(progress) = filter.progress {
        query
            .push(" AND w.id IN (SELECT e.work_id FROM activity p JOIN editions e ON e.id = p.edition_id")
            .push(" WHERE p.user_id = ")
            .push_bind(viewer.user_id.clone())
            .push(match progress {
                ProgressFilter::Started => " AND NOT p.finished)",
                ProgressFilter::Finished => " AND p.finished)",
            });
    }
    if filter.readable {
        query.push(" AND EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND ");
        query.push(feed::READABLE).push(")");
    }
    if let Some(available) = filter.available {
        query.push(if available { " AND EXISTS" } else { " AND NOT EXISTS" });
        query.push(" (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.status = 'present')");
    }
    if let (Some(wanted), Some(library)) = (&filter.rules, &filter.library) {
        rules::push(query, viewer, library, wanted)?;
    }
    Ok(())
}

pub async fn list_works(pool: &Pool, viewer: &Viewer, filter: &WorkQuery) -> Result<WorkPage> {
    let page = filter.page.unwrap_or(1).clamp(1, 1_000_000);
    let page_size = filter.page_size.unwrap_or(48).clamp(1, 200);
    let empty = WorkPage { items: vec![], total: 0, page, page_size, close_matches: false };
    let words = filter.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
    let mut fts = match words {
        Some(q) => match search::expression(q) {
            Some(expression) => Some(expression),
            // Only punctuation: nothing can match.
            None => return Ok(empty),
        },
        None => None,
    };

    let count = async |fts: Option<&search::Expression>| -> Result<i64> {
        let mut query = Builder::new("SELECT COUNT(*)");
        push_work_filters(&mut query, viewer, filter, fts)?;
        Ok(query.build_query_scalar().fetch_one(pool).await?)
    };
    let mut total = count(fts.as_ref()).await?;
    // What matched as typed, when close spellings have been added to it.
    let mut exact = None;
    if total < search::ENOUGH
        && let Some(q) = words
        && let Some(wider) = search::wider(pool, viewer, q, total == 0).await?
    {
        let more = count(Some(&wider)).await?;
        if more > total {
            total = more;
            exact = fts.replace(wider);
        }
    }
    let close_matches = exact.is_some();
    if total == 0 {
        return Ok(empty);
    }

    let mut query = Builder::new(
        "SELECT w.id, w.library_id, w.title, w.subtitle, w.published_year, w.created_at,
                w.cover_hash, w.cover_width, w.cover_height",
    );
    push_work_filters(&mut query, viewer, filter, fts.as_ref())?;
    let default = if fts.is_some() { WorkSort::Relevance } else { WorkSort::Title };
    let descending = filter.order == Some(Order::Desc);
    let direction = if descending { " DESC" } else { " ASC" };
    query.push(" ORDER BY ");
    match filter.sort.unwrap_or(default) {
        WorkSort::Title => {
            query.push("w.sort_title").push(direction);
        }
        WorkSort::Author => {
            query.push("w.author_sort").push(direction).push(", w.sort_title").push(direction);
        }
        WorkSort::Added => {
            query.push("w.created_at").push(direction);
        }
        WorkSort::Year => {
            query.push("w.published_year IS NULL, w.published_year").push(direction);
        }
        WorkSort::Sequence => {
            let series = filter
                .series
                .clone()
                .ok_or_else(|| AppError::invalid("invalid_sort", "Sorting by sequence needs a series."))?;
            for column in ["s.sequence_sort IS NULL", "s.sequence_sort"] {
                query
                    .push("(SELECT ")
                    .push(column)
                    .push(" FROM work_series s WHERE s.work_id = w.id AND s.series_id = ")
                    .push_bind(series.clone())
                    .push(")");
                if column == "s.sequence_sort" {
                    query.push(direction).push(", w.sort_title");
                } else {
                    query.push(", ");
                }
            }
        }
        WorkSort::Listened => {
            query
                .push("(SELECT MAX(p.updated_at) FROM activity p JOIN editions e ON e.id = p.edition_id")
                .push(" WHERE e.work_id = w.id AND p.user_id = ")
                .push_bind(viewer.user_id.clone())
                .push(")")
                .push(direction)
                // Books never opened sort as the oldest, on either database.
                .push(if descending { " NULLS LAST" } else { " NULLS FIRST" });
        }
        WorkSort::Relevance => {
            let Some(expression) = &fts else {
                return Err(AppError::invalid("invalid_sort", "Sorting by relevance needs a search."));
            };
            if let Some(exact) = &exact {
                push_exact_first(&mut query, exact);
            }
            search::push_rank(&mut query, expression);
            query.push(", w.sort_title");
        }
    }
    // A unique last key keeps pages from overlapping.
    query.push(", w.id").push(direction);
    query.push(" LIMIT ").push_bind(page_size).push(" OFFSET ").push_bind((page - 1) * page_size);
    let rows: Vec<WorkRow> = query.build_query_as().fetch_all(pool).await?;
    Ok(WorkPage { items: summarize(pool, viewer, rows).await?, total, page, page_size, close_matches })
}

/// Orders books that match what was typed before ones that match a correction of it.
fn push_exact_first(query: &mut Builder, exact: &search::Expression) {
    query.push("w.seq NOT IN (SELECT rowid FROM works_fts WHERE ");
    search::push_match(query, exact);
    query.push("), ");
}

/// Work, edition, length, position, finished, when, and how much is read.
type Place = (String, String, Option<i64>, i64, bool, i64, Option<f64>);

/// Loads the related rows for a page of works in four queries, not four per work.
async fn summarize(pool: &Pool, viewer: &Viewer, rows: Vec<WorkRow>) -> Result<Vec<WorkSummary>> {
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let ids = serde_json::to_string(&ids).map_err(AppError::internal)?;
    let authors: Vec<(String, String, String)> = db::query_as(
        "SELECT a.work_id, p.id, p.name FROM work_authors a JOIN people p ON p.id = a.person_id
         WHERE a.work_id IN (SELECT value FROM json_each(?)) ORDER BY a.work_id, a.position",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let series: Vec<(String, String, String, Option<String>)> = db::query_as(
        "SELECT x.work_id, s.id, s.name, x.sequence FROM work_series x JOIN series s ON s.id = x.series_id
         WHERE x.work_id IN (SELECT value FROM json_each(?)) ORDER BY x.work_id, s.sort_name",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let editions: Vec<(String, EditionKind, bool)> = db::query_as(
        "SELECT work_id, kind, SUM(CASE WHEN status = 'present' THEN 1 ELSE 0 END) > 0 FROM editions
         WHERE work_id IN (SELECT value FROM json_each(?)) GROUP BY work_id, kind ORDER BY work_id, kind",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;

    // Newest first, so the first match for a work is the one to show.
    let progress: Vec<Place> = db::query_as(
        "SELECT e.work_id, e.id, e.duration_ms, p.position_ms, p.finished, p.updated_at, NULL
         FROM editions e JOIN progress p ON p.edition_id = e.id AND p.user_id = ?2
         WHERE e.work_id IN (SELECT value FROM json_each(?1)) AND (p.position_ms > 0 OR p.finished)
         UNION ALL
         SELECT e.work_id, e.id, NULL, 0, r.finished, r.updated_at, r.fraction
         FROM editions e JOIN reading r ON r.edition_id = e.id AND r.user_id = ?2
         WHERE e.work_id IN (SELECT value FROM json_each(?1)) AND (r.fraction > 0 OR r.finished)
         ORDER BY 6 DESC",
    )
    .bind(&ids)
    .bind(&viewer.user_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| WorkSummary {
            progress: progress.iter().find(|p| p.0 == row.id).map(|p| WorkProgress {
                edition_id: p.1.clone(),
                duration_ms: p.2,
                progress: Progress { position_ms: p.3, finished: p.4, updated_at: p.5 },
                fraction: p.6,
            }),
            authors: authors
                .iter()
                .filter(|a| a.0 == row.id)
                .map(|a| NamedRef { id: a.1.clone(), name: a.2.clone() })
                .collect(),
            series: series
                .iter()
                .filter(|s| s.0 == row.id)
                .map(|s| SeriesRef { id: s.1.clone(), name: s.2.clone(), sequence: s.3.clone() })
                .collect(),
            kinds: editions.iter().filter(|e| e.0 == row.id).map(|e| e.1).collect(),
            available: editions.iter().any(|e| e.0 == row.id && e.2),
            cover: cover(row.cover_hash, row.cover_width, row.cover_height),
            id: row.id,
            library_id: row.library_id,
            title: row.title,
            subtitle: row.subtitle,
            published_year: row.published_year,
            added_at: row.created_at,
        })
        .collect())
}

/// These books, in the order given. Ones the viewer may not see are left out.
pub async fn works_by_ids(pool: &Pool, viewer: &Viewer, ids: &[String]) -> Result<Vec<WorkSummary>> {
    let mut query = Builder::new(
        "SELECT w.id, w.library_id, w.title, w.subtitle, w.published_year, w.created_at,
                w.cover_hash, w.cover_width, w.cover_height
         FROM works w WHERE w.id IN (SELECT value FROM json_each(",
    );
    query.push_bind(serde_json::to_string(ids).map_err(AppError::internal)?).push("))");
    push_scope(&mut query, viewer);
    let rows: Vec<WorkRow> = query.build_query_as().fetch_all(pool).await?;
    let mut works: HashMap<String, WorkSummary> =
        summarize(pool, viewer, rows).await?.into_iter().map(|w| (w.id.clone(), w)).collect();
    Ok(ids.iter().filter_map(|id| works.remove(id)).collect())
}

/// The book behind each of these editions, in the order given. Ones the viewer may not
/// see are left out.
pub async fn works_of_editions(
    pool: &Pool,
    viewer: &Viewer,
    edition_ids: &[String],
) -> Result<Vec<(String, WorkSummary)>> {
    let ids = serde_json::to_string(edition_ids).map_err(AppError::internal)?;
    let mut query = Builder::new(
        "SELECT w.id, w.library_id, w.title, w.subtitle, w.published_year, w.created_at,
                w.cover_hash, w.cover_width, w.cover_height
         FROM works w WHERE w.id IN (SELECT work_id FROM editions WHERE id IN (SELECT value FROM json_each(",
    );
    query.push_bind(ids.clone()).push("))) ");
    push_scope(&mut query, viewer);
    let rows: Vec<WorkRow> = query.build_query_as().fetch_all(pool).await?;
    let works: HashMap<String, WorkSummary> =
        summarize(pool, viewer, rows).await?.into_iter().map(|w| (w.id.clone(), w)).collect();
    let editions: HashMap<String, String> =
        db::query_as("SELECT id, work_id FROM editions WHERE id IN (SELECT value FROM json_each(?))")
            .bind(ids)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    Ok(edition_ids
        .iter()
        .filter_map(|id| Some((id.clone(), works.get(editions.get(id)?)?.clone())))
        .collect())
}

pub fn work_not_found() -> AppError {
    AppError::not_found("work_not_found", "That book does not exist.")
}

pub async fn get_work(pool: &Pool, viewer: &Viewer, id: &str) -> Result<WorkDetail> {
    let mut query = Builder::new(
        "SELECT w.id, w.library_id, w.title, w.subtitle, w.published_year, w.created_at,
                w.cover_hash, w.cover_width, w.cover_height
         FROM works w WHERE w.id = ",
    );
    query.push_bind(id.to_owned());
    push_scope(&mut query, viewer);
    let row: WorkRow = query.build_query_as().fetch_optional(pool).await?.ok_or_else(work_not_found)?;
    let summary = summarize(pool, viewer, vec![row]).await?.pop().ok_or_else(work_not_found)?;

    let (description, locked, age_rating): (Option<String>, String, Option<i64>) =
        db::query_as("SELECT description, locked_fields, age_rating FROM works WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let genres = db::query_as(
        "SELECT g.id, g.name FROM work_genres w JOIN genres g ON g.id = w.genre_id
         WHERE w.work_id = ? ORDER BY g.name",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(WorkDetail {
        summary,
        description,
        genres,
        age_rating,
        locked_fields: parse_locks(&locked),
        editions: load_editions(pool, viewer, id).await?,
    })
}

async fn load_editions(pool: &Pool, viewer: &Viewer, work_id: &str) -> Result<Vec<Edition>> {
    #[derive(FromRow)]
    struct Row {
        id: String,
        kind: EditionKind,
        status: EditionStatus,
        publisher: Option<String>,
        published_year: Option<i64>,
        language: Option<String>,
        isbn: Option<String>,
        asin: Option<String>,
        duration_ms: Option<i64>,
        page_count: Option<i64>,
        size: i64,
        locked_fields: String,
    }
    let rows: Vec<Row> = db::query_as(
        "SELECT id, kind, status, publisher, published_year, language, isbn, asin, duration_ms,
                size, locked_fields, page_count
         FROM editions WHERE work_id = ? ORDER BY kind, root_path",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    let narrators: Vec<(String, String, String)> = db::query_as(
        "SELECT n.edition_id, p.id, p.name FROM edition_narrators n
         JOIN people p ON p.id = n.person_id JOIN editions e ON e.id = n.edition_id
         WHERE e.work_id = ? ORDER BY n.position",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    // Clients get the file name, never the folder it is in.
    let mut files: Vec<MediaFile> = db::query_as(
        "SELECT f.id, f.edition_id, f.path AS name, f.format, f.size, f.duration_ms, f.bitrate,
                f.codec, f.error
         FROM media_files f JOIN editions e ON e.id = f.edition_id
         WHERE e.work_id = ? ORDER BY f.position",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;
    for file in &mut files {
        file.needs_conversion = needs_conversion(content_type(&file.format));
        if let Some((_, name)) = file.name.rsplit_once('/') {
            file.name = name.to_owned();
        }
    }
    let mut chapters: Vec<Chapter> = db::query_as(
        "SELECT c.edition_id, c.start_ms, c.end_ms, c.title
         FROM chapters c JOIN editions e ON e.id = c.edition_id
         WHERE e.work_id = ? ORDER BY c.edition_id, c.position",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;

    let layouts: Vec<(String, i64)> = db::query_as(
        "SELECT m.edition_id, MAX(m.revision) FROM track_moves m JOIN editions e ON e.id = m.edition_id
         WHERE e.work_id = ? GROUP BY m.edition_id",
    )
    .bind(work_id)
    .fetch_all(pool)
    .await?;

    let progress: Vec<(String, i64, bool, i64)> = db::query_as(
        "SELECT p.edition_id, p.position_ms, p.finished, p.updated_at
         FROM progress p JOIN editions e ON e.id = p.edition_id
         WHERE e.work_id = ? AND p.user_id = ? AND (p.position_ms > 0 OR p.finished)",
    )
    .bind(work_id)
    .bind(&viewer.user_id)
    .fetch_all(pool)
    .await?;

    let reading: Vec<(String, String, f64, bool, i64)> = db::query_as(
        "SELECT r.edition_id, r.location, r.fraction, r.finished, r.updated_at
         FROM reading r JOIN editions e ON e.id = r.edition_id
         WHERE e.work_id = ? AND r.user_id = ? AND (r.fraction > 0 OR r.finished)",
    )
    .bind(work_id)
    .bind(&viewer.user_id)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|row| Edition {
            progress: progress.iter().find(|p| p.0 == row.id).map(|p| Progress {
                position_ms: p.1,
                finished: p.2,
                updated_at: p.3,
            }),
            reading: reading.iter().find(|r| r.0 == row.id).map(|r| ReadingProgress {
                location: r.1.clone(),
                fraction: r.2,
                finished: r.3,
                updated_at: r.4,
            }),
            page_count: row.page_count,
            narrators: narrators
                .iter()
                .filter(|n| n.0 == row.id)
                .map(|n| NamedRef { id: n.1.clone(), name: n.2.clone() })
                .collect(),
            files: files.extract_if(.., |f| f.edition_id == row.id).collect(),
            chapters: chapters.extract_if(.., |c| c.edition_id == row.id).collect(),
            locked_fields: parse_locks(&row.locked_fields),
            layout: layouts.iter().find(|l| l.0 == row.id).map_or(0, |l| l.1),
            id: row.id,
            kind: row.kind,
            status: row.status,
            publisher: row.publisher,
            published_year: row.published_year,
            language: row.language,
            isbn: row.isbn,
            asin: row.asin,
            duration_ms: row.duration_ms,
            size: row.size,
        })
        .collect())
}

pub fn parse_locks(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// The hash of a work's cover, if the viewer may see the work and it has one.
pub async fn cover_hash(pool: &Pool, viewer: &Viewer, work_id: &str) -> Result<String> {
    let mut query = Builder::new("SELECT w.cover_hash FROM works w WHERE w.id = ");
    query.push_bind(work_id.to_owned());
    push_scope(&mut query, viewer);
    query
        .build_query_scalar::<Option<String>>()
        .fetch_optional(pool)
        .await?
        .flatten()
        .ok_or_else(|| AppError::not_found("cover_not_found", "This book has no cover."))
}

#[derive(FromRow)]
pub struct FileLocation {
    pub location_id: String,
    pub provider: String,
    pub root: String,
    pub path: String,
    pub format: String,
}

/// Where a media file is stored, if the viewer may see it.
pub async fn file_location(pool: &Pool, viewer: &Viewer, file_id: &str) -> Result<FileLocation> {
    let mut query = Builder::new(
        "SELECT l.id AS location_id, l.provider, l.path AS root, f.path, f.format
         FROM media_files f JOIN storage_locations l ON l.id = f.location_id
         JOIN editions e ON e.id = f.edition_id JOIN works w ON w.id = e.work_id WHERE f.id = ",
    );
    query.push_bind(file_id.to_owned());
    push_scope(&mut query, viewer);
    query
        .build_query_as()
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found("file_not_found", "That file does not exist."))
}

/// Which edition a media file belongs to. For a file the viewer has already been given.
pub async fn edition_of_file(pool: &Pool, file_id: &str) -> Result<String> {
    Ok(db::query_scalar("SELECT edition_id FROM media_files WHERE id = ?")
        .bind(file_id)
        .fetch_one(pool)
        .await?)
}

/// An edition's kind and its first file, if the viewer may see it. For books that are read.
pub async fn book_file(
    pool: &Pool,
    viewer: &Viewer,
    edition_id: &str,
) -> Result<(EditionKind, FileLocation)> {
    let (kind, _) = edition_length(pool, viewer, edition_id).await?;
    let file = db::query_as(
        "SELECT l.id AS location_id, l.provider, l.path AS root, f.path, f.format
         FROM media_files f JOIN storage_locations l ON l.id = f.location_id
         WHERE f.edition_id = ? ORDER BY f.position LIMIT 1",
    )
    .bind(edition_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found("file_not_found", "That file does not exist."))?;
    Ok((kind, file))
}

/// What an edition is and how long it lasts, if the viewer may see it.
pub async fn edition_length(pool: &Pool, viewer: &Viewer, id: &str) -> Result<(EditionKind, Option<i64>)> {
    let mut query = Builder::new(
        "SELECT e.kind, e.duration_ms FROM editions e JOIN works w ON w.id = e.work_id WHERE e.id = ",
    );
    query.push_bind(id.to_owned());
    push_scope(&mut query, viewer);
    query
        .build_query_as()
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found("edition_not_found", "That edition does not exist."))
}

/// A book's title and every file of one of its editions, in order, if the viewer may see it.
pub async fn edition_files(
    pool: &Pool,
    viewer: &Viewer,
    edition_id: &str,
) -> Result<(String, Vec<FileLocation>)> {
    edition_length(pool, viewer, edition_id).await?;
    let title: String =
        db::query_scalar("SELECT w.title FROM editions e JOIN works w ON w.id = e.work_id WHERE e.id = ?")
            .bind(edition_id)
            .fetch_one(pool)
            .await?;
    let files: Vec<FileLocation> = db::query_as(
        "SELECT l.id AS location_id, l.provider, l.path AS root, f.path, f.format
         FROM media_files f JOIN storage_locations l ON l.id = f.location_id
         WHERE f.edition_id = ? ORDER BY f.position",
    )
    .bind(edition_id)
    .fetch_all(pool)
    .await?;
    if files.is_empty() {
        return Err(AppError::not_found("file_missing", "This book has no files."));
    }
    Ok((title, files))
}

pub async fn list_authors(pool: &Pool, viewer: &Viewer) -> Result<Vec<PersonSummary>> {
    let mut query = Builder::new(
        "SELECT p.id, p.name, COUNT(*) AS work_count
         FROM work_authors a JOIN people p ON p.id = a.person_id JOIN works w ON w.id = a.work_id
         WHERE 1 = 1",
    );
    push_scope(&mut query, viewer);
    query.push(" GROUP BY p.id ORDER BY p.sort_name");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

pub async fn list_narrators(pool: &Pool, viewer: &Viewer) -> Result<Vec<PersonSummary>> {
    let mut query = Builder::new(
        "SELECT p.id, p.name, COUNT(DISTINCT e.work_id) AS work_count
         FROM edition_narrators n JOIN people p ON p.id = n.person_id
         JOIN editions e ON e.id = n.edition_id JOIN works w ON w.id = e.work_id
         WHERE 1 = 1",
    );
    push_scope(&mut query, viewer);
    query.push(" GROUP BY p.id ORDER BY p.sort_name");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

pub async fn list_series(pool: &Pool, viewer: &Viewer) -> Result<Vec<SeriesSummary>> {
    let mut query = Builder::new(
        "SELECT s.id, s.name, COUNT(*) FROM series s JOIN work_series x ON x.series_id = s.id
         JOIN works w ON w.id = x.work_id WHERE 1 = 1",
    );
    push_scope(&mut query, viewer);
    query.push(" GROUP BY s.id ORDER BY s.sort_name");
    let rows: Vec<(String, String, i64)> = query.build_query_as().fetch_all(pool).await?;

    let mut query = Builder::new(
        "SELECT series_id, work_id, cover_hash, cover_width, cover_height FROM (
           SELECT x.series_id, w.id AS work_id, w.cover_hash, w.cover_width, w.cover_height,
                  ROW_NUMBER() OVER (PARTITION BY x.series_id
                                     ORDER BY x.sequence_sort IS NULL, x.sequence_sort, w.sort_title) AS n
           FROM work_series x JOIN works w ON w.id = x.work_id WHERE w.cover_hash IS NOT NULL",
    );
    push_scope(&mut query, viewer);
    query.push(") WHERE n <= 3 ORDER BY series_id, n");
    type CoverRow = (String, String, String, i64, i64);
    let rows_with_covers: Vec<CoverRow> = query.build_query_as().fetch_all(pool).await?;
    let mut covers: std::collections::HashMap<String, Vec<SeriesCover>> = Default::default();
    for (series_id, work_id, version, width, height) in rows_with_covers {
        covers
            .entry(series_id)
            .or_default()
            .push(SeriesCover { work_id, cover: Cover { version, width, height } });
    }
    Ok(rows
        .into_iter()
        .map(|(id, name, work_count)| SeriesSummary {
            covers: covers.remove(&id).unwrap_or_default(),
            id,
            name,
            work_count,
        })
        .collect())
}

pub async fn list_genres(pool: &Pool, viewer: &Viewer) -> Result<Vec<PersonSummary>> {
    let mut query = Builder::new(
        "SELECT g.id, g.name, COUNT(*) AS work_count
         FROM work_genres x JOIN genres g ON g.id = x.genre_id JOIN works w ON w.id = x.work_id
         WHERE 1 = 1",
    );
    push_scope(&mut query, viewer);
    query.push(" GROUP BY g.id ORDER BY g.name COLLATE NOCASE");
    Ok(query.build_query_as().fetch_all(pool).await?)
}
