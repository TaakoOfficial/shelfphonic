use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::auth::api_keys::{ApiKey, NewKey};
use crate::auth::extract::ClientInfo;
use crate::error::{AppError, ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewApiKey {
    #[schema(min_length = 1, max_length = 100)]
    name: String,
    /// Refuse everything but reading.
    #[serde(default)]
    read_only: bool,
    /// Left out, the key lasts until it is revoked.
    #[schema(minimum = 1, maximum = 3650)]
    expires_in_days: Option<u32>,
    /// Your account password.
    current_password: String,
    /// The authenticator or recovery code, for accounts with two-step sign-in.
    code: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedApiKey {
    #[serde(flatten)]
    entry: ApiKey,
    /// Send it as `Authorization: Bearer <key>`. Shown only in this answer.
    key: String,
}

/// Your API keys
#[utoipa::path(get, path = "/auth/api-keys", tag = "session", responses((status = 200, body = [ApiKey])))]
pub async fn list_keys(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<ApiKey>>> {
    app.auth.api_keys(&viewer).await.map(Private)
}

/// Make a key for scripts
///
/// A key never does more than your account can, and can't change how anyone signs in.
#[utoipa::path(post, path = "/auth/api-keys", tag = "session", request_body = NewApiKey,
    responses((status = 200, body = CreatedApiKey), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn create_key(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<NewApiKey>,
) -> Result<Private<CreatedApiKey>> {
    let new = NewKey {
        name: &body.name,
        read_only: body.read_only,
        expires_in_days: body.expires_in_days,
        current_password: &body.current_password,
        code: body.code.as_deref(),
    };
    let (entry, key) = app.auth.create_api_key(&viewer, new, &client).await?;
    Ok(Private(CreatedApiKey { entry, key }))
}

/// Revoke one of your API keys
#[utoipa::path(delete, path = "/auth/api-keys/{id}", tag = "session", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn revoke_key(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if app.auth.revoke_api_key(&viewer, &id, &client).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("api_key_not_found", "That API key is already revoked."))
    }
}
