use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use url::form_urlencoded;
use utoipa::{IntoParams, ToSchema};

use super::passkeys::SignInProof;
use super::session::{SessionResponse, TokenDelivery, respond};
use super::{Body, Path, Private, Query, Shared};
use crate::auth::extract::{Admin, ClientInfo, cookie};
use crate::auth::oidc::{CodeAnswer, Outcome, ProviderInput, ProviderSettings};
use crate::auth::passkeys::PasskeyInfo;
use crate::auth::{SignInMethod, Viewer};
use crate::error::{AppError, ErrorBody, Result};

/// Ties a browser to the trip it started. `Lax`, because it has to come back with the
/// redirect from the provider, which is another site.
const COOKIE: &str = "shelfphonic_oidc";
/// Over https the browser only takes this name from this very host.
const SECURE_COOKIE: &str = "__Host-shelfphonic_oidc";
const COOKIE_SECS: i64 = 10 * 60;

/// What the sign-in page can offer besides a password.
#[derive(Serialize, ToSchema)]
pub struct SignInMethods {
    /// Where passkeys work, such as `https://books.example.com`. Null if they are off.
    passkey_origin: Option<String>,
    provider: Option<ProviderButton>,
    /// Whether a forgotten password can be reset by email.
    password_reset: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderButton {
    label: String,
    /// Where to send the browser, on the address the provider sends people back to.
    start_url: String,
}

/// How the signed-in account can be signed in to.
#[derive(Serialize, ToSchema)]
pub struct OwnSignIn {
    has_password: bool,
    two_factor: bool,
    passkey_origin: Option<String>,
    passkeys: Vec<PasskeyInfo>,
    /// The provider's button label, if one is set up.
    provider: Option<String>,
    /// The name or address at the provider this account is linked to.
    linked_as: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderPage {
    provider: Option<ProviderSettings>,
    /// To enter at the provider. Null until SHELFPHONIC_PUBLIC_URL is set.
    redirect_uri: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ProviderRedirect {
    /// Send the browser here.
    url: String,
}

#[derive(Deserialize, IntoParams)]
pub struct StartQuery {
    /// The page on this server to open afterwards.
    next: Option<String>,
}

#[derive(Deserialize, IntoParams)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderCodeRequest {
    code: String,
    #[serde(default)]
    token_delivery: TokenDelivery,
}

fn origin(app: &Shared) -> Option<String> {
    app.auth.public_url().map(|url| url.origin().ascii_serialization())
}

fn passkey_origin(app: &Shared) -> Option<String> {
    origin(app).filter(|_| app.auth.passkeys_available())
}

fn https(app: &Shared) -> bool {
    app.auth.public_url().is_some_and(|url| url.scheme() == "https")
}

fn ticket<'a>(app: &Shared, headers: &'a HeaderMap) -> Option<&'a str> {
    cookie(headers, if https(app) { SECURE_COOKIE } else { COOKIE })
}

fn set_ticket(headers: &mut HeaderMap, app: &Shared, ticket: &str, age: i64) -> Result<()> {
    let (name, path, secure) =
        if https(app) { (SECURE_COOKIE, "/", "; Secure") } else { (COOKIE, "/api/v1/auth/oidc", "") };
    let text = format!("{name}={ticket}; Path={path}; Max-Age={age}; HttpOnly; SameSite=Lax{secure}");
    headers.append(header::SET_COOKIE, HeaderValue::from_str(&text).map_err(AppError::internal)?);
    Ok(())
}

/// Sends the browser to a page of the app, saying what happened.
fn to_page(page: &str, result: &str, next: Option<&str>) -> Result<Response> {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("sso", result);
    if let Some(next) = next.filter(|next| *next != "/") {
        query.append_pair("next", next);
    }
    redirect(&format!("{page}?{}", query.finish()))
}

fn redirect(to: &str) -> Result<Response> {
    let mut headers = HeaderMap::new();
    headers.insert(header::LOCATION, HeaderValue::from_str(to).map_err(AppError::internal)?);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((StatusCode::SEE_OTHER, headers).into_response())
}

/// What signing in can use besides a password
#[utoipa::path(get, path = "/auth/methods", tag = "session", security(()),
    responses((status = 200, body = SignInMethods)))]
pub async fn methods(State(app): State<Shared>) -> Result<Private<SignInMethods>> {
    let provider = app.auth.provider_label().await?.zip(origin(&app)).map(|(label, origin)| ProviderButton {
        label,
        start_url: format!("{origin}/api/v1/auth/oidc/start"),
    });
    let password_reset = super::account::can_recover(&app).await?;
    Ok(Private(SignInMethods { passkey_origin: passkey_origin(&app), provider, password_reset }))
}

/// How your account can be signed in to
#[utoipa::path(get, path = "/auth/sign-in", tag = "session", responses((status = 200, body = OwnSignIn)))]
pub async fn own(State(app): State<Shared>, viewer: Viewer) -> Result<Private<OwnSignIn>> {
    Ok(Private(OwnSignIn {
        has_password: app.auth.has_password(&viewer.user_id).await?,
        two_factor: app.auth.two_factor_enabled(&viewer.user_id).await?,
        passkey_origin: passkey_origin(&app),
        passkeys: app.auth.passkeys(&viewer.user_id).await?,
        provider: app.auth.provider_label().await?,
        linked_as: app.auth.provider_link(&viewer.user_id).await?,
    }))
}

/// The sign-in provider's settings
#[utoipa::path(get, path = "/oidc/provider", tag = "provider", responses((status = 200, body = ProviderPage)))]
pub async fn settings(State(app): State<Shared>, _: Admin) -> Result<Private<ProviderPage>> {
    Ok(Private(ProviderPage {
        provider: app.auth.provider_settings().await?,
        redirect_uri: app.auth.redirect_uri(),
    }))
}

