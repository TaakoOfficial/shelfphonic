//! The catalogue as a list of things to play or read: one item per audiobook edition,
//! with the work's ebook beside it, and one item for a work that only has ebooks.
//! Apps that know nothing of works and editions see the library this way.

use crate::db;
use crate::db::Pool;
use std::collections::HashMap;

use serde_json::to_string;
use sqlx::FromRow;

use super::{
    Builder, Chapter, EditionKind, NamedRef, SeriesRef, push_exact_first, push_library_scope, push_scope,
    rules,
    search::{self, Expression},
};
use crate::auth::Viewer;
use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemSort {
    #[default]
    Title,
    Author,
    Added,
    Updated,
    Year,
    Size,
    Duration,
    /// Position in the series named by the query.
    Sequence,
    /// When the viewer last listened.
    Listened,
    Finished,
    Random,
    /// Best match first. Needs `q`.
    Relevance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemProgress {
    NotStarted,
    InProgress,
    Finished,
    NotFinished,
}

#[derive(Debug, Default, Clone)]
pub struct ItemQuery<'a> {
    pub library: Option<&'a str>,
    pub ids: Option<&'a [String]>,
    pub q: Option<&'a str>,
    /// Author id.
    pub author: Option<&'a str>,
    /// Series id.
    pub series: Option<&'a str>,
    pub without_series: bool,
    pub narrator_name: Option<&'a str>,
    pub genre_name: Option<&'a str>,
    pub language: Option<&'a str>,
    pub has_ebook: Option<bool>,
    pub missing: Option<bool>,
    pub progress: Option<ItemProgress>,
    pub sort: ItemSort,
    pub descending: bool,
    /// Stands one book in for each series.
    pub collapse_series: bool,
    /// The rules of a smart collection, which must have passed `Rules::check`. They look at
    /// the library named above, so `library` must be set.
    pub rules: Option<&'a rules::Rules>,
    /// None returns everything.
    pub limit: Option<i64>,
    pub offset: i64,
}

#[derive(Debug, Clone, FromRow)]
struct Row {
    id: String,
    work_id: String,
    library_id: String,
    location_id: String,
    kind: EditionKind,
    available: bool,
    title: String,
    subtitle: Option<String>,
    description: Option<String>,
    published_year: Option<i64>,
    publisher: Option<String>,
    language: Option<String>,
    isbn: Option<String>,
    asin: Option<String>,
    added_at: i64,
    updated_at: i64,
    duration_ms: Option<i64>,
    size: i64,
    has_cover: bool,
    file_count: i64,
    chapter_count: i64,
    ebook_file: Option<String>,
    ebook_format: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub work_id: String,
    pub library_id: String,
    pub location_id: String,
    pub kind: EditionKind,
    pub available: bool,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub published_year: Option<i64>,
    pub publisher: Option<String>,
    pub language: Option<String>,
    pub isbn: Option<String>,
    pub asin: Option<String>,
    pub added_at: i64,
    pub updated_at: i64,
    pub duration_ms: i64,
    pub size: i64,
    pub has_cover: bool,
    pub audio_files: i64,
    pub chapter_count: i64,
    /// File id and format of the work's ebook.
    pub ebook: Option<(String, String)>,
    pub authors: Vec<NamedRef>,
    pub narrators: Vec<String>,
    pub series: Vec<SeriesRef>,
    pub genres: Vec<String>,
}

/// The series a listed item stands for.
#[derive(Debug, Clone)]
pub struct Collapsed {
    pub id: String,
    pub name: String,
    pub item_ids: Vec<String>,
}

pub struct ItemPage {
    pub items: Vec<(Item, Option<Collapsed>)>,
    pub total: i64,
}

#[derive(Debug, FromRow)]
pub struct ItemFile {
    pub id: String,
    /// Relative to the book's own folder.
    pub name: String,
    pub format: String,
    pub size: i64,
    pub modified_ms: i64,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub codec: Option<String>,
    pub channels: Option<i64>,
    pub added_at: i64,
}

