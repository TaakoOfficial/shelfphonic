//! A person's own e-readers, and sending books to them by email.

use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::ereaders::{self, Ereader, Ereaders, Sending};
use crate::error::{ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewDevice {
    #[schema(min_length = 1, max_length = 60)]
    name: String,
    /// The address the device's service takes books at.
    #[schema(max_length = 254)]
    address: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SendBook {
    edition_id: String,
}

/// Your e-readers
#[utoipa::path(get, path = "/ereaders", tag = "ereaders", responses((status = 200, body = Ereaders)))]
pub async fn list(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Ereaders>> {
    ereaders::devices(&app, &viewer).await.map(Private)
}

/// Add an e-reader
#[utoipa::path(post, path = "/ereaders", tag = "ereaders", request_body = NewDevice,
    responses((status = 200, body = Ereader), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<NewDevice>,
) -> Result<Private<Ereader>> {
    ereaders::add_device(&app, &viewer, &body.name, &body.address).await.map(Private)
}

/// Remove an e-reader
#[utoipa::path(delete, path = "/ereaders/{id}", tag = "ereaders", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn remove(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    ereaders::remove_device(&app, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What you sent lately, and how it went
#[utoipa::path(get, path = "/ereaders/sends", tag = "ereaders",
    responses((status = 200, body = [Sending])))]
pub async fn history(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Sending>>> {
    ereaders::history(&app, &viewer).await.map(Private)
}

/// Send a book to one of your e-readers
///
/// The book is queued. `accepted` later means the mail server took it, which is all that is
/// known.
#[utoipa::path(post, path = "/ereaders/{id}/send", tag = "ereaders", params(("id" = String, Path)),
    request_body = SendBook,
    responses((status = 202, body = Sending), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 429, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn send(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<SendBook>,
) -> Result<(StatusCode, Private<Sending>)> {
    let sending = ereaders::send(&app, &viewer, &id, &body.edition_id).await?;
    Ok((StatusCode::ACCEPTED, Private(sending)))
}
