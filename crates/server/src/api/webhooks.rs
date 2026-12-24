//! Webhooks, which only administrators manage and API keys can't reach.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::error::{ErrorBody, Result};
use crate::webhooks::{self, Change, Event, Webhook};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewWebhook {
    #[schema(min_length = 1, max_length = 100)]
    name: String,
    /// Where events are sent. Plain http only reaches networks in `SHELFPHONIC_WEBHOOK_ALLOW`.
    #[schema(max_length = 2048)]
    url: String,
    events: Vec<Event>,
}

/// Fields left out stay as they are.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WebhookPatch {
    name: Option<String>,
    url: Option<String>,
    events: Option<Vec<Event>>,
    enabled: Option<bool>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedWebhook {
    #[serde(flatten)]
    webhook: Webhook,
    /// Signs every delivery. Shown only in this answer.
    secret: String,
}

#[derive(Serialize, ToSchema)]
pub struct WebhookSecret {
    secret: String,
}

async fn record(app: &Shared, admin: &Viewer, action: &str, target: &str, client: &ClientInfo) {
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, action, Some(target), Some(client)).await;
}

/// All webhooks
#[utoipa::path(get, path = "/webhooks", tag = "webhooks",
    responses((status = 200, body = [Webhook]), (status = 403, body = ErrorBody)))]
pub async fn list(State(app): State<Shared>, _: Admin) -> Result<Private<Vec<Webhook>>> {
    webhooks::list(&app).await.map(Private)
}

/// Add a webhook
#[utoipa::path(post, path = "/webhooks", tag = "webhooks", request_body = NewWebhook,
    responses((status = 200, body = CreatedWebhook), (status = 403, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<NewWebhook>,
) -> Result<Private<CreatedWebhook>> {
    let (webhook, secret) = webhooks::create(&app, &body.name, &body.url, &body.events).await?;
    record(&app, &admin, "webhook.created", &webhook.id, &client).await;
    Ok(Private(CreatedWebhook { webhook, secret }))
}

/// Change a webhook
#[utoipa::path(patch, path = "/webhooks/{id}", tag = "webhooks", params(("id" = String, Path)),
    request_body = WebhookPatch,
    responses((status = 200, body = Webhook), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<WebhookPatch>,
) -> Result<Private<Webhook>> {
    let change = Change { name: body.name, url: body.url, events: body.events, enabled: body.enabled };
    let webhook = webhooks::update(&app, &id, change).await?;
    record(&app, &admin, "webhook.updated", &id, &client).await;
    Ok(Private(webhook))
}

/// Remove a webhook
#[utoipa::path(delete, path = "/webhooks/{id}", tag = "webhooks", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    webhooks::remove(&app, &id).await?;
    record(&app, &admin, "webhook.removed", &id, &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Give a webhook a new signing secret
#[utoipa::path(post, path = "/webhooks/{id}/secret", tag = "webhooks", params(("id" = String, Path)),
    responses((status = 200, body = WebhookSecret), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
pub async fn renew_secret(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<WebhookSecret>> {
    let secret = webhooks::renew_secret(&app, &id).await?;
    record(&app, &admin, "webhook.secret_renewed", &id, &client).await;
    Ok(Private(WebhookSecret { secret }))
}

/// Send a test delivery
///
/// Tries once and answers with how it went in `last_delivery`.
#[utoipa::path(post, path = "/webhooks/{id}/test", tag = "webhooks", params(("id" = String, Path)),
    responses((status = 200, body = Webhook), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
pub async fn test(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Webhook>> {
    webhooks::test(&app, &id).await.map(Private)
}
