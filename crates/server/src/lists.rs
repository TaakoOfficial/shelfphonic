//! Collections, which everyone with the library sees and editors change, and playlists,
//! which only their owner sees. Entries are editions, in order.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::to_string;
use sqlx::{FromRow, QueryBuilder, SqliteConnection};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

const MAX_ITEMS: usize = 10_000;
const MAX_LISTS: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ListKind {
    Collection,
    Playlist,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct List {
    pub id: String,
    pub library_id: String,
    pub kind: ListKind,
    pub name: String,
    pub description: Option<String>,
    /// The account a playlist belongs to.
    #[serde(skip)]
    pub owner_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// In order.
    pub edition_ids: Vec<String>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    library_id: String,
    owner_id: Option<String>,
    name: String,
    description: Option<String>,
    created_at: i64,
    updated_at: i64,
}

pub struct NewList {
    pub kind: ListKind,
    pub library_id: String,
    pub name: String,
    pub description: Option<String>,
    pub edition_ids: Vec<String>,
}

/// Fields left out stay as they are.
#[derive(Default)]
pub struct Change {
    pub name: Option<String>,
    /// Empty text removes it.
    pub description: Option<String>,
    /// Replaces the entries, which is also how they are reordered.
    pub edition_ids: Option<Vec<String>>,
}

fn not_found() -> AppError {
    AppError::not_found("list_not_found", "That list does not exist.")
}

fn tidy_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(AppError::invalid("invalid_name", "Give it a name of up to 200 characters."));
    }
    Ok(name.to_owned())
}

fn tidy_description(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(2000).collect())
}