pub struct ItemContents {
    pub audio: Vec<ItemFile>,
    pub chapters: Vec<Chapter>,
    pub ebook: Option<ItemFile>,
}

/// Which editions are items: audiobooks, and the oldest ebook of a work without any.
const IS_ITEM: &str = "(e.kind = 'audiobook' OR NOT EXISTS (SELECT 1 FROM editions x
    WHERE x.work_id = w.id AND (x.kind = 'audiobook' OR x.id < e.id)))";

const EBOOK: &str = "FROM media_files f JOIN editions b ON b.id = f.edition_id
    WHERE b.work_id = w.id AND b.kind = 'ebook' AND b.status = 'present' ORDER BY b.id, f.position LIMIT 1";

/// Resolve the same ebook that an app was offered, including for an audiobook with a
/// companion volume. Never take an edition id or format from the progress report.
pub async fn reading_target(
    pool: &Pool,
    viewer: &Viewer,
    item: &str,
) -> Result<(String, String, Option<i64>)> {
    let mut query = Builder::new(
        "SELECT f.edition_id, f.format, b.page_count FROM works w
         JOIN editions e ON e.work_id = w.id
         LEFT JOIN media_files f ON f.id = (SELECT f.id ",
    );
    query.push(EBOOK).push(") LEFT JOIN editions b ON b.id = f.edition_id WHERE ");
    query.push(IS_ITEM).push(" AND e.id = ").push_bind(item.to_owned());
    push_scope(&mut query, viewer);
    let (edition, format, pages): (Option<String>, Option<String>, Option<i64>) = query
        .build_query_as()
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found("item_not_found", "That book does not exist."))?;
    let (Some(edition), Some(format)) = (edition, format) else {
        return Err(AppError::invalid("no_ebook", "This book has no ebook."));
    };
    Ok((edition, format, pages))
}

fn push_filters(
    query: &mut Builder,
    viewer: &Viewer,
    filter: &ItemQuery<'_>,
    fts: Option<&Expression>,
) -> Result<()> {
    query.push(" WHERE ").push(IS_ITEM);
    if let Some(expression) = fts {
        query.push(" AND ");
        search::push_match(query, expression);
    }
    push_scope(query, viewer);
    if let Some(ids) = filter.ids {
        query
            .push(" AND e.id IN (SELECT value FROM json_each(")
            .push_bind(to_string(ids).unwrap_or_default())
            .push("))");
    }
    for (value, before, after) in [
        (filter.library, " AND w.library_id = ", ""),
        (filter.language, " AND e.language = ", ""),
        (filter.author, " AND w.id IN (SELECT work_id FROM work_authors WHERE person_id = ", ")"),
        (filter.series, " AND w.id IN (SELECT work_id FROM work_series WHERE series_id = ", ")"),
        (
            filter.genre_name,
            " AND w.id IN (SELECT x.work_id FROM work_genres x JOIN genres g ON g.id = x.genre_id WHERE g.name = ",
            ")",
        ),
        (
            filter.narrator_name,
            " AND e.id IN (SELECT n.edition_id FROM edition_narrators n JOIN people p ON p.id = n.person_id WHERE p.name = ",
            ")",
        ),
    ] {
        if let Some(value) = value {
            query.push(before).push_bind(value.to_owned()).push(after);
        }
    }
    if filter.without_series {
        query.push(" AND NOT EXISTS (SELECT 1 FROM work_series x WHERE x.work_id = w.id)");
    }
    if let Some(wanted) = filter.has_ebook {
        query.push(if wanted { " AND EXISTS" } else { " AND NOT EXISTS" });
        query.push(
            " (SELECT 1 FROM editions b WHERE b.work_id = w.id AND b.kind = 'ebook' AND b.status = 'present')",
        );
    }
    if let Some(missing) = filter.missing {
        query.push(if missing { " AND e.status = 'missing'" } else { " AND e.status = 'present'" });
    }
    if let Some(progress) = filter.progress {
        let (exists, condition) = match progress {
            ItemProgress::NotStarted => (false, "(p.position_ms > 0 OR p.finished)"),
            ItemProgress::InProgress => (true, "p.position_ms > 0 AND NOT p.finished"),
            ItemProgress::Finished => (true, "p.finished"),
            ItemProgress::NotFinished => (false, "p.finished"),
        };
        query
            .push(if exists { " AND EXISTS" } else { " AND NOT EXISTS" })
            .push(" (SELECT 1 FROM progress p WHERE p.edition_id = e.id AND ")
            .push(condition)
            .push(" AND p.user_id = ")
            .push_bind(viewer.user_id.clone())
            .push(")");
    }
    if let (Some(wanted), Some(library)) = (filter.rules, filter.library) {
        rules::push(query, viewer, library, wanted)?;
    }
    Ok(())
}

