use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::ListEvent;
use crate::auth::Viewer;
use crate::catalog::{self, WorkSummary};
use crate::error::{ErrorBody, Result};
use crate::lists::{self, Change, List, ListKind, NewList};

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct ListQuery {
    #[param(inline)]
    kind: Option<ListKind>,
    library: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateList {
    kind: ListKind,
    library_id: String,
    name: String,
    description: Option<String>,
    #[serde(default)]
    edition_ids: Vec<String>,
}

/// Fields left out stay as they are.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeList {
    name: Option<String>,
    /// Empty text removes it.
    description: Option<String>,
    /// Replaces the entries, which is also how they are reordered.
    edition_ids: Option<Vec<String>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddEditions {
    edition_ids: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ListEntry {
    edition_id: String,
    work: WorkSummary,
}

#[derive(Serialize, ToSchema)]
pub struct ListDetail {
    #[serde(flatten)]
    list: List,
    entries: Vec<ListEntry>,
}

async fn detail(app: &Shared, viewer: &Viewer, list: List) -> Result<Private<ListDetail>> {
    let entries = catalog::works_of_editions(&app.db.read, viewer, &list.edition_ids)
        .await?
        .into_iter()
        .map(|(edition_id, work)| ListEntry { edition_id, work })
        .collect();
    Ok(Private(ListDetail { list, entries }))
}

/// Collections and your playlists
#[utoipa::path(get, path = "/lists", tag = "lists", params(ListQuery), responses((status = 200, body = [List])))]
pub async fn all(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<ListQuery>,
) -> Result<Private<Vec<List>>> {
    lists::all(&app.db, &viewer, query.kind, query.library.as_deref(), None).await.map(Private)
}

/// Make a collection or a playlist
///
/// Collections need the permission to edit book details.
#[utoipa::path(post, path = "/lists", tag = "lists", request_body = CreateList,
    responses((status = 200, body = ListDetail), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<CreateList>,
) -> Result<Private<ListDetail>> {
    let new = NewList {
        kind: body.kind,
        library_id: body.library_id,
        name: body.name,
        description: body.description,
        edition_ids: body.edition_ids,
    };
    let list = lists::create(&app.db, &viewer, new).await?;
    app.list_changed(ListEvent::Added, &list);
    detail(&app, &viewer, list).await
}

/// One list with its books
#[utoipa::path(get, path = "/lists/{id}", tag = "lists", params(("id" = String, Path)),
    responses((status = 200, body = ListDetail), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<ListDetail>> {
    let list = lists::get(&app.db, &viewer, &id).await?;
    detail(&app, &viewer, list).await
}

/// Rename, describe or reorder a list
#[utoipa::path(patch, path = "/lists/{id}", tag = "lists", params(("id" = String, Path)), request_body = ChangeList,
    responses((status = 200, body = ListDetail), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<ChangeList>,
) -> Result<Private<ListDetail>> {
    let change = Change { name: body.name, description: body.description, edition_ids: body.edition_ids };
    let list = lists::change(&app.db, &viewer, &id, change).await?;
    app.list_changed(ListEvent::Updated, &list);
    detail(&app, &viewer, list).await
}

/// Delete a list. The books stay.
#[utoipa::path(delete, path = "/lists/{id}", tag = "lists", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn delete(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    let list = lists::delete(&app.db, &viewer, &id).await?;
    app.list_changed(ListEvent::Removed, &list);
    Ok(StatusCode::NO_CONTENT)
}

/// Add books to the end of a list
#[utoipa::path(post, path = "/lists/{id}/items", tag = "lists", params(("id" = String, Path)), request_body = AddEditions,
    responses((status = 200, body = ListDetail), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<AddEditions>,
) -> Result<Private<ListDetail>> {
    let (list, added) = lists::add(&app.db, &viewer, &id, &body.edition_ids).await?;
    if added > 0 {
        app.list_changed(ListEvent::Updated, &list);
    }
    detail(&app, &viewer, list).await
}

/// Take a book off a list
#[utoipa::path(delete, path = "/lists/{id}/items/{edition}", tag = "lists",
    params(("id" = String, Path), ("edition" = String, Path)),
    responses((status = 200, body = ListDetail), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, edition)): Path<(String, String)>,
) -> Result<Private<ListDetail>> {
    let list = lists::remove(&app.db, &viewer, &id, &[edition]).await?;
    app.list_changed(ListEvent::Updated, &list);
    detail(&app, &viewer, list).await
}
