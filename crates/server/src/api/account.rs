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
use crate::email::{self, Letter, message};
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
    let found = app.auth.account_email(&viewer.user_id).await?;
    Ok(Private(EmailStatus {
        available: email::on(app).await?,
        address: found.address,
        pending: found.pending,
        notifications: notify::preferences(&app.db, &viewer.user_id).await?,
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
    let text = format!(
        "Someone signed in to Shelfphonic as {} gave this address.\n\nIf that was you, type this code \
         on the email settings page within an hour:\n\n    {code}\n\nIf it wasn't, ignore this message.\n",
        message::line(&viewer.username)
    );
    app.mail
        .post(Letter {
            user_id: viewer.user_id.clone(),
            kind: "address confirmation",
            to: address,
            subject: "Confirm your email address".into(),
            text,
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
        let text = format!(
            "The email address of the Shelfphonic account {} was changed, and mail about it no longer \
             comes here.\n\nIf you didn't do this, ask an administrator for help.\n",
            message::line(&viewer.username)
        );
        app.mail
            .post(Letter {
                user_id: viewer.user_id.clone(),
                kind: "address changed",
                to: old,
                subject: "Your Shelfphonic email address was changed".into(),
                text,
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
    let text = format!(
        "A new password was asked for the Shelfphonic account {}.\n\nTo choose one, open this link \
         within {LINK_MINUTES} minutes. It works once.\n\n{address}/reset-password#{}\n\nIf you didn't \
         ask, ignore this message. Your password has not changed.\n",
        message::line(&link.username),
        link.token
    );
    app.mail
        .post(Letter {
            user_id: link.user_id,
            kind: "password reset",
            to: link.address,
            subject: "Choose a new Shelfphonic password".into(),
            text,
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
    let text = format!(
        "The password of the Shelfphonic account {} was changed through a link sent to this address. \
         It is signed out everywhere.\n\nIf you didn't do this, ask an administrator for help at once.\n",
        message::line(&done.username)
    );
    app.mail
        .post(Letter {
            user_id: done.user_id,
            kind: "password changed",
            to: done.address,
            subject: "Your Shelfphonic password was changed".into(),
            text,
        })
        .await;
    Ok(StatusCode::NO_CONTENT)
}