fn push_from(query: &mut Builder, fts: bool) {
    query.push(" FROM works w JOIN editions e ON e.work_id = w.id");
    if fts {
        query.push(" JOIN works_fts ON works_fts.rowid = w.seq");
    }
}

fn push_order(
    query: &mut Builder,
    viewer: &Viewer,
    filter: &ItemQuery<'_>,
    fts: Option<&Expression>,
    exact: Option<&Expression>,
) -> Result<()> {
    let direction = if filter.descending { " DESC" } else { " ASC" };
    let progress = |query: &mut Builder, column: &'static str| {
        query
            .push("(SELECT p.")
            .push(column)
            .push(" FROM progress p WHERE p.edition_id = e.id AND p.user_id = ")
            .push_bind(viewer.user_id.clone())
            .push(")");
    };
    let title = if filter.collapse_series { "COALESCE(s.sort_name, w.sort_title)" } else { "w.sort_title" };
    match filter.sort {
        ItemSort::Title => drop(query.push(title)),
        ItemSort::Author => drop(query.push("w.author_sort").push(direction).push(", w.sort_title")),
        ItemSort::Added => drop(query.push("w.created_at")),
        ItemSort::Updated => drop(query.push("MAX(w.updated_at, e.updated_at)")),
        ItemSort::Year => drop(query.push("w.published_year IS NULL, w.published_year")),
        ItemSort::Size => drop(query.push("e.size")),
        ItemSort::Duration => drop(query.push("e.duration_ms")),
        ItemSort::Random => drop(query.push("random()")),
        ItemSort::Listened => progress(query, "updated_at"),
        ItemSort::Finished => progress(query, "finished_at"),
        ItemSort::Sequence => {
            let series = filter
                .series
                .ok_or_else(|| AppError::invalid("invalid_sort", "Sorting by sequence needs a series."))?;
            query
                .push("(SELECT COALESCE(o.sequence_sort, 1e9) FROM work_series o WHERE o.work_id = w.id AND o.series_id = ")
                .push_bind(series.to_owned())
                .push(")")
                .push(direction)
                .push(", w.sort_title");
        }
        ItemSort::Relevance => match fts {
            Some(expression) => {
                if let Some(exact) = exact {
                    push_exact_first(query, exact);
                }
                search::push_rank(query, expression);
            }
            None => drop(query.push("w.sort_title")),
        },
    }
    // Better matches have lower scores, so "descending" would put the worst first.
    query.push(if filter.sort == ItemSort::Relevance { " ASC" } else { direction });
    // What a book lacks sorts as the least, on either database.
    if matches!(filter.sort, ItemSort::Duration | ItemSort::Listened | ItemSort::Finished) {
        query.push(if filter.descending { " NULLS LAST" } else { " NULLS FIRST" });
    }
    // A unique last key keeps pages from overlapping.
    query.push(", e.id").push(direction);
    Ok(())
}

