use crate::db;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::auth::extract::{ACCESS_COOKIE, ClientInfo, REFRESH_COOKIE, cookie};
use crate::auth::{ACCESS_TOKEN_SECS, IssuedTokens, Role, SESSION_SECS, Viewer, secrets_match};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct SetupStatus {
    /// True until the first administrator exists.
    needs_setup: bool,
    needs_setup_token: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum TokenDelivery {
    /// HttpOnly cookies, for browsers.
    #[default]
    Cookie,
    /// In the response, for other clients.
    Body,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupRequest {
    username: String,
    #[schema(min_length = 10)]
    password: String,
    setup_token: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    username: String,
    password: String,
    /// The authenticator or recovery code, for accounts with two-step sign-in. Without it
    /// the answer for such an account is `code_required`.
    code: Option<String>,
    #[serde(default)]
    token_delivery: TokenDelivery,
}

#[derive(Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct RefreshRequest {
    /// Leave out to use the cookie.
    refresh_token: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct SessionResponse {
    access_token: String,
    /// Seconds until the access token expires.
    expires_in: i64,
    /// Present only with `"token_delivery": "body"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    user: Me,
    /// Present only when signing in with `"token_delivery": "body"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    server_proof: Option<ServerProof>,
}

/// What a device keeps to check later, with `/auth/prove`, that it is talking to the server
/// that signed it in.
#[derive(Serialize, ToSchema)]
pub struct ServerProof {
    session_id: String,
    key: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProveRequest {
    session_id: String,
    /// Random, and new each time.
    #[schema(min_length = 16, max_length = 128)]
    nonce: String,
}

#[derive(Serialize, ToSchema)]
pub struct ProveResponse {
    /// HMAC-SHA256 of the nonce with the sign-in's proof key, in hex.
    proof: String,
}

#[derive(Serialize, ToSchema)]
pub struct Me {
    id: String,
    username: String,
    role: Role,
    can_download: bool,
    can_edit: bool,
    can_manage_podcasts: bool,
    can_add_books: bool,
    /// An administrator who must add a second step before administering. `role` is `user`
    /// until then.
    needs_two_factor: bool,
    /// Books are kept from this account by their age rating, so it may not change one.
    age_limited: bool,
}

impl From<Viewer> for Me {
    fn from(viewer: Viewer) -> Self {
        Self {
            role: viewer.acting_as(),
            needs_two_factor: viewer.held_back,
            age_limited: viewer.rating_limit().is_some(),
            can_download: viewer.can_download(),
            can_edit: viewer.can_edit(),
            can_manage_podcasts: viewer.can_manage_podcasts(),
            can_add_books: viewer.can_add_books(),
            id: viewer.user_id,
            username: viewer.username,
        }
    }
}

fn set_cookie(
    headers: &mut HeaderMap,
    name: &str,
    value: &str,
    path: &str,
    age: i64,
    secure: bool,
) -> Result<()> {
    let secure = if secure { "; Secure" } else { "" };
    let text = format!("{name}={value}; Path={path}; Max-Age={age}; HttpOnly; SameSite=Strict{secure}");
    headers.append(header::SET_COOKIE, HeaderValue::from_str(&text).map_err(AppError::internal)?);
    Ok(())
}

pub(super) async fn respond(
    app: &Shared,
    tokens: IssuedTokens,
    delivery: TokenDelivery,
    https: bool,
) -> Result<Response> {
    respond_with(app, tokens, delivery, https, None).await
}

async fn respond_with(
    app: &Shared,
    tokens: IssuedTokens,
    delivery: TokenDelivery,
    https: bool,
    server_proof: Option<ServerProof>,
) -> Result<Response> {
    let user = app.auth.viewer_of(&tokens.session_id).await?.ok_or_else(AppError::unauthorized)?.into();
    let mut headers = HeaderMap::new();
    if delivery == TokenDelivery::Cookie {
        set_cookie(&mut headers, REFRESH_COOKIE, &tokens.refresh, "/api/v1/auth", SESSION_SECS, https)?;
        set_cookie(&mut headers, ACCESS_COOKIE, &tokens.access, "/api/v1", ACCESS_TOKEN_SECS, https)?;
    }
    let body = SessionResponse {
        access_token: tokens.access,
        expires_in: ACCESS_TOKEN_SECS,
        refresh_token: (delivery == TokenDelivery::Body).then_some(tokens.refresh),
        user,
        server_proof,
    };
    Ok((headers, Private(body)).into_response())
}

/// Whether the server still needs its first administrator
#[utoipa::path(get, path = "/setup", tag = "session", security(()),
    responses((status = 200, body = SetupStatus)))]
pub async fn setup_status(State(app): State<Shared>) -> Result<Private<SetupStatus>> {
    let needs_setup = app.auth.needs_setup().await?;
    Ok(Private(SetupStatus {
        needs_setup,
        needs_setup_token: needs_setup && app.config.setup_token.is_some(),
    }))
}

/// Create the first administrator and sign in
#[utoipa::path(post, path = "/setup", tag = "session", security(()), request_body = SetupRequest,
    responses((status = 200, body = SessionResponse), (status = 409, body = ErrorBody)))]
pub async fn setup(
    State(app): State<Shared>,
    client: ClientInfo,
    Body(body): Body<SetupRequest>,
) -> Result<Response> {
    if let Some(expected) = &app.config.setup_token
        && !secrets_match(expected, body.setup_token.as_deref().unwrap_or(""))
    {
        return Err(AppError::invalid(
            "wrong_setup_token",
            "That setup token isn't right. It is the value of SHELFPHONIC_SETUP_TOKEN.",
        ));
    }
    let tokens = app.auth.setup(&body.username, &body.password, &client).await?;
    respond(&app, tokens, TokenDelivery::Cookie, client.https).await
}

