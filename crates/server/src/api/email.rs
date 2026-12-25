//! The mail server's settings, which only administrators manage and API keys can't reach.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::email::{self, MailSettings, MailSettingsInput};
use crate::error::{ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct MailPage {
    settings: Option<MailSettings>,
    /// The address put in links. Null until SHELFPHONIC_PUBLIC_URL is set, and until then
    /// passwords can't be reset by email.
    public_url: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TestMail {
    #[schema(max_length = 254)]
    to: String,
}

#[derive(Serialize, ToSchema)]
pub struct TestResult {
    /// The mail server accepted the message.
    ok: bool,
    error: Option<String>,
}

async fn record(app: &Shared, admin: &Viewer, action: &str, client: &ClientInfo) {
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, action, None, Some(client)).await;
}

/// Outgoing email
#[utoipa::path(get, path = "/email", tag = "email",
    responses((status = 200, body = MailPage), (status = 403, body = ErrorBody)))]
pub async fn settings(State(app): State<Shared>, _: Admin) -> Result<Private<MailPage>> {
    Ok(Private(MailPage { settings: email::settings(&app).await?, public_url: email::public_address(&app) }))
}

/// Set up outgoing email
#[utoipa::path(put, path = "/email", tag = "email", request_body = MailSettingsInput,
    responses((status = 200, body = MailSettings), (status = 403, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn save(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<MailSettingsInput>,
) -> Result<Private<MailSettings>> {
    let saved = email::save(&app, body).await?;
    record(&app, &admin, "email.saved", &client).await;
    Ok(Private(saved))
}

/// Forget the mail server
#[utoipa::path(delete, path = "/email", tag = "email",
    responses((status = 204), (status = 403, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
) -> Result<StatusCode> {
    email::remove(&app).await?;
    record(&app, &admin, "email.removed", &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Send a test message
///
/// Tries once, with the saved settings, and says how it went.
#[utoipa::path(post, path = "/email/test", tag = "email", request_body = TestMail,
    responses((status = 200, body = TestResult), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn test(
    State(app): State<Shared>,
    _: Admin,
    Body(body): Body<TestMail>,
) -> Result<Private<TestResult>> {
    let error = email::test(&app, &body.to).await?;
    Ok(Private(TestResult { ok: error.is_none(), error }))
}
