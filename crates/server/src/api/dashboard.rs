use axum::extract::State;

use super::{Private, Shared};
use crate::auth::extract::Admin;
use crate::dashboard::{Report, report};
use crate::error::Result;

/// What the server is doing and how it is, measured now
///
/// For administrators, and closed to API keys: it names accounts and what they play on.
/// A value the system can't measure is null.
#[utoipa::path(get, path = "/dashboard", tag = "system", responses((status = 200, body = Report)))]
pub async fn get(State(app): State<Shared>, _: Admin) -> Result<Private<Report>> {
    report(&app).await.map(Private)
}
