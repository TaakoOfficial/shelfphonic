use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::session::{SessionResponse, TokenDelivery, respond};
use super::{Body, Path, Private, Shared};
use crate::auth::extract::{Admin, ClientInfo};
use crate::auth::passkeys::PasskeyInfo;
use crate::auth::{SignInMethod, Viewer};
use crate::error::{AppError, ErrorBody, Result};

/// The password, and a code where the account has two-step sign-in. An account without a
/// password sends an empty one, and must have signed in within the last ten minutes.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInProof {
    pub password: String,
    pub code: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PasskeyChallenge {
    /// Send back with the answer. Works once, for ten minutes.
    ceremony: String,
    /// The WebAuthn options for `navigator.credentials`, with binary values as base64url.
    #[schema(value_type = Object)]
    options: serde_json::Value,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPasskey {
    ceremony: String,
    name: String,
    /// The browser's `PublicKeyCredential`, with binary values as base64url.
    #[schema(value_type = Object)]
    credential: serde_json::Value,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasskeyName {
    name: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasskeyAnswer {
    ceremony: String,
    /// The browser's `PublicKeyCredential`, with binary values as base64url.
    #[schema(value_type = Object)]
    credential: serde_json::Value,
    #[serde(default)]
    token_delivery: TokenDelivery,
}

fn read<T: serde::de::DeserializeOwned>(credential: serde_json::Value) -> Result<T> {
    serde_json::from_value(credential)
        .map_err(|_| AppError::invalid("passkey_invalid", "That isn't an answer from a passkey."))
}

/// Start adding a passkey
#[utoipa::path(post, path = "/auth/passkeys/start", tag = "passkeys", request_body = SignInProof,
    responses((status = 200, body = PasskeyChallenge), (status = 409, body = ErrorBody),
        (status = 422, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<SignInProof>,
) -> Result<Private<PasskeyChallenge>> {
    let (ceremony, options) =
        app.auth.begin_passkey(&viewer, &body.password, body.code.as_deref(), &client).await?;
    Ok(Private(PasskeyChallenge { ceremony, options }))
}

/// Add the passkey the browser made
#[utoipa::path(post, path = "/auth/passkeys", tag = "passkeys", request_body = NewPasskey,
    responses((status = 200, body = PasskeyInfo), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<NewPasskey>,
) -> Result<Private<PasskeyInfo>> {
    let credential = read(body.credential)?;
    app.auth.finish_passkey(&viewer, &body.ceremony, &body.name, &credential, &client).await.map(Private)
}

/// Rename a passkey
#[utoipa::path(patch, path = "/auth/passkeys/{id}", tag = "passkeys", params(("id" = String, Path)),
    request_body = PasskeyName,
    responses((status = 204), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn rename(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<PasskeyName>,
) -> Result<StatusCode> {
    app.auth.rename_passkey(&viewer, &id, &body.name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove a passkey
#[utoipa::path(delete, path = "/auth/passkeys/{id}", tag = "passkeys", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    app.auth.remove_passkey(&viewer, &id, &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Start signing in with a passkey
#[utoipa::path(post, path = "/auth/passkey-sign-in/start", tag = "passkeys", security(()),
    responses((status = 200, body = PasskeyChallenge), (status = 409, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn sign_in_start(
    State(app): State<Shared>,
    client: ClientInfo,
) -> Result<Private<PasskeyChallenge>> {
    let (ceremony, options) = app.auth.begin_passkey_sign_in(&client)?;
    Ok(Private(PasskeyChallenge { ceremony, options }))
}

/// Sign in with a passkey
#[utoipa::path(post, path = "/auth/passkey-sign-in/finish", tag = "passkeys", security(()),
    request_body = PasskeyAnswer,
    responses((status = 200, body = SessionResponse), (status = 401, body = ErrorBody),
        (status = 409, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn sign_in_finish(
    State(app): State<Shared>,
    client: ClientInfo,
    Body(body): Body<PasskeyAnswer>,
) -> Result<Response> {
    let credential = read(body.credential)?;
    let tokens = app.auth.finish_passkey_sign_in(&body.ceremony, &credential, &client).await?;
    respond(&app, tokens, body.token_delivery, client.https).await
}

/// Remove someone else's passkeys, such as after a device was lost. Signs them out.
#[utoipa::path(delete, path = "/users/{id}/passkeys", tag = "users", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn reset_passkeys(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if id == admin.user_id {
        return Err(AppError::conflict(
            "own_passkeys",
            "Remove your own passkeys under Settings, Your account.",
        ));
    }
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    if app.auth.reset_sign_in_method(&id, SignInMethod::Passkeys, actor, Some(&client)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("passkey_not_found", "That account has no passkeys."))
    }
}
