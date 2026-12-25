//! What anyone may know about this server before signing in, and what its administrators may
//! know about its limits. Nothing here changes anything: that is the management API's.

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use utoipa::ToSchema;

use super::{Private, Shared};
use crate::auth::extract::Admin;
use crate::error::{ErrorBody, Result};
use crate::instance::usage::{Usage, usage};
use crate::instance::{Branding, Limits};

#[derive(Serialize, ToSchema)]
pub struct PublicInstance {
    #[serde(flatten)]
    branding: Branding,
    /// Set when there is a logo of its own, and changes with it.
    logo_version: Option<String>,
    suspended: bool,
    suspension_message: Option<String>,
    /// True once nothing more of a book can be sent this month.
    transfer_exceeded: bool,
    /// True when audio may come from streaming nodes, so a player knows to ask this server
    /// itself when one fails.
    streaming_nodes: bool,
}

#[derive(Serialize, ToSchema)]
pub struct PlanReport {
    /// True when something outside the server manages it, or has set a limit.
    managed: bool,
    limits: Limits,
    usage: Usage,
}

/// How this server is named and coloured, and whether it is suspended
#[utoipa::path(get, path = "/instance", tag = "instance", security(()),
    responses((status = 200, body = PublicInstance)))]
pub async fn get(State(app): State<Shared>) -> Private<PublicInstance> {
    let settings = app.instance.settings();
    Private(PublicInstance {
        branding: settings.branding.clone(),
        logo_version: settings.logo_hash.clone(),
        suspended: settings.suspension.is_some(),
        suspension_message: settings.suspension.as_ref().and_then(|s| s.message.clone()),
        transfer_exceeded: app.instance.transfer_exceeded(),
        streaming_nodes: !app.nodes.origins().is_empty(),
    })
}

/// The logo that replaces Shelfphonic's
#[utoipa::path(get, path = "/instance/logo", tag = "instance", security(()),
    responses((status = 200, content_type = "image/png"), (status = 404, body = ErrorBody)))]
pub async fn logo(State(app): State<Shared>) -> Result<Response> {
    let png = app.instance.logo().await?;
    let headers = [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-cache")];
    Ok((headers, png).into_response())
}

/// The limits on this server and how much of them is in use
///
/// For administrators, who can't change them.
#[utoipa::path(get, path = "/dashboard/limits", tag = "instance",
    responses((status = 200, body = PlanReport)))]
pub async fn limits(State(app): State<Shared>, _: Admin) -> Result<Private<PlanReport>> {
    let limits = app.instance.settings().limits;
    Ok(Private(PlanReport {
        managed: app.config.management_token.is_some() || limits != Limits::default(),
        limits,
        usage: usage(&app).await?,
    }))
}
