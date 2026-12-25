use axum::extract::State;
use axum::http::StatusCode;

use super::{Private, Shared};
use crate::audit;
use crate::auth::extract::Admin;
use crate::dashboard::{Report, report};
use crate::error::{ErrorBody, Result};

/// What the server is doing and how it is, measured now
///
/// For administrators, and closed to API keys: it names accounts and what they play on.
/// A value the system can't measure is null.
#[utoipa::path(get, path = "/dashboard", tag = "system", responses((status = 200, body = Report)))]
pub async fn get(State(app): State<Shared>, _: Admin) -> Result<Private<Report>> {
    report(&app).await.map(Private)
}

/// Replace the secret that streaming nodes' addresses are signed with
///
/// Every address in use stops working at once, and players ask for new ones. Also done on a
/// schedule by itself, and by a restart.
#[utoipa::path(post, path = "/dashboard/nodes/keys", tag = "system",
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn rotate_node_keys(State(app): State<Shared>, Admin(viewer): Admin) -> Result<StatusCode> {
    app.nodes.rotate()?;
    audit::record(&app.db, Some((&viewer.user_id, &viewer.username)), "nodes.keys_rotated", None, None).await;
    Ok(StatusCode::NO_CONTENT)
}
