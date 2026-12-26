//! The mail server's settings, which only administrators manage and API keys can't reach.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::email::bounces::{self, Bounce};
use crate::email::mailbox::{self, BounceMailbox, BounceMailboxInput};
use crate::email::text::Language;
use crate::email::{self, MailSettings, MailSettingsInput};
use crate::error::{AppError, ErrorBody, Result};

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
    Admin(admin): Admin,
    Body(body): Body<TestMail>,
) -> Result<Private<TestResult>> {
    let language = Language::of(&app.db, &admin.user_id).await?;
    let error = email::test(&app, &body.to, language).await?;
    Ok(Private(TestResult { ok: error.is_none(), error }))
}

#[derive(Serialize, ToSchema)]
pub struct BouncePage {
    mailbox: Option<BounceMailbox>,
    /// Newest first.
    bounces: Vec<Bounce>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearAddress {
    #[schema(max_length = 254)]
    address: String,
}

#[derive(Serialize, ToSchema)]
pub struct MailboxCheck {
    /// Delivery reports about messages this server sent, read by this look.
    reports: usize,
    error: Option<String>,
}

/// Bounced addresses and the mailbox reports come to
#[utoipa::path(get, path = "/email/bounces", tag = "email",
    responses((status = 200, body = BouncePage), (status = 403, body = ErrorBody)))]
pub async fn bounce_page(State(app): State<Shared>, _: Admin) -> Result<Private<BouncePage>> {
    Ok(Private(BouncePage { mailbox: mailbox::settings(&app).await?, bounces: bounces::all(&app.db).await? }))
}

/// Send to a bounced address again
#[utoipa::path(post, path = "/email/bounces/clear", tag = "email", request_body = ClearAddress,
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn clear_bounce(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<ClearAddress>,
) -> Result<StatusCode> {
    if !bounces::clear(&app.db, &body.address).await? {
        return Err(AppError::not_found("bounce_not_found", "That address has not bounced."));
    }
    record(&app, &admin, "email.bounce_cleared", &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Read bounce reports from a mailbox
#[utoipa::path(put, path = "/email/bounce-mailbox", tag = "email", request_body = BounceMailboxInput,
    responses((status = 200, body = BounceMailbox), (status = 403, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn save_mailbox(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<BounceMailboxInput>,
) -> Result<Private<BounceMailbox>> {
    let saved = mailbox::save(&app, body).await?;
    record(&app, &admin, "email.bounce_mailbox_saved", &client).await;
    Ok(Private(saved))
}

/// Forget the bounce mailbox
#[utoipa::path(delete, path = "/email/bounce-mailbox", tag = "email",
    responses((status = 204), (status = 403, body = ErrorBody)))]
pub async fn remove_mailbox(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
) -> Result<StatusCode> {
    mailbox::remove(&app).await?;
    record(&app, &admin, "email.bounce_mailbox_removed", &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Look in the bounce mailbox now
#[utoipa::path(post, path = "/email/bounce-mailbox/check", tag = "email",
    responses((status = 200, body = MailboxCheck), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn check_mailbox(State(app): State<Shared>, _: Admin) -> Result<Private<MailboxCheck>> {
    let (reports, error) = match mailbox::check(&app).await? {
        Ok(reports) => (reports, None),
        Err(error) => (0, Some(error)),
    };
    Ok(Private(MailboxCheck { reports, error }))
}