/// Sign in
#[utoipa::path(post, path = "/auth/login", tag = "session", security(()), request_body = LoginRequest,
    responses((status = 200, body = SessionResponse), (status = 401, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn login(
    State(app): State<Shared>,
    client: ClientInfo,
    Body(body): Body<LoginRequest>,
) -> Result<Response> {
    let tokens = app.auth.login(&body.username, &body.password, body.code.as_deref(), &client).await?;
    let proof = (body.token_delivery == TokenDelivery::Body).then(|| ServerProof {
        key: app.auth.proof_key(&tokens.session_id),
        session_id: tokens.session_id.clone(),
    });
    respond_with(&app, tokens, body.token_delivery, client.https, proof).await
}

/// Show that this is the server a device signed in to
///
/// For an app on a connection without HTTPS, before it sends a token. It says nothing about
/// whether the sign-in still holds.
#[utoipa::path(post, path = "/auth/prove", tag = "session", security(()), request_body = ProveRequest,
    responses((status = 200, body = ProveResponse), (status = 422, body = ErrorBody)))]
pub async fn prove(
    State(app): State<Shared>,
    Body(body): Body<ProveRequest>,
) -> Result<Private<ProveResponse>> {
    if !(16..=128).contains(&body.nonce.len()) || body.session_id.len() > 64 {
        return Err(AppError::invalid("invalid_challenge", "Send a nonce of 16 to 128 characters."));
    }
    Ok(Private(ProveResponse { proof: app.auth.prove_server(&body.session_id, &body.nonce) }))
}

/// Exchange a refresh token for new tokens
#[utoipa::path(post, path = "/auth/refresh", tag = "session", security(()), request_body = RefreshRequest,
    responses((status = 200, body = SessionResponse), (status = 401, body = ErrorBody)))]
pub async fn refresh(
    State(app): State<Shared>,
    client: ClientInfo,
    headers: HeaderMap,
    Body(body): Body<RefreshRequest>,
) -> Result<Response> {
    let (token, delivery) = match &body.refresh_token {
        Some(token) => (token.as_str(), TokenDelivery::Body),
        None => (cookie(&headers, REFRESH_COOKIE).ok_or_else(AppError::unauthorized)?, TokenDelivery::Cookie),
    };
    let tokens = app.auth.refresh(token, &client).await?;
    respond(&app, tokens, delivery, client.https).await
}

/// Sign out
#[utoipa::path(post, path = "/auth/logout", tag = "session", security(()), request_body = RefreshRequest,
    responses((status = 204)))]
pub async fn logout(
    State(app): State<Shared>,
    client: ClientInfo,
    headers: HeaderMap,
    Body(body): Body<RefreshRequest>,
) -> Result<Response> {
    if let Some(token) = body.refresh_token.as_deref().or_else(|| cookie(&headers, REFRESH_COOKIE)) {
        app.auth.logout(token).await?;
    }
    let mut out = HeaderMap::new();
    set_cookie(&mut out, REFRESH_COOKIE, "", "/api/v1/auth", 0, client.https)?;
    set_cookie(&mut out, ACCESS_COOKIE, "", "/api/v1", 0, client.https)?;
    Ok((StatusCode::NO_CONTENT, out).into_response())
}

/// The signed-in account
#[utoipa::path(get, path = "/auth/me", tag = "session", responses((status = 200, body = Me)))]
pub async fn me(viewer: Viewer) -> Private<Me> {
    Private(viewer.into())
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswordRequest {
    current_password: String,
    #[schema(min_length = 10)]
    new_password: String,
    /// Keeps the email address that password resets go to. Without this it is removed, with
    /// anything it was sent: someone else who knew the password may have set it.
    #[serde(default)]
    keep_email: bool,
}

/// Change your password and sign out your other devices
#[utoipa::path(post, path = "/auth/password", tag = "session", request_body = PasswordRequest,
    responses((status = 204), (status = 422, body = ErrorBody)))]
pub async fn change_password(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<PasswordRequest>,
) -> Result<StatusCode> {
    app.auth
        .change_password(&viewer, &body.current_password, &body.new_password, body.keep_email, &client)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Session {
    id: String,
    /// The client's user agent.
    client_name: String,
    ip: String,
    created_at: i64,
    last_used_at: i64,
    /// True for the session making this request.
    current: bool,
}

/// Devices signed in to your account
#[utoipa::path(get, path = "/auth/sessions", tag = "session", responses((status = 200, body = [Session])))]
pub async fn list_sessions(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Session>>> {
    let sessions = db::query_as(
        "SELECT id, client_name, ip, created_at, last_used_at, id = ?1 AS current FROM sessions
         WHERE user_id = ?2 AND revoked_at IS NULL AND expires_at > ?3
         ORDER BY current DESC, last_used_at DESC",
    )
    .bind(&viewer.session_id)
    .bind(&viewer.user_id)
    .bind(crate::db::now_ms())
    .fetch_all(&app.db.read)
    .await?;
    Ok(Private(sessions))
}

/// Sign out one of your devices
#[utoipa::path(delete, path = "/auth/sessions/{id}", tag = "session", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn revoke_session(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if app.auth.revoke_session(&viewer.user_id, &id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("session_not_found", "That device is already signed out."))
    }
}
