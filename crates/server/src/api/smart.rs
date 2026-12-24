use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::catalog::rules::Rules;
use crate::catalog::{self, Order, WorkPage, WorkSort};
use crate::error::{ErrorBody, Result};
use crate::smart::{self, Change, New, Page, SmartCollection};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSmartCollection {
    library_id: String,
    name: String,
    description: Option<String>,
    /// For everyone with the library. Needs permission to edit book details.
    #[serde(default)]
    shared: bool,
    rules: Rules,
}

/// Fields left out stay as they are.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeSmartCollection {
    name: Option<String>,
    /// Empty text removes it.
    description: Option<String>,
    rules: Option<Rules>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewRules {
    library_id: String,
    rules: Rules,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    #[param(inline)]
    sort: Option<WorkSort>,
    #[param(inline)]
    order: Option<Order>,
    /// From 1.
    page: Option<i64>,
    /// 1 to 200. Defaults to 48.
    page_size: Option<i64>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct LibraryQuery {
    library: String,
}

/// Smart collections you can see
#[utoipa::path(get, path = "/smart-collections", tag = "smart-collections",
    responses((status = 200, body = [SmartCollection])))]
pub async fn all(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<SmartCollection>>> {
    smart::all(&app.db, &viewer, None).await.map(Private)
}

/// Save rules as a smart collection
#[utoipa::path(post, path = "/smart-collections", tag = "smart-collections", request_body = CreateSmartCollection,
    responses((status = 200, body = SmartCollection), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<CreateSmartCollection>,
) -> Result<Private<SmartCollection>> {
    let new = New {
        library_id: body.library_id,
        name: body.name,
        description: body.description,
        shared: body.shared,
        rules: body.rules,
    };
    smart::create(&app.db, &viewer, new).await.map(Private)
}

/// One smart collection and its rules
#[utoipa::path(get, path = "/smart-collections/{id}", tag = "smart-collections", params(("id" = String, Path)),
    responses((status = 200, body = SmartCollection), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<SmartCollection>> {
    smart::get(&app.db, &viewer, &id).await.map(Private)
}

/// Rename a smart collection or change its rules
#[utoipa::path(patch, path = "/smart-collections/{id}", tag = "smart-collections", params(("id" = String, Path)),
    request_body = ChangeSmartCollection,
    responses((status = 200, body = SmartCollection), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<ChangeSmartCollection>,
) -> Result<Private<SmartCollection>> {
    let change = Change { name: body.name, description: body.description, rules: body.rules };
    smart::change(&app.db, &viewer, &id, change).await.map(Private)
}

/// Delete a smart collection. The books stay.
#[utoipa::path(delete, path = "/smart-collections/{id}", tag = "smart-collections", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn delete(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    smart::delete(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The books that match now
#[utoipa::path(get, path = "/smart-collections/{id}/works", tag = "smart-collections",
    params(("id" = String, Path), PageQuery),
    responses((status = 200, body = WorkPage), (status = 404, body = ErrorBody)))]
pub async fn works(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Private<WorkPage>> {
    let found = smart::get(&app.db, &viewer, &id).await?;
    let page = Page { sort: query.sort, order: query.order, page: query.page, page_size: query.page_size };
    smart::matching(&app.db, &viewer, found.library_id, found.rules, page).await.map(Private)
}

/// Try rules before saving them
#[utoipa::path(post, path = "/smart-collections/preview", tag = "smart-collections", request_body = PreviewRules,
    responses((status = 200, body = WorkPage), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn preview(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<PreviewRules>,
) -> Result<Private<WorkPage>> {
    let page = Page { page_size: Some(12), ..Page::default() };
    smart::matching(&app.db, &viewer, body.library_id, body.rules, page).await.map(Private)
}

/// The languages a library's books are in, to suggest in rules
#[utoipa::path(get, path = "/languages", tag = "books", params(LibraryQuery),
    responses((status = 200, body = [String])))]
pub async fn languages(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<LibraryQuery>,
) -> Result<Private<Vec<String>>> {
    catalog::items::languages(&app.db.read, &viewer, &query.library).await.map(Private)
}
