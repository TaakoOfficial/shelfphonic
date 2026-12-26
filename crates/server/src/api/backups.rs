//! The WebDAV folder for backup copies, which only administrators manage and API keys can't
//! reach.

use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;
use utoipa::ToSchema;

use super::{Body, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::backups::destination::{self, BackupDestination, BackupFolderInput};
use crate::error::{ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct BackupTestResult {
    /// A file could be written there and removed again.
    ok: bool,
    error: Option<String>,
}

async fn record(app: &Shared, admin: &Viewer, action: &str, client: &ClientInfo) {
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, action, None, Some(client)).await;
}

/// Where backup copies are sent
#[utoipa::path(get, path = "/backup-destination", tag = "backups",
    responses((status = 200, body = BackupDestination), (status = 403, body = ErrorBody)))]
pub async fn get_destination(State(app): State<Shared>, _: Admin) -> Result<Private<BackupDestination>> {
    Ok(Private(destination::get(&app).await?))
}

/// Send backup copies to a WebDAV folder
#[utoipa::path(put, path = "/backup-destination", tag = "backups", request_body = BackupFolderInput,
    responses((status = 200, body = BackupDestination), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn save_destination(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<BackupFolderInput>,
) -> Result<Private<BackupDestination>> {
    let saved = destination::save(&app, body).await?;
    record(&app, &admin, "backup_destination.saved", &client).await;
    Ok(Private(saved))
}

/// Stop sending to the WebDAV folder
///
/// What is already there stays.
#[utoipa::path(delete, path = "/backup-destination", tag = "backups",
    responses((status = 204), (status = 403, body = ErrorBody)))]
pub async fn remove_destination(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
) -> Result<StatusCode> {
    destination::remove(&app).await?;
    record(&app, &admin, "backup_destination.removed", &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Try writing to the folder
#[utoipa::path(post, path = "/backup-destination/test", tag = "backups",
    responses((status = 200, body = BackupTestResult), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn test_destination(State(app): State<Shared>, _: Admin) -> Result<Private<BackupTestResult>> {
    let error = destination::test(&app).await?;
    Ok(Private(BackupTestResult { ok: error.is_none(), error }))
}
