use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use shelfphonic_media::cover::CoverSize;

use super::shape::millis;
use super::{DONE, MediaViewer, Plain, Reply, Shared, shape};
use crate::auth::Viewer;
use crate::catalog::{self, items};
use crate::delivery;
use crate::error::{AppError, Result};
use crate::listening::{self, Offline};

/// What the app says about itself, reduced to what is worth keeping.
fn device(raw: &Value) -> Value {
    let text = |key: &str| -> String { raw[key].as_str().unwrap_or_default().chars().take(200).collect() };
    let sdk = raw["sdkVersion"].as_i64().or_else(|| raw["sdkVersion"].as_str()?.parse().ok());
    json!({
        "id": text("deviceId"),
        "deviceId": text("deviceId"),
        "clientName": text("clientName"),
        "clientVersion": text("clientVersion"),
        "deviceName": text("deviceName"),
        "manufacturer": text("manufacturer"),
        "model": text("model"),
        // A number in text, which is what the original sends. The official Android app
        // rejects the answer without one.
        "sdkVersion": sdk.unwrap_or(0).to_string(),
    })
}

fn player(name: Option<&str>) -> String {
    name.unwrap_or("unknown").chars().take(100).collect()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StartRequest {
    device_info: Value,
    media_player: Option<String>,
}

pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<StartRequest>,
) -> Reply {
    let device = device(&body.device_info);
    let session =
        listening::start(&app.db, &viewer, &id, &device, &player(body.media_player.as_deref())).await?;
    describe(&app, &viewer, &session).await
}

pub async fn session(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    describe(&app, &viewer, &listening::get(&app.db, &viewer, &id).await?).await
}

async fn describe(app: &Shared, viewer: &Viewer, session: &listening::Session) -> Reply {
    let item = items::get(&app.db.read, viewer, &session.edition_id).await?;
    let contents = items::contents(&app.db.read, &item).await?;
    Ok(Json(shape::session(&viewer.user_id, session, &item, Some(&contents))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRequest {
    current_time: f64,
    /// Seconds since the last report, not since the start.
    #[serde(default)]
    time_listened: f64,
}

async fn save(app: &Shared, viewer: &Viewer, id: &str, body: &SyncRequest) -> Result<()> {
    let (position, listened) = (millis(body.current_time), millis(body.time_listened));
    let edition = listening::sync(&app.db, viewer, id, position, listened).await?;
    app.progress_changed(viewer, &edition, Some(id));
    Ok(())
}

pub async fn sync(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<SyncRequest>,
) -> Reply<&'static str> {
    save(&app, &viewer, &id, &body).await?;
    Ok(DONE)
}

/// Ends a session. The last report comes along, or nothing at all.
pub async fn close(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    body: Bytes,
) -> Reply<&'static str> {
    if let Ok(last) = serde_json::from_slice::<SyncRequest>(&body) {
        save(&app, &viewer, &id, &last).await?;
    }
    listening::close(&app.db, &viewer, &id).await?;
    Ok(DONE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSession {
    id: String,
    library_item_id: Option<String>,
    #[serde(default)]
    device_info: Value,
    media_player: Option<String>,
    date: Option<String>,
    #[serde(default)]
    start_time: f64,
    #[serde(default)]
    current_time: f64,
    #[serde(default)]
    time_listening: f64,
    #[serde(default)]
    started_at: i64,
    updated_at: i64,
}

async fn take(app: &Shared, viewer: &Viewer, session: &LocalSession, device: &Value) -> Result<bool> {
    let edition = session.library_item_id.as_deref().unwrap_or_default();
    let offline = Offline {
        id: &session.id,
        edition_id: edition,
        device,
        player: &player(session.media_player.as_deref()),
        day: session.date.as_deref(),
        start_ms: millis(session.start_time),
        position_ms: millis(session.current_time),
        listened_ms: millis(session.time_listening),
        started_at: session.started_at,
        updated_at: session.updated_at,
    };
    let saved = listening::import(&app.db, viewer, offline).await?;
    if saved {
        app.progress_changed(viewer, edition, Some(&session.id));
    }
    Ok(saved)
}

pub async fn import(
    State(app): State<Shared>,
    viewer: Viewer,
    Json(body): Json<LocalSession>,
) -> Reply<&'static str> {
    take(&app, &viewer, &body, &device(&body.device_info)).await?;
    Ok(DONE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSessions {
    #[serde(default)]
    device_info: Value,
    sessions: Vec<LocalSession>,
}

/// Listening from a time without a connection. One bad session does not hold up the rest.
pub async fn import_all(State(app): State<Shared>, viewer: Viewer, Json(body): Json<LocalSessions>) -> Reply {
    let device = device(&body.device_info);
    let mut results = Vec::new();
    for session in &body.sessions {
        results.push(match take(&app, &viewer, session, &device).await {
            Ok(synced) => json!({ "id": session.id, "success": true, "progressSynced": synced }),
            Err(error) => json!({ "id": session.id, "success": false, "error": error.to_string() }),
        });
    }
    Ok(Json(json!({ "results": results })))
}

/// Audio for players that can't send a token. See `listening::track` for what guards it.
pub async fn track(
    State(app): State<Shared>,
    Path((id, index)): Path<(String, i64)>,
    headers: HeaderMap,
) -> Reply<Response> {
    let file = listening::track(&app.db, &app.auth, &id, index).await?;
    Ok(delivery::serve(file, "inline", &headers).await?)
}

/// Plays a file, or downloads it: some apps use this address for both, and nothing tells
/// them apart. Text needs permission to download, audio does not, as in the native API.
pub async fn file(
    State(app): State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path((_, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Reply<Response> {
    let file = catalog::file_location(&app.db.read, &viewer, &file).await?;
    if !delivery::content_type(&file.format).starts_with("audio/") && !viewer.can_download() {
        return Err(AppError::forbidden().into());
    }
    Ok(delivery::serve(file, "inline", &headers).await?)
}

pub async fn download(
    State(app): State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path((_, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Reply<Response> {
    let file = catalog::file_location(&app.db.read, &viewer, &file).await?;
    if !viewer.can_download() {
        return Err(AppError::forbidden().into());
    }
    Ok(delivery::serve(file, "attachment", &headers).await?)
}

pub async fn ebook(
    app: State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Reply<Response> {
    let item = items::get(&app.db.read, &viewer, &id).await?;
    let (file, _) =
        item.ebook.ok_or_else(|| Plain(AppError::not_found("ebook_not_found", "This book has no ebook.")))?;
    self::file(app, MediaViewer(viewer), Path((id, file)), headers).await
}

pub async fn ebook_file(
    app: State<Shared>,
    viewer: MediaViewer,
    path: Path<(String, String)>,
    headers: HeaderMap,
) -> Reply<Response> {
    file(app, viewer, path, headers).await
}

#[derive(Deserialize)]
pub struct CoverRequest {
    width: Option<u32>,
}

/// Apps load covers without a token from server version 2.17 on.
pub async fn cover(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Query(query): Query<CoverRequest>,
    headers: HeaderMap,
) -> Reply<Response> {
    let hash = items::cover_hash(&app.db.read, &id).await?;
    let size = if query.width.is_some_and(|w| w <= 400) { CoverSize::Small } else { CoverSize::Large };
    Ok(delivery::cover_image(&app, &hash, size, "private, max-age=3600", &headers).await?)
}