/// Collections and playlists the viewer may see, by name.
pub async fn all(
    db: &Db,
    viewer: &Viewer,
    kind: Option<ListKind>,
    library_id: Option<&str>,
    id: Option<&str>,
) -> Result<Vec<List>> {
    let mut query = QueryBuilder::new(
        "SELECT id, library_id, owner_id, name, description, created_at, updated_at FROM lists
         WHERE (owner_id IS NULL OR owner_id = ",
    );
    query.push_bind(viewer.user_id.clone()).push(")");
    match kind {
        Some(ListKind::Collection) => drop(query.push(" AND owner_id IS NULL")),
        Some(ListKind::Playlist) => drop(query.push(" AND owner_id IS NOT NULL")),
        None => {}
    }
    if let Some(library) = library_id {
        query.push(" AND library_id = ").push_bind(library.to_owned());
    }
    if let Some(id) = id {
        query.push(" AND id = ").push_bind(id.to_owned());
    }
    catalog::push_library_scope(&mut query, viewer, "library_id");
    query.push(" ORDER BY name COLLATE NOCASE, id");
    let rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;

    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    // Books the viewer may not see are not named, though the list may hold them.
    let mut query = QueryBuilder::new(
        "SELECT i.list_id, i.edition_id FROM list_items i
         JOIN editions e ON e.id = i.edition_id JOIN works w ON w.id = e.work_id
         WHERE i.list_id IN (SELECT value FROM json_each(",
    );
    query.push_bind(to_string(&ids).map_err(AppError::internal)?).push("))");
    catalog::push_scope(&mut query, viewer);
    query.push(" ORDER BY i.list_id, i.position");
    let entries: Vec<(String, String)> = query.build_query_as().fetch_all(&db.read).await?;
    let mut by_list: HashMap<String, Vec<String>> = HashMap::new();
    for (list, edition) in entries {
        by_list.entry(list).or_default().push(edition);
    }
    Ok(rows
        .into_iter()
        .map(|row| List {
            edition_ids: by_list.remove(&row.id).unwrap_or_default(),
            kind: if row.owner_id.is_some() { ListKind::Playlist } else { ListKind::Collection },
            id: row.id,
            library_id: row.library_id,
            owner_id: row.owner_id,
            name: row.name,
            description: row.description,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
        .collect())
}

pub async fn get(db: &Db, viewer: &Viewer, id: &str) -> Result<List> {
    all(db, viewer, None, None, Some(id)).await?.pop().ok_or_else(not_found)
}

/// A list the viewer may also change.
async fn editable(db: &Db, viewer: &Viewer, id: &str) -> Result<List> {
    let list = get(db, viewer, id).await?;
    may_change(viewer, list.kind)?;
    Ok(list)
}

fn may_change(viewer: &Viewer, kind: ListKind) -> Result<()> {
    // A playlist that can be seen belongs to the viewer.
    if kind == ListKind::Playlist || viewer.can_edit() { Ok(()) } else { Err(AppError::forbidden()) }
}

/// The editions to store for the ones asked for, without repeats. An ebook that belongs to
/// an audiobook stands for that audiobook, so that there is one entry per thing to play.
async fn entries(
    conn: &mut SqliteConnection,
    viewer: Option<&Viewer>,
    library_id: &str,
    wanted: &[String],
) -> Result<Vec<String>> {
    if wanted.len() > MAX_ITEMS {
        return Err(AppError::invalid("list_too_long", "A list holds at most 10,000 books."));
    }
    let mut query = QueryBuilder::new(
        "SELECT e.id, CASE WHEN e.kind = 'ebook' THEN COALESCE(
                    (SELECT a.id FROM editions a WHERE a.work_id = e.work_id AND a.kind = 'audiobook'
                     ORDER BY a.id LIMIT 1), e.id) ELSE e.id END
         FROM editions e JOIN works w ON w.id = e.work_id WHERE w.library_id = ",
    );
    query.push_bind(library_id.to_owned()).push(" AND e.id IN (SELECT value FROM json_each(");
    query.push_bind(to_string(wanted).map_err(AppError::internal)?).push("))");
    // Someone's own request can only name what they may see; an import has no viewer.
    if let Some(viewer) = viewer {
        catalog::push_scope(&mut query, viewer);
    }
    let found: Vec<(String, String)> = query.build_query_as().fetch_all(conn).await?;
    let found: HashMap<String, String> = found.into_iter().collect();
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(wanted.len());
    for id in wanted {
        let Some(entry) = found.get(id) else {
            return Err(AppError::invalid("edition_not_found", "One of those books is not in this library."));
        };
        if seen.insert(entry) {
            out.push(entry.clone());
        }
    }
    Ok(out)
}

/// Whether the list holds nothing at all.
pub async fn is_empty(db: &Db, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM list_items WHERE list_id = ?)")
        .bind(id)
        .fetch_one(&db.read)
        .await?)
}

/// Which of these editions the viewer may see.
async fn seen(conn: &mut SqliteConnection, viewer: &Viewer, editions: &[String]) -> Result<HashSet<String>> {
    let mut query = QueryBuilder::new(
        "SELECT e.id FROM editions e JOIN works w ON w.id = e.work_id WHERE e.id IN (SELECT value FROM json_each(",
    );
    query.push_bind(to_string(editions).map_err(AppError::internal)?).push("))");
    catalog::push_scope(&mut query, viewer);
    Ok(query.build_query_scalar().fetch_all(conn).await?.into_iter().collect())
}

/// Puts entries at the end. Ones already there stay where they are.
async fn append(conn: &mut SqliteConnection, list_id: &str, editions: &[String]) -> Result<u64> {
    let done = sqlx::query(
        "INSERT INTO list_items (list_id, edition_id, position)
         SELECT ?1, value, key + (SELECT COALESCE(MAX(position), 0) + 1 FROM list_items WHERE list_id = ?1)
         FROM json_each(?2) WHERE true
         ON CONFLICT DO NOTHING",
    )
    .bind(list_id)
    .bind(to_string(editions).map_err(AppError::internal)?)
    .execute(&mut *conn)
    .await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM list_items WHERE list_id = ?")
        .bind(list_id)
        .fetch_one(conn)
        .await?;
    if count > MAX_ITEMS as i64 {
        return Err(AppError::invalid("list_too_long", "A list holds at most 10,000 books."));
    }
    Ok(done.rows_affected())
}

async fn touch(conn: &mut SqliteConnection, id: &str) -> Result<()> {
    sqlx::query("UPDATE lists SET updated_at = ? WHERE id = ?").bind(now_ms()).bind(id).execute(conn).await?;
    Ok(())
}

pub async fn create(db: &Db, viewer: &Viewer, new: NewList) -> Result<List> {
    may_change(viewer, new.kind)?;
    let name = tidy_name(&new.name)?;
    let mut tx = db.write.begin().await?;
    let mut visible = QueryBuilder::new("SELECT COUNT(*) FROM libraries WHERE id = ");
    visible.push_bind(new.library_id.clone());
    catalog::push_library_scope(&mut visible, viewer, "id");
    if visible.build_query_scalar::<i64>().fetch_one(&mut *tx).await? == 0 {
        return Err(AppError::not_found("library_not_found", "That library does not exist."));
    }
    let owner = (new.kind == ListKind::Playlist).then_some(viewer.user_id.as_str());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lists WHERE library_id = ? AND owner_id IS ?")
        .bind(&new.library_id)
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_LISTS {
        return Err(AppError::invalid("too_many_lists", "There are already 1,000. Delete one first."));
    }
    let editions = entries(&mut tx, Some(viewer), &new.library_id, &new.edition_ids).await?;
    let id = new_id();
    sqlx::query(
        "INSERT INTO lists (id, library_id, owner_id, name, description, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
    )
    .bind(&id)
    .bind(&new.library_id)
    .bind(owner)
    .bind(name)
    .bind(tidy_description(new.description.as_deref()))
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    append(&mut tx, &id, &editions).await?;
    tx.commit().await?;
    get(db, viewer, &id).await
}

pub async fn change(db: &Db, viewer: &Viewer, id: &str, change: Change) -> Result<List> {
    let list = editable(db, viewer, id).await?;
    let name = change.name.as_deref().map(tidy_name).transpose()?;
    let mut tx = db.write.begin().await?;
    if let Some(name) = name {
        sqlx::query("UPDATE lists SET name = ? WHERE id = ?").bind(name).bind(id).execute(&mut *tx).await?;
    }
    if let Some(description) = change.description {
        sqlx::query("UPDATE lists SET description = ? WHERE id = ?")
            .bind(tidy_description(Some(&description)))
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(wanted) = change.edition_ids {
        let mut editions = entries(&mut tx, Some(viewer), &list.library_id, &wanted).await?;
        // Replacing what one can see must not throw away what one can't: it stays, at the end.
        let all: Vec<String> =
            sqlx::query_scalar("SELECT edition_id FROM list_items WHERE list_id = ? ORDER BY position")
                .bind(id)
                .fetch_all(&mut *tx)
                .await?;
        let seen = seen(&mut tx, viewer, &all).await?;
        editions.extend(all.into_iter().filter(|e| !seen.contains(e)));
        sqlx::query("DELETE FROM list_items WHERE list_id = ?").bind(id).execute(&mut *tx).await?;
        append(&mut tx, id, &editions).await?;
    }
    touch(&mut tx, id).await?;
    tx.commit().await?;
    get(db, viewer, id).await
}

/// Adds to the end. Returns the list and how many were not there before.
pub async fn add(db: &Db, viewer: &Viewer, id: &str, wanted: &[String]) -> Result<(List, u64)> {
    let list = editable(db, viewer, id).await?;
    let mut tx = db.write.begin().await?;
    let editions = entries(&mut tx, Some(viewer), &list.library_id, wanted).await?;
    let added = append(&mut tx, id, &editions).await?;
    if added > 0 {
        touch(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok((get(db, viewer, id).await?, added))
}

pub async fn remove(db: &Db, viewer: &Viewer, id: &str, editions: &[String]) -> Result<List> {
    editable(db, viewer, id).await?;
    let mut tx = db.write.begin().await?;
    let editions: Vec<String> = seen(&mut tx, viewer, editions).await?.into_iter().collect();
    let done = sqlx::query(
        "DELETE FROM list_items WHERE list_id = ? AND edition_id IN (SELECT value FROM json_each(?))",
    )
    .bind(id)
    .bind(to_string(&editions).map_err(AppError::internal)?)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() > 0 {
        touch(&mut tx, id).await?;
    }
    tx.commit().await?;
    get(db, viewer, id).await
}

/// Returns the list as it was.
pub async fn delete(db: &Db, viewer: &Viewer, id: &str) -> Result<List> {
    let list = editable(db, viewer, id).await?;
    sqlx::query("DELETE FROM lists WHERE id = ?").bind(id).execute(&db.write).await?;
    Ok(list)
}

/// A list from another server.
pub struct Brought<'a> {
    /// The same every time the same list is brought over.
    pub id: &'a str,
    pub owner_id: Option<&'a str>,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub created_at: i64,
    /// In order. They go into the library that holds most of them.
    pub edition_ids: Vec<&'a str>,
}

/// Stores a list from another server, or adds what is missing to the one made last time.
/// Returns whether anything changed; None if none of its books are here.
pub async fn bring(conn: &mut SqliteConnection, list: &Brought<'_>) -> Result<Option<bool>> {
    let libraries: Vec<(String, String)> = sqlx::query_as(
        "SELECT e.id, w.library_id FROM editions e JOIN works w ON w.id = e.work_id
         WHERE e.id IN (SELECT value FROM json_each(?))",
    )
    .bind(to_string(&list.edition_ids).map_err(AppError::internal)?)
    .fetch_all(&mut *conn)
    .await?;
    let libraries: HashMap<String, String> = libraries.into_iter().collect();
    let existing: Option<String> = sqlx::query_scalar("SELECT library_id FROM lists WHERE id = ?")
        .bind(list.id)
        .fetch_optional(&mut *conn)
        .await?;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for library in list.edition_ids.iter().filter_map(|id| libraries.get(*id)) {
        *counts.entry(library).or_default() += 1;
    }
    let most = counts.into_iter().max_by_key(|(library, books)| (*books, std::cmp::Reverse(*library)));
    let Some(library) = existing.clone().or_else(|| most.map(|(library, _)| library.to_owned())) else {
        return Ok(None);
    };
    let wanted: Vec<String> = list
        .edition_ids
        .iter()
        .filter(|id| libraries.get(**id) == Some(&library))
        .take(MAX_ITEMS)
        .map(|id| (*id).to_owned())
        .collect();
    if wanted.is_empty() {
        return Ok(None);
    }
    let editions = entries(conn, None, &library, &wanted).await?;
    let new = existing.is_none();
    if new {
        let name: String = list.name.trim().chars().take(200).collect();
        sqlx::query(
            "INSERT INTO lists (id, library_id, owner_id, name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        )
        .bind(list.id)
        .bind(&library)
        .bind(list.owner_id)
        .bind(if name.is_empty() { "Untitled".to_owned() } else { name })
        .bind(tidy_description(list.description))
        .bind(list.created_at)
        .execute(&mut *conn)
        .await?;
    }
    let added = append(conn, list.id, &editions).await?;
    Ok(Some(new || added > 0))
}
