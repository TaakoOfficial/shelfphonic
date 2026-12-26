//! A person's own email address and notifications, and password recovery. API keys reach
//! none of it.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Private, Shared};
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::auth::recovery::{LINK_MINUTES, ResetLink};
use crate::email::notify::{self, NotificationPreferences};
use crate::email::text::Language;
use crate::email::{self, Letter, bounces, message};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct EmailStatus {
    /// Whether this server sends mail. Without it an address can't be confirmed.
    available: bool,
    /// The confirmed address.
    address: Option<String>,
    /// An address waiting for its code.
    pending: Option<String>,
    notifications: NotificationPreferences,
    /// The language mail to this account is written in.
    language: Language,
    /// Those of your addresses, your e-readers' included, that mail did not reach.
    bounces: Vec<OwnBounce>,
}

/// Mail that did not reach one of your addresses. What the mail server said is only for
/// administrators.
#[derive(Serialize, ToSchema)]
pub struct OwnBounce {
    address: String,
    /// The delivery status code, such as `5.1.1`, where one was given.
    code: Option<String>,
    /// Whether nothing more is sent to the address until this is cleared.
    blocked: bool,
    last_at: i64,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetLanguage {
    language: Language,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearBounce {
    #[schema(max_length = 254)]
    address: String,
}

/// The addresses that are this person's to clear.
async fn own_addresses(app: &Shared, viewer: &Viewer) -> Result<Vec<String>> {
    let found = app.auth.account_email(&viewer.user_id).await?;
    let devices: Vec<String> =
        crate::db::query_scalar("SELECT address FROM ereader_devices WHERE user_id = ?")
            .bind(&viewer.user_id)
            .fetch_all(&app.db.read)
            .await?;
    Ok(found.address.into_iter().chain(found.pending).chain(devices).collect())
}

/// Changes to the address need the password, and a code where the account asks for one.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetEmail {
    #[schema(max_length = 254)]
    address: String,
    current_password: String,
    code: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveEmail {
    current_password: String,
    code: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmEmail {
    /// The code that was sent to the address.
    code: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRequest {
    /// A user name or an email address.
    #[schema(max_length = 254)]
    identifier: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResetRequest {
    /// From the link that was mailed.
    token: String,
    #[schema(min_length = 10)]
    new_password: String,
    /// For accounts with two-step sign-in. Without it the answer is `code_needed`.
    code: Option<String>,
}

/// Recovery needs mail, and an address of this server's own to put in the link.
pub(super) async fn can_recover(app: &Shared) -> Result<bool> {
    Ok(email::public_address(app).is_some() && email::on(app).await?)
}

async fn status(app: &Shared, viewer: &Viewer) -> Result<Private<EmailStatus>> {
    let mut own = Vec::new();
    for address in own_addresses(app, viewer).await? {
        if let Some(bounce) = bounces::of(&app.db, &address).await?
            && !own.iter().any(|known: &OwnBounce| known.address.eq_ignore_ascii_case(&address))
        {
            own.push(OwnBounce {
                address,
                code: bounce.code,
                blocked: bounce.blocked,
                last_at: bounce.last_at,
            });
        }
    }
    let found = app.auth.account_email(&viewer.user_id).await?;
    Ok(Private(EmailStatus {
        available: email::on(app).await?,
        address: found.address,
        pending: found.pending,
        notifications: notify::preferences(&app.db, &viewer.user_id).await?,
        language: Language::of(&app.db, &viewer.user_id).await?,
        bounces: own,
    }))
}

/// Your email address and notifications
#[utoipa::path(get, path = "/auth/email", tag = "account", responses((status = 200, body = EmailStatus)))]
pub async fn email(State(app): State<Shared>, viewer: Viewer) -> Result<Private<EmailStatus>> {
    status(&app, &viewer).await
}

/// Set your email address
///
/// A code is sent to it. The address counts once the code is confirmed.
#[utoipa::path(put, path = "/auth/email", tag = "account", request_body = SetEmail,
    responses((status = 200, body = EmailStatus), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn set_email(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<SetEmail>,
) -> Result<Private<EmailStatus>> {
    if !email::on(&app).await? {
        return Err(AppError::conflict("email_not_set_up", "This server does not send email."));
    }
    let address = message::parse_address(&body.address)
        .ok_or_else(|| {
            AppError::invalid("invalid_email_address", "Enter one address, such as you@example.com.")
        })?
        .to_string();
    let code = app
        .auth
        .propose_email(&viewer, &address, &body.current_password, body.code.as_deref(), &client)
        .await?;
    let written = Language::of(&app.db, &viewer.user_id)
        .await?
        .confirm_address(&message::line(&viewer.username), &code);
    app.mail
        .post(Letter {
            user_id: viewer.user_id.clone(),
            kind: "address confirmation",
            to: address,
            subject: written.subject,
            text: written.text,
        })
        .await;
    status(&app, &viewer).await
}

/// Confirm your email address
#[utoipa::path(post, path = "/auth/email/confirm", tag = "account", request_body = ConfirmEmail,
    responses((status = 200, body = EmailStatus), (status = 422, body = ErrorBody)))]
pub async fn confirm_email(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<ConfirmEmail>,
) -> Result<Private<EmailStatus>> {
    let replaced = app.auth.confirm_email(&viewer, &body.code, &client).await?;
    if let Some(old) = replaced {
        let written =
            Language::of(&app.db, &viewer.user_id).await?.address_changed(&message::line(&viewer.username));
        app.mail
            .post(Letter {
                user_id: viewer.user_id.clone(),
                kind: "address changed",
                to: old,
                subject: written.subject,
                text: written.text,
            })
            .await;
    }
    status(&app, &viewer).await
}

/// Remove your email address
#[utoipa::path(post, path = "/auth/email/remove", tag = "account", request_body = RemoveEmail,
    responses((status = 204), (status = 422, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn remove_email(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<RemoveEmail>,
) -> Result<StatusCode> {
    app.auth.remove_email(&viewer, &body.current_password, body.code.as_deref(), &client).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Choose what you are told by email
#[utoipa::path(put, path = "/auth/notifications", tag = "account", request_body = NotificationPreferences,
    responses((status = 204)))]
pub async fn set_notifications(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<NotificationPreferences>,
) -> Result<StatusCode> {
    notify::set_preferences(&app.db, &viewer.user_id, body).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mail_link(app: &Shared, address: &str, link: ResetLink) {
    // After `#`, which browsers don't send, so the token is in no server's or proxy's log.
    let url = format!("{address}/reset-password#{}", link.token);
    // A link in the wrong language is better than none.
    let language = Language::of(&app.db, &link.user_id).await.unwrap_or_default();
    let written = language.reset_password(&message::line(&link.username), LINK_MINUTES, &url);
    app.mail
        .post(Letter {
            user_id: link.user_id,
            kind: "password reset",
            to: link.address,
            subject: written.subject,
            text: written.text,
        })
        .await;
}

/// Ask for a link to set a new password
///
/// The answer is the same whether or not there is such an account.
#[utoipa::path(post, path = "/auth/recovery", tag = "account", security(()), request_body = RecoveryRequest,
    responses((status = 202), (status = 409, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn recover(
    State(app): State<Shared>,
    client: ClientInfo,
    Body(body): Body<RecoveryRequest>,
) -> Result<StatusCode> {
    let address = email::public_address(&app);
    let Some(address) = address.filter(|_| body.identifier.len() <= 254) else {
        return Err(AppError::conflict("recovery_unavailable", "Passwords can't be reset by email here."));
    };
    if !email::on(&app).await? {
        return Err(AppError::conflict("recovery_unavailable", "Passwords can't be reset by email here."));
    }
    if !app.recoveries.allows_client(client.ip) {
        return Err(AppError::too_many(
            "too_many_recoveries",
            "Too many links have been asked for. Wait ten minutes and try again.",
        ));
    }
    app.recoveries.record_client_failure(client.ip);
    // Looked up and sent after answering, so that the time taken says nothing about whether
    // there is such an account.
    if let Ok(place) = app.recovering.clone().try_acquire_owned() {
        let app = app.clone();
        tokio::spawn(async move {
            let _place = place;
            match app.auth.reset_links(&body.identifier, &client).await {
                Ok(links) => {
                    for link in links {
                        mail_link(&app, &address, link).await;
                    }
                }
                Err(error) => tracing::error!(%error, "cannot make a password reset link"),
            }
        });
    }
    Ok(StatusCode::ACCEPTED)
}

/// Set a new password with a mailed link
///
/// Signs the account out everywhere and revokes its app passwords and API keys. Sign in
/// afterwards with the new password.
#[utoipa::path(post, path = "/auth/recovery/reset", tag = "account", security(()), request_body = ResetRequest,
    responses((status = 204), (status = 422, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn reset_password(
    State(app): State<Shared>,
    client: ClientInfo,
    Body(body): Body<ResetRequest>,
) -> Result<StatusCode> {
    if !can_recover(&app).await? {
        return Err(AppError::conflict("recovery_unavailable", "Passwords can't be reset by email here."));
    }
    let done =
        app.auth.reset_password(&body.token, &body.new_password, body.code.as_deref(), &client).await?;
    let language = Language::of(&app.db, &done.user_id).await.unwrap_or_default();
    let written = language.password_changed(&message::line(&done.username));
    app.mail
        .post(Letter {
            user_id: done.user_id,
            kind: "password changed",
            to: done.address,
            subject: written.subject,
            text: written.text,
        })
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Choose the language of your mail
#[utoipa::path(put, path = "/auth/email/language", tag = "account", request_body = SetLanguage,
    responses((status = 204)))]
pub async fn set_email_language(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<SetLanguage>,
) -> Result<StatusCode> {
    body.language.choose(&app.db, &viewer.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Send mail to one of your addresses again after it bounced
#[utoipa::path(post, path = "/auth/email/bounces/clear", tag = "account", request_body = ClearBounce,
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn clear_own_bounce(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<ClearBounce>,
) -> Result<StatusCode> {
    let own = own_addresses(&app, &viewer).await?;
    let unknown = || AppError::not_found("bounce_not_found", "None of your addresses has bounced.");
    if !own.iter().any(|address| address.eq_ignore_ascii_case(&body.address)) {
        return Err(unknown());
    }
    if !bounces::clear(&app.db, &body.address).await? {
        return Err(unknown());
    }
    Ok(StatusCode::NO_CONTENT)
}
