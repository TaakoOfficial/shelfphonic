//! Collections and playlists as the apps know them. Both answer with the whole list after
//! a change.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Value, json};

use super::browse::{Listing, visible};
use super::{DONE, Reply, Shared, shape, smart};
use crate::ListEvent;
use crate::auth::Viewer;
use crate::catalog::items;
use crate::error::{AppError, Result};
use crate::lists::{self, Change, List, ListKind, NewList};

/// The lists with their books in full, which is what these apps are sent.
pub(super) async fn shaped(app: &Shared, viewer: &Viewer, lists: &[List]) -> Result<Vec<Value>> {
    let wanted: Vec<String> = lists.iter().flat_map(|l| l.edition_ids.iter().cloned()).collect();
    let mut books = std::collections::HashMap::new();
    for item in items::load(&app.db.read, viewer, &wanted).await? {
        let full = shape::full(&item, &items::contents(&app.db.read, &item).await?);
        books.insert(item.id.clone(), full);
    }
    Ok(lists
        .iter()
        .map(|list| {
            let entries = list.edition_ids.iter().filter_map(|id| Some((id, books.get(id)?)));
            let mut value = json!({
                "id": list.id,
                "libraryId": list.library_id,
                "name": list.name,
                "description": list.description,
                "lastUpdate": list.updated_at,
                "createdAt": list.created_at,
            });
            if list.kind == ListKind::Playlist {
                value["userId"] = json!(list.owner_id);
                value["items"] =
                    entries.map(|(id, book)| json!({ "libraryItemId": id, "libraryItem": book })).collect();
            } else {
                value["books"] = entries.map(|(_, book)| book.clone()).collect();
            }
            value
        })
        .collect())
}

async fn one(app: &Shared, viewer: &Viewer, list: List) -> Reply {
    Ok(Json(shaped(app, viewer, &[list]).await?.pop().unwrap_or_default()))
}

/// A list of the expected kind, so one kind's address can't change the other.
async fn of_kind(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str) -> Result<List> {
    if kind == ListKind::Collection {
        smart::refuse_change(app, viewer, id).await?;
    }
    let list = lists::get(&app.db, viewer, id).await?;
    if list.kind == kind { Ok(list) } else { Err(AppError::not_found("list_not_found", "Not found")) }
}

async fn in_library(app: &Shared, viewer: &Viewer, kind: ListKind, library: &str, query: Listing) -> Reply {
    visible(app, viewer, library).await?;
    let all = lists::all(&app.db, viewer, Some(kind), Some(library), None).await?;
    let smart = match kind {
        ListKind::Collection => smart::collections(app, viewer, Some(library)).await?,
        ListKind::Playlist => vec![],
    };
    // One page over both: the lists first, then the smart collections.
    let total = all.len() + smart.len();
    let places = query.page_of(&(0..total).collect::<Vec<_>>());
    let wanted: Vec<List> = places.iter().filter_map(|&at| all.get(at).cloned()).collect();
    let mut results = shaped(app, viewer, &wanted).await?;
    results.extend(places.iter().filter_map(|&at| smart.get(at.checked_sub(all.len())?).cloned()));
    Ok(Json(query.answer(results, total as i64)))
}

pub async fn library_collections(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    in_library(&app, &viewer, ListKind::Collection, &id, query).await
}

pub async fn library_playlists(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<Listing>,
) -> Reply {
    in_library(&app, &viewer, ListKind::Playlist, &id, query).await
}

pub async fn collections(State(app): State<Shared>, viewer: Viewer) -> Reply {
    let all = lists::all(&app.db, &viewer, Some(ListKind::Collection), None, None).await?;
    let mut out = shaped(&app, &viewer, &all).await?;
    out.extend(smart::collections(&app, &viewer, None).await?);
    Ok(Json(json!({ "collections": out })))
}

pub async fn playlists(State(app): State<Shared>, viewer: Viewer) -> Reply {
    let all = lists::all(&app.db, &viewer, Some(ListKind::Playlist), None, None).await?;
    Ok(Json(json!({ "playlists": shaped(&app, &viewer, &all).await? })))
}

pub async fn collection(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    if let Some(found) = smart::collection(&app, &viewer, &id).await? {
        return Ok(Json(found));
    }
    let list = of_kind(&app, &viewer, ListKind::Collection, &id).await?;
    one(&app, &viewer, list).await
}

pub async fn playlist(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    let list = of_kind(&app, &viewer, ListKind::Playlist, &id).await?;
    one(&app, &viewer, list).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    library_item_id: String,
}

