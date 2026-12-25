//! Sources of free books, and adding from them.

use crate::db;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::libraries::check_path;
use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::content::{
    self, ContentProviderInfo, ContentResults, Destination, NewDownload, QueuedBook, SearchBy,
};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceChange {
    enabled: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DestinationChange {
    /// A folder on the server, or null for none.
    folder: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct SourceQuery {
    /// Sent to the source. Empty browses what it has.
    q: Option<String>,
    #[param(inline)]
    by: Option<SearchBy>,
    /// From 0.
    page: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct Queued {
    id: String,
}

/// Adding books makes the server fetch and keep things, so not everyone may.
fn adder(viewer: &Viewer) -> Result<()> {
    if viewer.can_add_books() { Ok(()) } else { Err(AppError::forbidden()) }
}

async fn record(app: &Shared, viewer: &Viewer, action: &str, target: &str, client: &ClientInfo) {
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, action, Some(target), Some(client)).await;
}

/// Sources of free books. Administrators also see those that are off.
#[utoipa::path(get, path = "/content/providers", tag = "content",
    responses((status = 200, body = [ContentProviderInfo]), (status = 403, body = ErrorBody)))]
pub async fn providers(
    State(app): State<Shared>,
    viewer: Viewer,
) -> Result<Private<Vec<ContentProviderInfo>>> {
    adder(&viewer)?;
    content::providers(&app.content, &app.db, !viewer.is_admin()).await.map(Private)
}

/// Turn a source on or off
#[utoipa::path(put, path = "/content/providers/{id}", tag = "content", params(("id" = String, Path)),
    request_body = SourceChange,
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn set_provider(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<SourceChange>,
) -> Result<StatusCode> {
    content::set_enabled(&app.content, &app.db, &id, body.enabled).await?;
    let action = if body.enabled { "content.source_enabled" } else { "content.source_disabled" };
    record(&app, &admin, action, &id, &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Search a source, or browse it
#[utoipa::path(get, path = "/content/providers/{id}/search", tag = "content",
    params(("id" = String, Path), SourceQuery),
    responses((status = 200, body = ContentResults), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 502, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn search(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<SourceQuery>,
) -> Result<Private<ContentResults>> {
    adder(&viewer)?;
    let provider = content::enabled_provider(&app.content, &app.db, &id).await?;
    let turn = app.content.turn(&viewer.user_id)?;
    // On its own task, so that giving up on the request neither frees the place while the
    // search is still waiting nor stops a catalogue partway.
    tokio::spawn(async move {
        let _turn = turn;
        let q = query.q.unwrap_or_default();
        content::search(provider.as_ref(), &q, query.by.unwrap_or_default(), query.page.unwrap_or(0)).await
    })
    .await
    .map_err(AppError::internal)?
    .map(Private)
}

/// Which folder each library takes added books into
#[utoipa::path(get, path = "/content/destinations", tag = "content",
    responses((status = 200, body = [Destination]), (status = 403, body = ErrorBody)))]
pub async fn destinations(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Destination>>> {
    adder(&viewer)?;
    content::destinations(&app, &viewer).await.map(Private)
}

/// Choose the folder a library takes added books into
#[utoipa::path(put, path = "/content/destinations/{library_id}", tag = "content",
    params(("library_id" = String, Path)), request_body = DestinationChange,
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn set_destination(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(library_id): Path<String>,
    Body(body): Body<DestinationChange>,
) -> Result<StatusCode> {
    let folder = match body.folder.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        Some(folder) => Some(check_path(&app, folder).await?),
        None => None,
    };
    if content::set_destination(&app, &library_id, folder).await? {
        // A folder new to the library may already hold books.
        app.jobs.enqueue_scan(&library_id, false, false, Some(&admin.user_id)).await?;
    }
    record(&app, &admin, "content.folder_changed", &library_id, &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Books being added, and what became of them
#[utoipa::path(get, path = "/content/downloads", tag = "content",
    responses((status = 200, body = [QueuedBook]), (status = 403, body = ErrorBody)))]
pub async fn downloads(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<QueuedBook>>> {
    adder(&viewer)?;
    content::list(&app, &viewer).await.map(Private)
}

/// Add a book to a library
#[utoipa::path(post, path = "/content/downloads", tag = "content", request_body = NewDownload,
    responses((status = 200, body = Queued), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 502, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<NewDownload>,
) -> Result<Private<Queued>> {
    adder(&viewer)?;
    let visible: bool = db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM libraries WHERE id = ?1
           AND (?2 OR id IN (SELECT library_id FROM user_libraries WHERE user_id = ?3)))",
    )
    .bind(&body.library_id)
    .bind(viewer.sees_all_libraries())
    .bind(&viewer.user_id)
    .fetch_one(&app.db.read)
    .await?;
    if !visible {
        return Err(AppError::not_found("library_not_found", "That library does not exist."));
    }
    // Said at once, rather than after the book has waited its turn.
    crate::instance::usage::check_room(&app, 0).await?;
    let target = format!("{} {}", body.provider, body.item_id);
    let turn = app.content.turn(&viewer.user_id)?;
    let (state, person) = (app.clone(), viewer.clone());
    let id = tokio::spawn(async move {
        let _turn = turn;
        content::queue(&state, &person, body).await
    })
    .await
    .map_err(AppError::internal)??;
    let target: String = target.chars().take(200).collect();
    record(&app, &viewer, "content.added", &target, &client).await;
    Ok(Private(Queued { id }))
}

/// Cancel a download, or take a finished one off the list. Added books stay.
#[utoipa::path(delete, path = "/content/downloads/{id}", tag = "content", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn dismiss(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    adder(&viewer)?;
    content::dismiss(&app, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
