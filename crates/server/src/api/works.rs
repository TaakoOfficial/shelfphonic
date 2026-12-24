use axum::extract::State;
use serde::Deserialize;
use utoipa::ToSchema;

use super::{Body, Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::catalog::edit::{self, EditionPatch, WorkPatch};
use crate::catalog::{self, PersonSummary, SeriesSummary, WorkDetail, WorkPage, WorkQuery};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeRequest {
    /// Books whose editions move into this one.
    work_ids: Vec<String>,
}

pub(super) fn require_editor(viewer: &Viewer) -> Result<()> {
    if viewer.can_edit() { Ok(()) } else { Err(AppError::forbidden()) }
}

/// Browse and search books
#[utoipa::path(get, path = "/works", tag = "books", params(WorkQuery),
    responses((status = 200, body = WorkPage), (status = 422, body = ErrorBody)))]
pub async fn list(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<WorkQuery>,
) -> Result<Private<WorkPage>> {
    catalog::list_works(&app.db.read, &viewer, &query).await.map(Private)
}

/// One book with its editions, files and chapters
#[utoipa::path(get, path = "/works/{id}", tag = "books", params(("id" = String, Path)),
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<WorkDetail>> {
    catalog::get_work(&app.db.read, &viewer, &id).await.map(Private)
}

/// Correct a book's details. Edited fields are protected from later scans.
#[utoipa::path(patch, path = "/works/{id}", tag = "books", params(("id" = String, Path)), request_body = WorkPatch,
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<WorkPatch>,
) -> Result<Private<WorkDetail>> {
    require_editor(&viewer)?;
    edit::edit_work(&app.db, &viewer, &id, body).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await.map(Private)
}

/// Move the editions of other books into this one
#[utoipa::path(post, path = "/works/{id}/merge", tag = "books", params(("id" = String, Path)),
    request_body = MergeRequest,
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn merge(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<MergeRequest>,
) -> Result<Private<WorkDetail>> {
    require_editor(&viewer)?;
    edit::merge(&app.db, &viewer, &id, &body.work_ids).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await.map(Private)
}

/// Correct an edition's details. Returns the whole book.
#[utoipa::path(patch, path = "/editions/{id}", tag = "books", params(("id" = String, Path)),
    request_body = EditionPatch,
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn update_edition(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<EditionPatch>,
) -> Result<Private<WorkDetail>> {
    require_editor(&viewer)?;
    let work = edit::edit_edition(&app.db, &viewer, &id, body).await?;
    catalog::get_work(&app.db.read, &viewer, &work).await.map(Private)
}

/// Turn an edition into a book of its own. Returns the new book.
#[utoipa::path(post, path = "/editions/{id}/split", tag = "books", params(("id" = String, Path)),
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn split_edition(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<WorkDetail>> {
    require_editor(&viewer)?;
    let work = edit::split(&app.db, &viewer, &id).await?;
    catalog::get_work(&app.db.read, &viewer, &work).await.map(Private)
}

/// Authors with at least one book you can see
#[utoipa::path(get, path = "/authors", tag = "books", responses((status = 200, body = [PersonSummary])))]
pub async fn authors(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<PersonSummary>>> {
    catalog::list_authors(&app.db.read, &viewer).await.map(Private)
}

/// Narrators with at least one book you can see
#[utoipa::path(get, path = "/narrators", tag = "books", responses((status = 200, body = [PersonSummary])))]
pub async fn narrators(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<PersonSummary>>> {
    catalog::list_narrators(&app.db.read, &viewer).await.map(Private)
}

/// Series with at least one book you can see
#[utoipa::path(get, path = "/series", tag = "books", responses((status = 200, body = [SeriesSummary])))]
pub async fn series(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<SeriesSummary>>> {
    catalog::list_series(&app.db.read, &viewer).await.map(Private)
}

/// Genres with at least one book you can see
#[utoipa::path(get, path = "/genres", tag = "books", responses((status = 200, body = [PersonSummary])))]
pub async fn genres(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<PersonSummary>>> {
    catalog::list_genres(&app.db.read, &viewer).await.map(Private)
}