fn ids(entries: Vec<Entry>) -> Vec<String> {
    entries.into_iter().map(|e| e.library_item_id).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Create {
    library_id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    /// Of a collection.
    books: Option<Vec<String>>,
    /// Of a playlist.
    items: Option<Vec<Entry>>,
}

async fn create(app: &Shared, viewer: &Viewer, kind: ListKind, body: Create) -> Reply {
    let invalid = || AppError::invalid("invalid_list", "Invalid data");
    let edition_ids = match kind {
        // A collection is made around at least one book.
        ListKind::Collection => body.books.filter(|b| !b.is_empty()).ok_or_else(invalid)?,
        ListKind::Playlist => ids(body.items.unwrap_or_default()),
    };
    let new = NewList {
        kind,
        library_id: body.library_id.ok_or_else(invalid)?,
        name: body.name.ok_or_else(invalid)?,
        description: body.description,
        edition_ids,
    };
    let list = lists::create(&app.db, viewer, new).await?;
    app.list_changed(ListEvent::Added, &list);
    one(app, viewer, list).await
}

pub async fn create_collection(State(app): State<Shared>, viewer: Viewer, Json(body): Json<Create>) -> Reply {
    create(&app, &viewer, ListKind::Collection, body).await
}

pub async fn create_playlist(State(app): State<Shared>, viewer: Viewer, Json(body): Json<Create>) -> Reply {
    create(&app, &viewer, ListKind::Playlist, body).await
}

#[derive(Deserialize)]
pub struct Patch {
    name: Option<String>,
    description: Option<String>,
    books: Option<Vec<String>>,
    items: Option<Vec<Entry>>,
}

async fn update(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str, body: Patch) -> Reply {
    of_kind(app, viewer, kind, id).await?;
    let change = Change {
        name: body.name,
        description: body.description,
        edition_ids: match kind {
            ListKind::Collection => body.books,
            ListKind::Playlist => body.items.map(ids),
        },
    };
    let list = lists::change(&app.db, viewer, id, change).await?;
    app.list_changed(ListEvent::Updated, &list);
    one(app, viewer, list).await
}

pub async fn update_collection(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Patch>,
) -> Reply {
    update(&app, &viewer, ListKind::Collection, &id, body).await
}

pub async fn update_playlist(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Patch>,
) -> Reply {
    update(&app, &viewer, ListKind::Playlist, &id, body).await
}

async fn delete(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str) -> Reply<&'static str> {
    of_kind(app, viewer, kind, id).await?;
    let list = lists::delete(&app.db, viewer, id).await?;
    app.list_changed(ListEvent::Removed, &list);
    Ok(DONE)
}

pub async fn delete_collection(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Reply<&'static str> {
    delete(&app, &viewer, ListKind::Collection, &id).await
}

pub async fn delete_playlist(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Reply<&'static str> {
    delete(&app, &viewer, ListKind::Playlist, &id).await
}

async fn add_one(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str, edition: String) -> Reply {
    of_kind(app, viewer, kind, id).await?;
    let (list, added) = lists::add(&app.db, viewer, id, &[edition]).await?;
    if added == 0 {
        return Err(AppError::invalid("already_in_list", "Already in the list").into());
    }
    app.list_changed(ListEvent::Updated, &list);
    one(app, viewer, list).await
}

#[derive(Deserialize)]
pub struct Book {
    id: String,
}

pub async fn add_book(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Book>,
) -> Reply {
    add_one(&app, &viewer, ListKind::Collection, &id, body.id).await
}

pub async fn add_item(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Entry>,
) -> Reply {
    add_one(&app, &viewer, ListKind::Playlist, &id, body.library_item_id).await
}

#[derive(Deserialize)]
pub struct Batch {
    books: Option<Vec<String>>,
    items: Option<Vec<Entry>>,
}

impl Batch {
    fn ids(self) -> Vec<String> {
        self.books.unwrap_or_else(|| ids(self.items.unwrap_or_default()))
    }
}

/// An app expects a playlist to be gone once its last book is taken off.
async fn take_off(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str, editions: &[String]) -> Reply {
    of_kind(app, viewer, kind, id).await?;
    let list = lists::remove(&app.db, viewer, id, editions).await?;
    // Not one that only looks empty: it may hold books this person can't see now.
    if kind == ListKind::Playlist && list.edition_ids.is_empty() && lists::is_empty(&app.db, id).await? {
        lists::delete(&app.db, viewer, id).await?;
        app.list_changed(ListEvent::Removed, &list);
    } else {
        app.list_changed(ListEvent::Updated, &list);
    }
    one(app, viewer, list).await
}

pub async fn remove_book(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, book)): Path<(String, String)>,
) -> Reply {
    take_off(&app, &viewer, ListKind::Collection, &id, &[book]).await
}

pub async fn remove_item(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, item)): Path<(String, String)>,
) -> Reply {
    take_off(&app, &viewer, ListKind::Playlist, &id, &[item]).await
}

async fn batch_add(app: &Shared, viewer: &Viewer, kind: ListKind, id: &str, body: Batch) -> Reply {
    of_kind(app, viewer, kind, id).await?;
    let (list, added) = lists::add(&app.db, viewer, id, &body.ids()).await?;
    if added > 0 {
        app.list_changed(ListEvent::Updated, &list);
    }
    one(app, viewer, list).await
}

pub async fn add_books(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Batch>,
) -> Reply {
    batch_add(&app, &viewer, ListKind::Collection, &id, body).await
}

pub async fn add_items(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Batch>,
) -> Reply {
    batch_add(&app, &viewer, ListKind::Playlist, &id, body).await
}

pub async fn remove_books(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Batch>,
) -> Reply {
    take_off(&app, &viewer, ListKind::Collection, &id, &body.ids()).await
}

pub async fn remove_items(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<Batch>,
) -> Reply {
    take_off(&app, &viewer, ListKind::Playlist, &id, &body.ids()).await
}

/// A playlist of one's own with the books of a collection.
pub async fn from_collection(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    let collection = of_kind(&app, &viewer, ListKind::Collection, &id).await?;
    let new = NewList {
        kind: ListKind::Playlist,
        library_id: collection.library_id,
        name: collection.name,
        description: collection.description,
        edition_ids: collection.edition_ids,
    };
    let list = lists::create(&app.db, &viewer, new).await?;
    app.list_changed(ListEvent::Added, &list);
    one(&app, &viewer, list).await
}
