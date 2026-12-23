use axum::extract::State;
use axum::http::StatusCode;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::error::{ErrorBody, Result};
use crate::progress::{self, Progress, ProgressReport};

/// Your position in a recording, or null if you have not started it
#[utoipa::path(get, path = "/editions/{id}/progress", tag = "progress", params(("id" = String, Path)),
    responses((status = 200, body = Option<Progress>), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Option<Progress>>> {
    progress::get(&app.db, &viewer, &id).await.map(Private)
}

/// Save your position. The answer is a newer position if the server already has one.
#[utoipa::path(put, path = "/editions/{id}/progress", tag = "progress", params(("id" = String, Path)),
    request_body = ProgressReport,
    responses((status = 200, body = Progress), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn report(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<ProgressReport>,
) -> Result<Private<Progress>> {
    let saved = progress::report(&app.db, &viewer, &id, body).await?;
    app.progress_changed(&viewer, &id, None);
    Ok(Private(saved))
}

/// Forget your position
#[utoipa::path(delete, path = "/editions/{id}/progress", tag = "progress", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn forget(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    progress::forget(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