pub async fn list(pool: &Pool, viewer: &Viewer, filter: &ItemQuery<'_>) -> Result<ItemPage> {
    let mut fts = match filter.q {
        Some(q) => match search::expression(q) {
            Some(expression) => Some(expression),
            None => return Ok(ItemPage { items: vec![], total: 0 }),
        },
        None => None,
    };
    let count = async |fts: Option<&Expression>| -> Result<i64> {
        let mut query = Builder::new("SELECT COUNT(*)");
        push_from(&mut query, fts.is_some());
        push_filters(&mut query, viewer, filter, fts)?;
        Ok(query.build_query_scalar().fetch_one(pool).await?)
    };
    // As for books: when little matches as typed, close spellings are added.
    let mut exact = None;
    let mut found = None;
    if let Some(q) = filter.q {
        let mut total = count(fts.as_ref()).await?;
        if total < search::ENOUGH
            && let Some(wider) = search::wider(pool, viewer, q, total == 0).await?
        {
            let more = count(Some(&wider)).await?;
            if more > total {
                total = more;
                exact = fts.replace(wider);
            }
        }
        found = Some(total);
    }
    let fts = fts.as_ref();
    let exact = exact.as_ref();
    let limit = filter.limit.unwrap_or(i64::MAX);
    if filter.collapse_series {
        return collapsed(pool, viewer, filter, fts, exact, limit).await;
    }
    let total = match found {
        Some(total) => total,
        None => count(fts).await?,
    };
    if total == 0 {
        return Ok(ItemPage { items: vec![], total });
    }
    let mut query = Builder::new("SELECT e.id");
    push_from(&mut query, fts.is_some());
    push_filters(&mut query, viewer, filter, fts)?;
    query.push(" ORDER BY ");
    push_order(&mut query, viewer, filter, fts, exact)?;
    query.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(filter.offset);
    let ids: Vec<String> = query.build_query_scalar().fetch_all(pool).await?;
    let items = load(pool, viewer, &ids).await?.into_iter().map(|i| (i, None)).collect();
    Ok(ItemPage { items, total })
}

