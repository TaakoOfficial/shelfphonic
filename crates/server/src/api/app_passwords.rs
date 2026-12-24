use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::auth::app_passwords::{AppPassword, AppPasswordPurpose};
use crate::auth::extract::ClientInfo;
use crate::error::{AppError, ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewAppPassword {
    #[schema(min_length = 1, max_length = 100)]
    name: String,
    /// What it opens. The catalogue if left out.
    #[serde(default)]
    purpose: AppPasswordPurpose,
    /// Your account password.
    current_password: String,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedAppPassword {
    #[serde(flatten)]
    entry: AppPassword,
    /// Shown only in this answer.
    password: String,
}

/// Your app passwords
#[utoipa::path(get, path = "/auth/app-passwords", tag = "session", responses((status = 200, body = [AppPassword])))]
pub async fn list(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<AppPassword>>> {
    app.auth.app_passwords(&viewer).await.map(Private)
}

/// Make a password for a reading app
#[utoipa::path(post, path = "/auth/app-passwords", tag = "session", request_body = NewAppPassword,
    responses((status = 200, body = CreatedAppPassword), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody),
              (status = 429, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<NewAppPassword>,
) -> Result<Private<CreatedAppPassword>> {
    let (entry, password) = app
        .auth
        .create_app_password(&viewer, &body.name, body.purpose, &body.current_password, &client)
        .await?;
    // Books are identified for KOReader only once somebody can ask about them.
    if entry.purpose == AppPasswordPurpose::Koreader {
        app.koreader.waiting.notify_one();
    }
    Ok(Private(CreatedAppPassword { entry, password }))
}

/// Revoke one of your app passwords
#[utoipa::path(delete, path = "/auth/app-passwords/{id}", tag = "session", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn revoke(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if app.auth.revoke_app_password(&viewer, &id, &client).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("app_password_not_found", "That app password is already revoked."))
    }
}
