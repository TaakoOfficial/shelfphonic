use axum::extract::State;
use axum::http::StatusCode;

use super::{Body, Path, Private, Shared};
use crate::auth::extract::{Admin, ClientInfo};
use crate::error::{ErrorBody, Result};
use crate::import::{self, ImportChoices, ImportReport};

/// Upload an Audiobookshelf backup and see what importing it would do
///
/// The body is the backup file itself. Nothing is imported yet. The backup is kept for an
/// hour, or until it is imported or discarded.
#[utoipa::path(post, path = "/imports/audiobookshelf", tag = "imports",
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 200, body = ImportReport), (status = 422, body = ErrorBody)))]
pub async fn upload(
    State(app): State<Shared>,
    _: Admin,
    // Taken raw, so the size limit for JSON does not apply.
    body: axum::body::Body,
) -> Result<Private<ImportReport>> {
    let id = import::receive(&app, body).await?;
    let report = import::run(&app, &id, &ImportChoices::default(), None).await;
    if report.is_err() {
        import::discard(&app, &id).await?;
    }
    report.map(Private)
}

/// See what other choices would do
#[utoipa::path(post, path = "/imports/audiobookshelf/{id}/preview", tag = "imports",
    params(("id" = String, Path)), request_body = ImportChoices,
    responses((status = 200, body = ImportReport), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn preview(
    State(app): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
    Body(choices): Body<ImportChoices>,
) -> Result<Private<ImportReport>> {
    import::run(&app, &id, &choices, None).await.map(Private)
}

/// Import
///
/// Everything is brought over, or nothing if something goes wrong. Importing the same
/// backup again adds nothing twice.
#[utoipa::path(post, path = "/imports/audiobookshelf/{id}/apply", tag = "imports",
    params(("id" = String, Path)), request_body = ImportChoices,
    responses((status = 200, body = ImportReport), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn apply(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(choices): Body<ImportChoices>,
) -> Result<Private<ImportReport>> {
    import::run(&app, &id, &choices, Some((&admin, &client))).await.map(Private)
}

/// Throw an uploaded backup away
#[utoipa::path(delete, path = "/imports/audiobookshelf/{id}", tag = "imports", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn discard(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<StatusCode> {
    import::discard(&app, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
