use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct TwoFactorStatus {
    enabled: bool,
    /// Unused recovery codes.
    recovery_codes_left: i64,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorSetupRequest {
    password: String,
}

#[derive(Serialize, ToSchema)]
pub struct TwoFactorSetup {
    /// To type into an authenticator app that can't scan.
    secret: String,
    /// The `otpauth://` address the QR code holds.
    uri: String,
    /// Modules along one side of the QR code.
    qr_size: usize,
    /// SVG path data for the dark modules, one unit to a module.
    qr_path: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorConfirmRequest {
    code: String,
}

/// The password, and an authenticator or recovery code.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorProof {
    password: String,
    code: String,
}

#[derive(Serialize, ToSchema)]
pub struct RecoveryCodes {
    /// Each works once. They can't be shown again.
    codes: Vec<String>,
}

/// Whether two-step sign-in is on
#[utoipa::path(get, path = "/auth/two-factor", tag = "two_factor", responses((status = 200, body = TwoFactorStatus)))]
pub async fn status(State(app): State<Shared>, viewer: Viewer) -> Result<Private<TwoFactorStatus>> {
    Ok(Private(TwoFactorStatus {
        enabled: app.auth.two_factor_enabled(&viewer.user_id).await?,
        recovery_codes_left: app.auth.recovery_codes_left(&viewer.user_id).await?,
    }))
}

/// Start setting up two-step sign-in
#[utoipa::path(post, path = "/auth/two-factor/setup", tag = "two_factor", request_body = TwoFactorSetupRequest,
    responses((status = 200, body = TwoFactorSetup), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn setup(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<TwoFactorSetupRequest>,
) -> Result<Private<TwoFactorSetup>> {
    let started = app.auth.begin_enrolment(&viewer, &body.password, &client).await?;
    Ok(Private(TwoFactorSetup {
        secret: started.secret,
        uri: started.uri,
        qr_size: started.qr_size,
        qr_path: started.qr_path,
    }))
}

/// Turn two-step sign-in on with a first code, and sign out your other devices
#[utoipa::path(post, path = "/auth/two-factor/confirm", tag = "two_factor", request_body = TwoFactorConfirmRequest,
    responses((status = 200, body = RecoveryCodes), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn confirm(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<TwoFactorConfirmRequest>,
) -> Result<Private<RecoveryCodes>> {
    let codes = app.auth.confirm_enrolment(&viewer, &body.code, &client).await?;
    Ok(Private(RecoveryCodes { codes }))
}

/// Replace your recovery codes
#[utoipa::path(post, path = "/auth/two-factor/recovery-codes", tag = "two_factor", request_body = TwoFactorProof,
    responses((status = 200, body = RecoveryCodes), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody),
        (status = 429, body = ErrorBody)))]
pub async fn recovery_codes(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<TwoFactorProof>,
) -> Result<Private<RecoveryCodes>> {
    let codes = app.auth.renew_recovery_codes(&viewer, &body.password, &body.code, &client).await?;
    Ok(Private(RecoveryCodes { codes }))
}

/// Turn two-step sign-in off
#[utoipa::path(post, path = "/auth/two-factor/disable", tag = "two_factor", request_body = TwoFactorProof,
    responses((status = 204), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody),
        (status = 429, body = ErrorBody)))]
pub async fn disable(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<TwoFactorProof>,
) -> Result<StatusCode> {
    app.auth.disable_two_factor(&viewer, &body.password, &body.code, &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove someone else's second factor, for a lost authenticator. Signs them out.
#[utoipa::path(delete, path = "/users/{id}/two-factor", tag = "users", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn reset(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    // Turning off your own takes your password and a code.
    if id == admin.user_id {
        return Err(AppError::conflict(
            "own_two_factor",
            "Turn off your own two-step sign-in under Settings, Your account.",
        ));
    }
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    if app.auth.reset_two_factor(&id, actor, Some(&client)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("two_factor_off", "That account has no two-step sign-in to reset."))
    }
}
