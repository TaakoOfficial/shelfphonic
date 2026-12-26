//! Plugins. Only administrators install, approve and use them, and API keys can't reach
//! this; looking up one book's details is for whoever may edit it.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shelfphonic_media::cover;
use shelfphonic_media::text::clean;
use utoipa::{IntoParams, ToSchema};

use super::works::require_editor;
use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::catalog::{self, WorkDetail, edit};
use crate::error::{AppError, ErrorBody, Result};
use crate::plugins::{self, ImportPreview, MetadataSource, Plugin, PluginMatch, RunReport};

/// The largest file an import takes.
const MAX_IMPORT: usize = 1024 * 1024;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPlugin {
    /// Where the plugin listens. Its description is read from `manifest` below it.
    #[schema(max_length = 2048)]
    address: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginApproval {
    /// The `digest` of the description that was looked at.
    digest: String,
}

#[derive(Serialize, ToSchema)]
pub struct ApprovedPlugin {
    plugin: Plugin,
    /// Signs every request to the plugin. Given only the first time it is approved.
    secret: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginPatch {
    enabled: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSettings {
    /// A value for each setting. A secret left out stays as it is.
    values: BTreeMap<String, Value>,
}

#[derive(Serialize, ToSchema)]
pub struct PluginSecret {
    secret: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct ImportQuery {
    /// The name of the chosen file.
    file_name: String,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct PluginMatchQuery {
    /// Which plugin to ask.
    plugin: String,
    /// Sent to the plugin.
    title: String,
    /// Sent to the plugin.
    author: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct CoverQuery {
    /// A match's `id`.
    match_id: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginCoverChoice {
    plugin: String,
    /// A match's `id`.
    match_id: String,
}

async fn record(app: &Shared, admin: &Viewer, action: &str, target: &str, client: &ClientInfo) {
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, action, Some(target), Some(client)).await;
}

/// Installed plugins
#[utoipa::path(get, path = "/plugins", tag = "plugins",
    responses((status = 200, body = [Plugin]), (status = 403, body = ErrorBody)))]
pub async fn list(State(app): State<Shared>, _: Admin) -> Result<Private<Vec<Plugin>>> {
    app.plugins.list().await.map(Private)
}

/// Folders a plugin holds are tried again at once after something about it changes, rather
/// than when the wait after earlier failures ends.
async fn wake(app: &Shared, id: &str) -> Result<()> {
    Ok(app.storage.wake_plugin(&app.db.read, id).await?)
}

/// Read a plugin's description, to decide about it
///
/// Nothing is sent to the plugin and it is given nothing until it is approved.
#[utoipa::path(post, path = "/plugins", tag = "plugins", request_body = NewPlugin,
    responses((status = 200, body = Plugin), (status = 403, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<NewPlugin>,
) -> Result<Private<Plugin>> {
    let plugin = app.plugins.add(&body.address).await?;
    record(&app, &admin, "plugin.added", &plugin.id, &client).await;
    Ok(Private(plugin))
}

/// Grant a plugin what its description asks for
#[utoipa::path(post, path = "/plugins/{id}/approve", tag = "plugins", params(("id" = String, Path)),
    request_body = PluginApproval,
    responses((status = 200, body = ApprovedPlugin), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn approve(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<PluginApproval>,
) -> Result<Private<ApprovedPlugin>> {
    let (plugin, secret) = app.plugins.approve(&id, &body.digest).await?;
    record(&app, &admin, "plugin.approved", &id, &client).await;
    wake(&app, &id).await?;
    Ok(Private(ApprovedPlugin { plugin, secret }))
}

/// Turn a plugin on or off
#[utoipa::path(patch, path = "/plugins/{id}", tag = "plugins", params(("id" = String, Path)),
    request_body = PluginPatch,
    responses((status = 200, body = Plugin), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<PluginPatch>,
) -> Result<Private<Plugin>> {
    let plugin = app.plugins.set_enabled(&id, body.enabled).await?;
    let action = if body.enabled { "plugin.enabled" } else { "plugin.disabled" };
    record(&app, &admin, action, &id, &client).await;
    wake(&app, &id).await?;
    Ok(Private(plugin))
}

/// Remove a plugin, with its settings and secret
///
/// Refused while a library reads from it.
#[utoipa::path(delete, path = "/plugins/{id}", tag = "plugins", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    app.plugins.remove(&id).await?;
    record(&app, &admin, "plugin.removed", &id, &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Fill in a plugin's settings
#[utoipa::path(put, path = "/plugins/{id}/settings", tag = "plugins", params(("id" = String, Path)),
    request_body = PluginSettings,
    responses((status = 200, body = Plugin), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn settings(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<PluginSettings>,
) -> Result<Private<Plugin>> {
    let plugin = app.plugins.set_settings(&id, &body.values.into_iter().collect()).await?;
    record(&app, &admin, "plugin.configured", &id, &client).await;
    wake(&app, &id).await?;
    Ok(Private(plugin))
}

/// Read a plugin's description again
///
/// If it now asks for anything more, it waits for approval again.
#[utoipa::path(post, path = "/plugins/{id}/refresh", tag = "plugins", params(("id" = String, Path)),
    responses((status = 200, body = Plugin), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn refresh(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<Plugin>> {
    let plugin = app.plugins.refresh(&id).await?;
    record(&app, &admin, "plugin.refreshed", &id, &client).await;
    wake(&app, &id).await?;
    Ok(Private(plugin))
}

/// Give a plugin a new signing secret
#[utoipa::path(post, path = "/plugins/{id}/secret", tag = "plugins", params(("id" = String, Path)),
    responses((status = 200, body = PluginSecret), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn renew_secret(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<PluginSecret>> {
    let secret = app.plugins.renew_secret(&id).await?;
    record(&app, &admin, "plugin.secret_renewed", &id, &client).await;
    wake(&app, &id).await?;
    Ok(Private(PluginSecret { secret }))
}

/// Ask a plugin whether it is there
///
/// Answers with how it went in `last_call`.
#[utoipa::path(post, path = "/plugins/{id}/test", tag = "plugins", params(("id" = String, Path)),
    responses((status = 200, body = Plugin), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn test(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Plugin>> {
    wake(&app, &id).await?;
    app.plugins.test(&id).await.map(Private)
}

/// Run an automation now
#[utoipa::path(post, path = "/plugins/{id}/run", tag = "plugins", params(("id" = String, Path)),
    responses((status = 200, body = RunReport), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn run(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<RunReport>> {
    record(&app, &admin, "plugin.run", &id, &client).await;
    plugins::run(&app, &id).await.map(Private)
}

/// Have an export plugin make a file of the catalogue
#[utoipa::path(post, path = "/plugins/{id}/export", tag = "plugins", params(("id" = String, Path)),
    responses((status = 200, content_type = "application/octet-stream"), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn export(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Response> {
    record(&app, &admin, "plugin.export", &id, &client).await;
    let (file_name, bytes) = plugins::export(&app, &admin, &id).await?;
    // Whatever the plugin made is saved, never shown.
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{file_name}\"")),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".to_owned()),
    ];
    Ok((headers, bytes).into_response())
}

/// Have an import plugin read a list of books
///
/// Answers with the books named and which of them are here. Nothing is changed.
#[utoipa::path(post, path = "/plugins/{id}/import", tag = "plugins",
    params(("id" = String, Path), ImportQuery),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 200, body = ImportPreview), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn import(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> Result<Private<ImportPreview>> {
    if body.is_empty() || body.len() > MAX_IMPORT {
        return Err(AppError::invalid("invalid_file", "Choose a file of up to 1 MB."));
    }
    record(&app, &admin, "plugin.import", &id, &client).await;
    plugins::import(&app, &admin, &id, &query.file_name, &body).await.map(Private)
}

/// Plugins that details of books can be looked up with
#[utoipa::path(get, path = "/metadata/plugins", tag = "metadata",
    responses((status = 200, body = [MetadataSource]), (status = 403, body = ErrorBody)))]
pub async fn metadata_sources(
    State(app): State<Shared>,
    viewer: Viewer,
) -> Result<Private<Vec<MetadataSource>>> {
    require_editor(&viewer)?;
    plugins::metadata_providers(&app.plugins).await.map(Private)
}

/// Search a metadata plugin for a book, to copy details from
#[utoipa::path(get, path = "/works/{id}/plugin-matches", tag = "metadata",
    params(("id" = String, Path), PluginMatchQuery),
    responses((status = 200, body = [PluginMatch]), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 422, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn plugin_matches(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<PluginMatchQuery>,
) -> Result<Private<Vec<PluginMatch>>> {
    require_editor(&viewer)?;
    catalog::get_work(&app.db.read, &viewer, &id).await?;
    let fits = |value: &str, most: usize| clean(value).filter(|v| v.len() <= most);
    let title = fits(&query.title, 300)
        .ok_or_else(|| AppError::invalid("title_required", "Give a title of at most 300 characters."))?;
    let author = query.author.as_deref().and_then(|a| fits(a, 200));
    // The same two places each person has for looking up details anywhere.
    let _turn = app.lookup.turn(&viewer.user_id)?;
    plugins::metadata_search(&app.plugins, &query.plugin, &title, author.as_deref()).await.map(Private)
}

fn unusable_cover() -> AppError {
    AppError::upstream("plugin_failed", "That cover isn't a picture that can be used.")
}

/// The cover a metadata plugin has for a match, to look at before choosing it
#[utoipa::path(get, path = "/metadata/plugins/{plugin}/cover", tag = "metadata",
    params(("plugin" = String, Path), CoverQuery),
    responses((status = 200, content_type = "image/jpeg"), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn plugin_cover(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(plugin): Path<String>,
    Query(query): Query<CoverQuery>,
) -> Result<Response> {
    require_editor(&viewer)?;
    let _turn = app.lookup.turn(&viewer.user_id)?;
    let bytes = plugins::metadata_cover(&app.plugins, &plugin, &query.match_id).await?;
    let jpeg = tokio::task::spawn_blocking(move || cover::preview(&bytes))
        .await
        .map_err(AppError::internal)?
        .map_err(|_| unusable_cover())?;
    let headers = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=3600")];
    Ok((headers, jpeg).into_response())
}

/// Give a book the cover a metadata plugin has. Scans then leave the cover alone.
#[utoipa::path(put, path = "/works/{id}/plugin-cover", tag = "metadata", params(("id" = String, Path)),
    request_body = PluginCoverChoice,
    responses((status = 200, body = WorkDetail), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 502, body = ErrorBody)))]
pub async fn use_plugin_cover(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<PluginCoverChoice>,
) -> Result<Private<WorkDetail>> {
    require_editor(&viewer)?;
    catalog::get_work(&app.db.read, &viewer, &id).await?;
    let _turn = app.lookup.turn(&viewer.user_id)?;
    let bytes = plugins::metadata_cover(&app.plugins, &body.plugin, &body.match_id).await?;
    let dir = app.config.covers_dir();
    let stored = tokio::task::spawn_blocking(move || cover::store(&dir, &bytes))
        .await
        .map_err(AppError::internal)?
        .map_err(|error| match error {
            shelfphonic_media::MediaError::Io(error) => error.into(),
            _ => unusable_cover(),
        })?;
    edit::set_cover(&app.db, &viewer, &id, &stored).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await.map(Private)
}
