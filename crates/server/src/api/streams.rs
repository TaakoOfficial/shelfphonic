use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;

use super::{Body, Path, Shared};
use crate::auth::Viewer;
use crate::catalog;
use crate::error::{ErrorBody, Result};
use crate::podcasts;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Playing {
    /// False while paused, so that the place may be taken by something else.
    playing: bool,
}

/// Say what you are playing, for accounts limited in how much they play at once.
///
/// `id` is an edition or a podcast episode. Send it when playing starts, about every half
/// minute while it goes on, and when it pauses.
#[utoipa::path(put, path = "/streams/{id}", tag = "listening", params(("id" = String, Path)),
    request_body = Playing,
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn playing(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<Playing>,
) -> Result<StatusCode> {
    if !body.playing {
        app.streams.pause(&viewer, &id);
    } else {
        // Only something that exists, and that they may see, takes a place.
        if catalog::edition_length(&app.db.read, &viewer, &id).await.is_err() {
            podcasts::episode(&app.db, &viewer, &id).await?;
        }
        app.streams.claim(&viewer, &id)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Say that you have stopped playing something.
#[utoipa::path(delete, path = "/streams/{id}", tag = "listening", params(("id" = String, Path)),
    responses((status = 204)))]
pub async fn stopped(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> StatusCode {
    app.streams.release(&viewer, &id);
    StatusCode::NO_CONTENT
}
