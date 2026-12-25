//! What the OPDS catalogue reads beyond the ordinary book lists. Only books with an ebook
//! in storage appear there, and as everywhere, only those the viewer may see.

use sqlx::{FromRow, SqlitePool};

use super::{Builder, FileLocation, WorkSummary, push_library_scope, push_scope};
use crate::auth::Viewer;
use crate::error::{AppError, Result};

/// An edition, as `e`, that a reading app can download.
pub(super) const READABLE: &str = "e.kind = 'ebook' AND e.status = 'present'";

#[derive(Debug, FromRow)]
pub struct Named {
    pub id: String,
    pub name: String,
    pub work_count: i64,
}

#[derive(Debug, Clone, Copy)]
pub enum Group {
    Author,
    Series,
}

impl Group {
    /// Table, its link to works, and the column of the link.
    fn tables(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Author => ("people", "work_authors", "person_id"),
            Self::Series => ("series", "work_series", "series_id"),
        }
    }
}

fn push_group(query: &mut Builder, viewer: &Viewer, group: Group, library: Option<&str>) {
    let (table, link, column) = group.tables();
    query
        .push(" FROM ")
        .push(table)
        .push(" g JOIN ")
        .push(link)
        .push(" x ON x.")
        .push(column)
        .push(" = g.id JOIN works w ON w.id = x.work_id WHERE EXISTS (SELECT 1 FROM editions e ")
        .push("WHERE e.work_id = w.id AND ")
        .push(READABLE)
        .push(")");
    push_scope(query, viewer);
    if let Some(library) = library {
        query.push(" AND w.library_id = ").push_bind(library.to_owned());
    }
}

/// One page of authors or series, and how many there are.
pub async fn groups(
    pool: &SqlitePool,
    viewer: &Viewer,
    group: Group,
    library: Option<&str>,
    page: i64,
    page_size: i64,
) -> Result<(Vec<Named>, i64)> {
    let mut count = Builder::new("SELECT COUNT(DISTINCT g.id)");
    push_group(&mut count, viewer, group, library);
    let total = count.build_query_scalar().fetch_one(pool).await?;
    let mut query = Builder::new("SELECT g.id, g.name, COUNT(*) AS work_count");
    push_group(&mut query, viewer, group, library);
    query.push(" GROUP BY g.id ORDER BY g.sort_name, g.id LIMIT ");
    query.push_bind(page_size).push(" OFFSET ").push_bind((page - 1) * page_size);
    Ok((query.build_query_as().fetch_all(pool).await?, total))
}

/// The name of an author or series that has something here for the viewer.
pub async fn group_name(pool: &SqlitePool, viewer: &Viewer, group: Group, id: &str) -> Result<String> {
    let mut query = Builder::new("SELECT g.name");
    push_group(&mut query, viewer, group, None);
    query.push(" AND g.id = ").push_bind(id.to_owned()).push(" LIMIT 1");
    query
        .build_query_scalar()
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found("not_found", "There is nothing to read there."))
}

/// The libraries the viewer may see, as ids and names.
pub async fn libraries(pool: &SqlitePool, viewer: &Viewer) -> Result<Vec<(String, String)>> {
    let mut query = Builder::new("SELECT l.id, l.name FROM libraries l WHERE 1 = 1");
    push_library_scope(&mut query, viewer, "l.id");
    query.push(" ORDER BY l.name, l.id");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

#[derive(Debug, FromRow)]
pub struct Work {
    pub id: String,
    pub description: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, FromRow)]
pub struct Download {
    pub work_id: String,
    pub file_id: String,
    pub format: String,
    pub size: i64,
    pub language: Option<String>,
    pub publisher: Option<String>,
    pub isbn: Option<String>,
}

/// What a catalogue entry says beyond a summary. `works` must already be the viewer's.
pub async fn details(
    pool: &SqlitePool,
    works: &[WorkSummary],
) -> Result<(Vec<Work>, Vec<Download>, Vec<(String, String)>)> {
    let ids: Vec<&str> = works.iter().map(|w| w.id.as_str()).collect();
    let ids = serde_json::to_string(&ids).map_err(AppError::internal)?;
    let rows = sqlx::query_as(
        "SELECT id, description, updated_at FROM works WHERE id IN (SELECT value FROM json_each(?))",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let mut query = Builder::new(
        "SELECT e.work_id, f.id AS file_id, f.format, f.size, e.language, e.publisher, e.isbn
         FROM editions e JOIN media_files f ON f.edition_id = e.id
         WHERE e.work_id IN (SELECT value FROM json_each(",
    );
    query.push_bind(ids.clone()).push(")) AND ").push(READABLE);
    query.push(" ORDER BY e.work_id, f.format, e.root_path, f.position");
    let downloads = query.build_query_as().fetch_all(pool).await?;
    let genres = sqlx::query_as(
        "SELECT x.work_id, g.name FROM work_genres x JOIN genres g ON g.id = x.genre_id
         WHERE x.work_id IN (SELECT value FROM json_each(?)) ORDER BY x.work_id, g.name",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok((rows, downloads, genres))
}

/// Where an ebook file is stored, if the viewer may see it. Audio is not offered here.
pub async fn ebook_location(pool: &SqlitePool, viewer: &Viewer, file_id: &str) -> Result<FileLocation> {
    let mut query = Builder::new(
        "SELECT l.id AS location_id, l.provider, l.path AS root, f.path, f.format
         FROM media_files f JOIN storage_locations l ON l.id = f.location_id
         JOIN editions e ON e.id = f.edition_id JOIN works w ON w.id = e.work_id
         WHERE e.kind = 'ebook' AND f.id = ",
    );
    query.push_bind(file_id.to_owned());
    push_scope(&mut query, viewer);
    query
        .build_query_as()
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::not_found("file_not_found", "That file does not exist."))
}