async fn collapsed(
    pool: &Pool,
    viewer: &Viewer,
    filter: &ItemQuery<'_>,
    fts: Option<&Expression>,
    exact: Option<&Expression>,
    limit: i64,
) -> Result<ItemPage> {
    const FROM_SERIES: &str =
        " LEFT JOIN work_series x ON x.work_id = w.id LEFT JOIN series s ON s.id = x.series_id";
    #[derive(FromRow)]
    struct Group {
        id: String,
        series_id: Option<String>,
        series_name: Option<String>,
        total: i64,
    }
    // Each series is listed once, placed by its first book.
    let mut query = Builder::default();
    if pool.is_postgres() {
        query.push(
            "SELECT g.id, g.series_id, g.series_name, COUNT(*) OVER () AS total FROM (
             SELECT e.id, s.id AS series_id, s.name AS series_name, ROW_NUMBER() OVER (
                 PARTITION BY COALESCE(s.id, e.id)
                 ORDER BY COALESCE(x.sequence_sort, 1e9), w.sort_title COLLATE \"C\", e.id) AS place",
        );
    } else {
        // SQLite takes the other columns from the row that has the minimum.
        query.push(
            "SELECT e.id, s.id AS series_id, s.name AS series_name, COUNT(*) OVER () AS total,
             MIN(printf('%015.4f ', COALESCE(x.sequence_sort, 1e9)) || w.sort_title) AS first",
        );
    }
    push_from(&mut query, fts.is_some());
    query.push(FROM_SERIES);
    push_filters(&mut query, viewer, filter, fts)?;
    if pool.is_postgres() {
        query.push(
            ") AS g JOIN editions e ON e.id = g.id JOIN works w ON w.id = e.work_id
             LEFT JOIN series s ON s.id = g.series_id",
        );
        if fts.is_some() {
            query.push(" JOIN works_fts ON works_fts.rowid = w.seq");
        }
        query.push(" WHERE g.place = 1 ORDER BY ");
    } else {
        query.push(" GROUP BY COALESCE(s.id, e.id) ORDER BY ");
    }
    push_order(&mut query, viewer, filter, fts, exact)?;
    query.push(" LIMIT ").push_bind(limit).push(" OFFSET ").push_bind(filter.offset);
    let groups: Vec<Group> = query.build_query_as().fetch_all(pool).await?;
    let Some(total) = groups.first().map(|g| g.total) else {
        // Nothing, or a page past the end.
        let mut query = Builder::new("SELECT COUNT(DISTINCT COALESCE(s.id, e.id))");
        push_from(&mut query, fts.is_some());
        query.push(FROM_SERIES);
        push_filters(&mut query, viewer, filter, fts)?;
        let total = query.build_query_scalar().fetch_one(pool).await?;
        return Ok(ItemPage { items: vec![], total });
    };

    let shown: Vec<&str> = groups.iter().filter_map(|g| g.series_id.as_deref()).collect();
    // CROSS JOIN makes SQLite start from the few series on this page. PostgreSQL plans
    // for itself, and takes no condition on one.
    let join = if pool.is_postgres() { " JOIN " } else { " CROSS JOIN " };
    let mut query = Builder::new("SELECT x.series_id, e.id FROM work_series x");
    query.push(join).push("works w ON w.id = x.work_id");
    query.push(join).push("editions e ON e.work_id = w.id");
    if fts.is_some() {
        query.push(join).push("works_fts ON works_fts.rowid = w.seq");
    }
    push_filters(&mut query, viewer, filter, fts)?;
    query
        .push(" AND x.series_id IN (SELECT value FROM json_each(")
        .push_bind(to_string(&shown).unwrap_or_default())
        .push(")) ORDER BY COALESCE(x.sequence_sort, 1e9), w.sort_title, e.id");
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    for (series, item) in query.build_query_as::<(String, String)>().fetch_all(pool).await? {
        members.entry(series).or_default().push(item);
    }

    let ids: Vec<String> = groups.iter().map(|g| g.id.clone()).collect();
    let loaded: HashMap<String, Item> =
        load(pool, viewer, &ids).await?.into_iter().map(|i| (i.id.clone(), i)).collect();
    let items = groups
        .into_iter()
        .filter_map(|g| {
            let item = loaded.get(&g.id)?.clone();
            let series = g.series_id.zip(g.series_name).map(|(id, name)| Collapsed {
                item_ids: members.remove(&id).unwrap_or_default(),
                id,
                name,
            });
            Some((item, series))
        })
        .collect();
    Ok(ItemPage { items, total })
}

/// Which items belong to each series, in reading order, as (series id, item id).
pub async fn series_members(pool: &Pool, viewer: &Viewer, series: &[&str]) -> Result<Vec<(String, String)>> {
    let mut query = Builder::new("SELECT s.series_id, e.id");
    push_from(&mut query, false);
    query.push(" JOIN work_series s ON s.work_id = w.id");
    push_filters(&mut query, viewer, &ItemQuery::default(), None)?;
    query
        .push(" AND s.series_id IN (SELECT value FROM json_each(")
        .push_bind(to_string(series).map_err(AppError::internal)?)
        .push(")) ORDER BY s.series_id, COALESCE(s.sequence_sort, 1e9), w.sort_title, e.id");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

/// Loads items in the order of `ids`. Ids the viewer may not see are left out.
pub async fn load(pool: &Pool, viewer: &Viewer, ids: &[String]) -> Result<Vec<Item>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut query = Builder::new(
        "SELECT e.id, w.id AS work_id, w.library_id, e.location_id, e.kind,
                e.status = 'present' AS available, w.title, w.subtitle, w.description,
                COALESCE(e.published_year, w.published_year) AS published_year, e.publisher, e.language,
                e.isbn, e.asin, w.created_at AS added_at, MAX(w.updated_at, e.updated_at) AS updated_at,
                e.duration_ms, e.size, w.cover_hash IS NOT NULL AS has_cover,
                (SELECT COUNT(*) FROM media_files f WHERE f.edition_id = e.id) AS file_count,
                (SELECT COUNT(*) FROM chapters c WHERE c.edition_id = e.id) AS chapter_count,
                (SELECT f.id ",
    );
    query.push(EBOOK).push(") AS ebook_file, (SELECT f.format ").push(EBOOK).push(") AS ebook_format");
    push_from(&mut query, false);
    push_filters(&mut query, viewer, &ItemQuery { ids: Some(ids), ..Default::default() }, None)?;
    let rows: Vec<Row> = query.build_query_as().fetch_all(pool).await?;

    let works =
        to_string(&rows.iter().map(|r| &r.work_id).collect::<Vec<_>>()).map_err(AppError::internal)?;
    let editions = to_string(&rows.iter().map(|r| &r.id).collect::<Vec<_>>()).map_err(AppError::internal)?;
    let related = |sql: &'static str, ids: &str| db::query_as(sql).bind(ids.to_owned()).fetch_all(pool);
    type Related = Vec<(String, String, String, Option<String>)>;
    let (authors, narrators, series, genres): (Related, Related, Related, Related) = tokio::try_join!(
        related(
            "SELECT a.work_id, p.id, p.name, NULL FROM work_authors a JOIN people p ON p.id = a.person_id
             WHERE a.work_id IN (SELECT value FROM json_each(?)) ORDER BY a.work_id, a.position",
            &works
        ),
        related(
            "SELECT n.edition_id, p.id, p.name, NULL FROM edition_narrators n JOIN people p ON p.id = n.person_id
             WHERE n.edition_id IN (SELECT value FROM json_each(?)) ORDER BY n.edition_id, n.position",
            &editions
        ),
        related(
            "SELECT x.work_id, s.id, s.name, x.sequence FROM work_series x JOIN series s ON s.id = x.series_id
             WHERE x.work_id IN (SELECT value FROM json_each(?)) ORDER BY x.work_id, s.sort_name",
            &works
        ),
        related(
            "SELECT x.work_id, g.id, g.name, NULL FROM work_genres x JOIN genres g ON g.id = x.genre_id
             WHERE x.work_id IN (SELECT value FROM json_each(?)) ORDER BY x.work_id, g.name",
            &works
        ),
    )?;
    /// Id, name and what else is known, for each owner.
    type ByOwner = HashMap<String, Vec<(String, String, Option<String>)>>;
    let by_owner = |rows: Related| {
        let mut map: ByOwner = HashMap::new();
        for (owner, id, name, extra) in rows {
            map.entry(owner).or_default().push((id, name, extra));
        }
        map
    };
    let (authors, narrators, series, genres) =
        (by_owner(authors), by_owner(narrators), by_owner(series), by_owner(genres));
    let names = |map: &ByOwner, id: &str| -> Vec<String> {
        map.get(id).into_iter().flatten().map(|r| r.1.clone()).collect()
    };
    let mut items: HashMap<String, Item> = rows
        .into_iter()
        .map(|r| {
            let audio = r.kind == EditionKind::Audiobook;
            let item = Item {
                authors: authors
                    .get(&r.work_id)
                    .into_iter()
                    .flatten()
                    .map(|a| NamedRef { id: a.0.clone(), name: a.1.clone() })
                    .collect(),
                series: series
                    .get(&r.work_id)
                    .into_iter()
                    .flatten()
                    .map(|s| SeriesRef { id: s.0.clone(), name: s.1.clone(), sequence: s.2.clone() })
                    .collect(),
                narrators: names(&narrators, &r.id),
                genres: names(&genres, &r.work_id),
                duration_ms: r.duration_ms.unwrap_or(0),
                audio_files: if audio { r.file_count } else { 0 },
                chapter_count: r.chapter_count,
                ebook: r.ebook_file.zip(r.ebook_format),
                id: r.id,
                work_id: r.work_id,
                library_id: r.library_id,
                location_id: r.location_id,
                kind: r.kind,
                available: r.available,
                title: r.title,
                subtitle: r.subtitle,
                description: r.description,
                published_year: r.published_year,
                publisher: r.publisher,
                language: r.language,
                isbn: r.isbn,
                asin: r.asin,
                added_at: r.added_at,
                updated_at: r.updated_at,
                size: r.size,
                has_cover: r.has_cover,
            };
            (item.id.clone(), item)
        })
        .collect();
    Ok(ids.iter().filter_map(|id| items.remove(id)).collect())
}

pub async fn get(pool: &Pool, viewer: &Viewer, id: &str) -> Result<Item> {
    load(pool, viewer, &[id.to_owned()])
        .await?
        .pop()
        .ok_or_else(|| AppError::not_found("item_not_found", "That book does not exist."))
}

/// The files and chapters of an item the viewer was already allowed to load.
pub async fn contents(pool: &Pool, item: &Item) -> Result<ItemContents> {
    const FILE: &str = "SELECT f.id, f.path AS name, f.format, f.size, f.modified_ms, f.duration_ms,
            f.bitrate, f.codec, f.channels, f.created_at AS added_at, e.root_path
         FROM media_files f JOIN editions e ON e.id = f.edition_id WHERE ";
    #[derive(FromRow)]
    struct Found {
        #[sqlx(flatten)]
        file: ItemFile,
        root_path: String,
    }
    // Apps get a file's place inside its book, never where the book is on the server.
    let relative = |found: Found| {
        let mut file = found.file;
        let inside = file.name.strip_prefix(&found.root_path).and_then(|rest| rest.strip_prefix('/'));
        let name = match inside {
            Some(inside) => inside.to_owned(),
            None => file.name.rsplit('/').next().unwrap_or_default().to_owned(),
        };
        file.name = name;
        file
    };
    let audio = if item.kind == EditionKind::Audiobook {
        let mut query = Builder::new(FILE);
        query.push("f.edition_id = ").push_bind(item.id.clone()).push(" ORDER BY f.position");
        query.build_query_as::<Found>().fetch_all(pool).await?.into_iter().map(relative).collect()
    } else {
        vec![]
    };
    let ebook = match &item.ebook {
        Some((id, _)) => {
            let mut query = Builder::new(FILE);
            query.push("f.id = ").push_bind(id.clone());
            query.build_query_as::<Found>().fetch_optional(pool).await?.map(relative)
        }
        None => None,
    };
    let chapters = db::query_as(
        "SELECT edition_id, start_ms, end_ms, title FROM chapters WHERE edition_id = ? ORDER BY position",
    )
    .bind(&item.id)
    .fetch_all(pool)
    .await?;
    Ok(ItemContents { audio, chapters, ebook })
}

/// The cover shown for an item in a library the viewer can still see.
pub async fn cover_hash(pool: &Pool, viewer: &Viewer, id: &str) -> Result<String> {
    let mut query =
        Builder::new("SELECT w.cover_hash FROM works w JOIN editions e ON e.work_id = w.id WHERE e.id = ");
    query.push_bind(id.to_owned());
    push_scope(&mut query, viewer);
    query
        .build_query_scalar::<Option<String>>()
        .fetch_optional(pool)
        .await?
        .flatten()
        .ok_or_else(|| AppError::not_found("cover_not_found", "This book has no cover."))
}

/// Someone or something that groups works, as apps list them.
#[derive(Debug, Clone, FromRow)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub work_count: i64,
    /// When its first book was added.
    pub added_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Author,
    Narrator,
    Series,
    Genre,
}

/// Every author, narrator, series or genre in a library, by name. `id` picks out one,
/// across the libraries the viewer may see.
pub async fn groups(
    pool: &Pool,
    viewer: &Viewer,
    kind: GroupKind,
    library: Option<&str>,
    id: Option<&str>,
) -> Result<Vec<Group>> {
    let (from, sort) = match kind {
        GroupKind::Author => (
            "work_authors x JOIN people g ON g.id = x.person_id JOIN works w ON w.id = x.work_id",
            "g.sort_name",
        ),
        GroupKind::Narrator => (
            "edition_narrators x JOIN people g ON g.id = x.person_id JOIN editions e ON e.id = x.edition_id
             JOIN works w ON w.id = e.work_id",
            "g.sort_name",
        ),
        GroupKind::Series => (
            "work_series x JOIN series g ON g.id = x.series_id JOIN works w ON w.id = x.work_id",
            "g.sort_name",
        ),
        GroupKind::Genre => (
            "work_genres x JOIN genres g ON g.id = x.genre_id JOIN works w ON w.id = x.work_id",
            "g.name COLLATE NOCASE",
        ),
    };
    let mut query = Builder::new(
        "SELECT g.id, g.name, COUNT(DISTINCT w.id) AS work_count, MIN(w.created_at) AS added_at,
                MAX(w.updated_at) AS updated_at FROM ",
    );
    query.push(from).push(" WHERE 1 = 1");
    if let Some(library) = library {
        query.push(" AND w.library_id = ").push_bind(library.to_owned());
    }
    if let Some(id) = id {
        query.push(" AND g.id = ").push_bind(id.to_owned());
    }
    push_scope(&mut query, viewer);
    query.push(" GROUP BY g.id ORDER BY ").push(sort);
    Ok(query.build_query_as().fetch_all(pool).await?)
}

/// The languages of a library's editions.
pub async fn languages(pool: &Pool, viewer: &Viewer, library: &str) -> Result<Vec<String>> {
    let mut query = Builder::new(
        "SELECT DISTINCT e.language FROM editions e JOIN works w ON w.id = e.work_id
         WHERE e.language IS NOT NULL AND w.library_id = ",
    );
    query.push_bind(library.to_owned());
    push_scope(&mut query, viewer);
    query.push(" ORDER BY e.language");
    Ok(query.build_query_scalar().fetch_all(pool).await?)
}

#[derive(Debug, FromRow)]
pub struct LibraryTotals {
    pub items: i64,
    pub missing: i64,
    pub size: i64,
    pub duration_ms: i64,
    pub audio_files: i64,
}

pub async fn totals(pool: &Pool, viewer: &Viewer, library: &str) -> Result<LibraryTotals> {
    let mut query = Builder::new(
        "SELECT COUNT(*) AS items, CAST(COALESCE(SUM(CASE WHEN e.status = 'missing' THEN 1 ELSE 0 END), 0) AS BIGINT) AS missing,
                CAST(COALESCE(SUM(e.size), 0) AS BIGINT) AS size,
                CAST(COALESCE(SUM(e.duration_ms), 0) AS BIGINT) AS duration_ms,
                CAST(COALESCE(SUM(CASE WHEN e.kind = 'audiobook' THEN
                    (SELECT COUNT(*) FROM media_files f WHERE f.edition_id = e.id) END), 0) AS BIGINT) AS audio_files",
    );
    push_from(&mut query, false);
    push_filters(&mut query, viewer, &ItemQuery { library: Some(library), ..Default::default() }, None)?;
    Ok(query.build_query_as().fetch_one(pool).await?)
}

#[derive(Debug, FromRow)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
    pub last_scan_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Storage location ids, as a JSON list.
    #[sqlx(try_from = "db::Json<Vec<String>>")]
    pub locations: Vec<String>,
}

/// The libraries the viewer may see, by name.
pub async fn libraries(pool: &Pool, viewer: &Viewer) -> Result<Vec<LibraryInfo>> {
    let mut query = Builder::new(
        "SELECT l.id, l.name, l.last_scan_at, l.created_at, l.updated_at,
                (SELECT json_group_array(s.id) FROM storage_locations s WHERE s.library_id = l.id) AS locations
         FROM libraries l WHERE 1 = 1",
    );
    push_library_scope(&mut query, viewer, "l.id");
    query.push(" ORDER BY l.name");
    Ok(query.build_query_as().fetch_all(pool).await?)
}