/// Set up or change the sign-in provider
#[utoipa::path(put, path = "/oidc/provider", tag = "provider", request_body = ProviderInput,
    responses((status = 204), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn save(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<ProviderInput>,
) -> Result<StatusCode> {
    app.auth.save_provider(body, &admin, &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove the sign-in provider
#[utoipa::path(delete, path = "/oidc/provider", tag = "provider", responses((status = 204)))]
pub async fn remove(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
) -> Result<StatusCode> {
    app.auth.remove_provider(&admin, &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Go to the provider to sign in
#[utoipa::path(get, path = "/auth/oidc/start", tag = "session", security(()), params(StartQuery),
    responses((status = 303, description = "To the provider, or back to the sign-in page")))]
pub async fn start(
    State(app): State<Shared>,
    client: ClientInfo,
    Query(query): Query<StartQuery>,
) -> Result<Response> {
    match app.auth.begin_provider_sign_in(query.next.as_deref(), &client).await {
        Ok((url, ticket)) => {
            let mut response = redirect(&url)?;
            set_ticket(response.headers_mut(), &app, &ticket, COOKIE_SECS)?;
            Ok(response)
        }
        Err(error) => {
            let result = match error.code() {
                "too_many_attempts" => "too_many",
                "provider_off" => "off",
                "provider_unreachable" => "unreachable",
                _ => return Err(error),
            };
            to_page("/login", result, query.next.as_deref())
        }
    }
}

/// Where the provider sends people back
#[utoipa::path(get, path = "/auth/oidc/callback", tag = "session", security(()), params(CallbackQuery),
    responses((status = 303, description = "To a page of the app")))]
pub async fn callback(
    State(app): State<Shared>,
    client: ClientInfo,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Result<Response> {
    let outcome = app
        .auth
        .finish_provider_flow(ticket(&app, &headers), query.state.as_deref(), query.code, &client)
        .await?;
    let mut response = match outcome {
        Outcome::SignedIn { tokens, next } => {
            let mut response = respond(&app, *tokens, TokenDelivery::Cookie, client.https).await?;
            // Only the cookies of the answer are wanted: this is a page load.
            let cookies: Vec<_> = response.headers().get_all(header::SET_COOKIE).iter().cloned().collect();
            response = redirect(&next)?;
            for value in cookies {
                response.headers_mut().append(header::SET_COOKIE, value);
            }
            response
        }
        Outcome::CodeNeeded { ticket, next } => {
            let mut response = to_page("/login", "code", Some(&next))?;
            set_ticket(response.headers_mut(), &app, &ticket, COOKIE_SECS)?;
            return Ok(response);
        }
        Outcome::Linked => to_page("/settings", "linked", None)?,
        Outcome::Refused { problem, linking } => {
            to_page(if linking { "/settings" } else { "/login" }, problem.code(), None)?
        }
    };
    set_ticket(response.headers_mut(), &app, "", 0)?;
    Ok(response)
}

/// The two-step code of an account that has one, after the provider
#[utoipa::path(post, path = "/auth/oidc/code", tag = "session", security(()), request_body = ProviderCodeRequest,
    responses((status = 200, body = SessionResponse), (status = 401, body = ErrorBody),
        (status = 409, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn code(
    State(app): State<Shared>,
    client: ClientInfo,
    headers: HeaderMap,
    Body(body): Body<ProviderCodeRequest>,
) -> Result<Response> {
    match app.auth.finish_provider_code(ticket(&app, &headers), &body.code, &client).await? {
        CodeAnswer::SignedIn { tokens } => {
            let mut response = respond(&app, *tokens, body.token_delivery, client.https).await?;
            set_ticket(response.headers_mut(), &app, "", 0)?;
            Ok(response)
        }
        CodeAnswer::Again { ticket, error } => {
            let mut response = error.into_response();
            set_ticket(response.headers_mut(), &app, &ticket, COOKIE_SECS)?;
            Ok(response)
        }
    }
}

/// Go to the provider to link your account
#[utoipa::path(post, path = "/auth/oidc/link", tag = "session", request_body = SignInProof,
    responses((status = 200, body = ProviderRedirect), (status = 409, body = ErrorBody),
        (status = 422, body = ErrorBody), (status = 429, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn link(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<SignInProof>,
) -> Result<Response> {
    let (url, ticket) =
        app.auth.begin_provider_link(&viewer, &body.password, body.code.as_deref(), &client).await?;
    let mut response = Private(ProviderRedirect { url }).into_response();
    set_ticket(response.headers_mut(), &app, &ticket, COOKIE_SECS)?;
    Ok(response)
}

/// Unlink your account from the provider
#[utoipa::path(post, path = "/auth/oidc/unlink", tag = "session", request_body = SignInProof,
    responses((status = 204), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody),
        (status = 429, body = ErrorBody)))]
pub async fn unlink(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<SignInProof>,
) -> Result<StatusCode> {
    app.auth.unlink_provider(&viewer, &body.password, body.code.as_deref(), &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Unlink someone else's account from the provider. Signs them out.
#[utoipa::path(delete, path = "/users/{id}/oidc", tag = "users", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn reset_provider_link(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if id == admin.user_id {
        return Err(AppError::conflict("own_link", "Unlink your own account under Settings, Your account."));
    }
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    if app.auth.reset_sign_in_method(&id, SignInMethod::Provider, actor, Some(&client)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("not_linked", "That account isn't linked to a provider account."))
    }
}
