use axum::extract::State;

use super::{Body, Private, Shared};
use crate::auth::Viewer;
use crate::error::{ErrorBody, Result};
use crate::goals::{self, Goals};

/// Your reading and listening goals
#[utoipa::path(get, path = "/goals", tag = "goals", responses((status = 200, body = Goals)))]
pub async fn get(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Goals>> {
    goals::get(&app.db, &viewer).await.map(Private)
}

/// Set or remove your goals
///
/// Both are replaced: one left out or null is removed.
#[utoipa::path(put, path = "/goals", tag = "goals", request_body = Goals,
    responses((status = 200, body = Goals), (status = 422, body = ErrorBody)))]
pub async fn set(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<Goals>,
) -> Result<Private<Goals>> {
    goals::set(&app.db, &viewer, body).await.map(Private)
}
