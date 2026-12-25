use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use shelfphonic_media::cover::CoverSize;

use super::shape::{millis, seconds};
use super::{DONE, MediaViewer, Plain, Reply, Shared, hls, podcasts, shape};
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::catalog::{self, items};
use crate::db::now_ms;
use crate::delivery;
use crate::error::{AppError, Result};
use crate::listening::{self, Offline, device};
use crate::nodes::{self, Access, Wanted};
use crate::podcasts::apps;
use crate::podcasts::{EpisodeReport, Heard};

pub fn player(name: Option<&str>) -> String {
    name.unwrap_or("unknown").chars().take(100).collect()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct StartRequest {
    pub device_info: Value,
    pub media_player: Option<String>,
    force_direct_play: bool,
    pub force_transcode: bool,
    supported_mime_types: Vec<String>,
}

impl StartRequest {
    /// Whether this player should be sent converted audio: it asks for that, or names what
    /// it can play and these files are not among it. A player that names nothing is sent
    /// converted audio only for a format that no player is expected to have.
    pub fn wants_conversion<'a>(&self, kinds: impl IntoIterator<Item = &'a str>) -> bool {
        let named = &self.supported_mime_types;
        let lacks = |kind: &str| {
            !named.iter().any(|known| known == kind)
                && (!named.is_empty() || delivery::needs_conversion(kind))
        };
        !self.force_direct_play && (self.force_transcode || kinds.into_iter().any(lacks))
    }
}

/// The `playMethod` of a session that plays converted audio.
pub const CONVERTED: i64 = 2;

/// The one track of a converted session: a playlist over the whole recording.
pub fn converted_track(session_id: &str, duration_ms: i64) -> Value {
    json!({
        "index": 1,
        "startOffset": 0,
        "duration": seconds(duration_ms),
        "title": "output.m3u8",
        "contentUrl": hls::address(session_id),
        "mimeType": "application/vnd.apple.mpegurl",
        "metadata": null,
    })
}

/// Whether a book needs converting for this player and can be.
async fn conversion(app: &Shared, viewer: &Viewer, id: &str, request: &StartRequest) -> Result<bool> {
    let item = items::get(&app.db.read, viewer, id).await?;
    let audio = items::contents(&app.db.read, &item).await?.audio;
    if !request.wants_conversion(audio.iter().map(|f| delivery::content_type(&f.format))) {
        return Ok(false);
    }
    // Only files with known lengths can be cut into segments.
    let mut possible = app.config.max_transcodes > 0
        && !audio.is_empty()
        && audio.iter().all(|f| f.duration_ms.is_some_and(|d| d > 0))
        && super::hls::fits(audio.iter().filter_map(|f| f.duration_ms));
    // One in a bucket or on a WebDAV server is converted from a copy, which has to fit in the cache.
    let room = app.config.cache_mb.saturating_mul(1024 * 1024);
    for file in audio.iter().filter(|f| u64::try_from(f.size).is_ok_and(|size| size > room)) {
        possible &= catalog::file_location(&app.db.read, viewer, &file.id).await?.provider == "local";
    }
    if !possible && request.force_transcode {
        return Err(AppError::invalid(
            "cannot_convert",
            "This book can't be converted: conversion is off, a file is larger than the server's cache, or it is too long.",
        ));
    }
    Ok(possible)
}

pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<StartRequest>,
) -> Reply {
    let convert = conversion(&app, &viewer, &id, &body).await?;
    app.streams.start(&viewer, &id)?;
    let device = device(&body.device_info);
    let session =
        listening::start(&app.db, &viewer, &id, &device, &player(body.media_player.as_deref())).await?;
    describe(&app, &viewer, &session, convert).await
}

pub async fn session(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    if let Some(episode) = apps::open(&app.db, &viewer, &id).await? {
        return podcasts::describe(&app, &viewer, &episode, None).await;
    }
    describe(&app, &viewer, &listening::get(&app.db, &viewer, &id).await?, false).await
}

async fn describe(app: &Shared, viewer: &Viewer, session: &listening::Session, convert: bool) -> Reply {
    let item = items::get(&app.db.read, viewer, &session.edition_id).await?;
    let contents = items::contents(&app.db.read, &item).await?;
    let mut value = shape::session(&viewer.user_id, session, &item, Some(&contents));
    if convert {
        value["playMethod"] = json!(CONVERTED);
        value["audioTracks"] = json!([converted_track(&session.id, item.duration_ms)]);
    }
    Ok(Json(value))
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
    if let Some(session) = apps::open(&app.db, viewer, id).await? {
        return podcasts::sync(app, viewer, &session, position, listened).await;
    }
    let edition = listening::sync(&app.db, viewer, id, position, listened).await?;
    // Keeps its place while it plays. A report is never turned away: what it says happened.
    let _ = app.streams.claim(viewer, &edition);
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
    if let Some(episode) = apps::open(&app.db, &viewer, &id).await? {
        app.streams.release(&viewer, &episode.episode_id);
    } else if let Ok(book) = listening::get(&app.db, &viewer, &id).await {
        app.streams.release(&viewer, &book.edition_id);
    }
    listening::close(&app.db, &viewer, &id).await?;
    apps::close(&app.db, &viewer, &id).await?;
    Ok(DONE)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSession {
    id: String,
    library_item_id: Option<String>,
    episode_id: Option<String>,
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

/// The same for an episode: the stretch for the history, and the place it got to.
async fn take_episode(
    app: &Shared,
    viewer: &Viewer,
    session: &LocalSession,
    episode_id: &str,
    device: &Value,
) -> Result<bool> {
    let heard = Heard {
        id: &session.id,
        episode_id,
        device,
        day: session.date.as_deref().unwrap_or_default(),
        start_ms: millis(session.start_time),
        position_ms: millis(session.current_time),
        listened_ms: millis(session.time_listening),
        started_at: session.started_at,
        updated_at: session.updated_at,
    };
    let position = heard.position_ms.max(0);
    crate::podcasts::keep(&app.db, viewer, &heard).await?;
    let age = now_ms().saturating_sub(session.updated_at).max(0);
    let report = EpisodeReport::at(position, None, age);
    let saved = crate::podcasts::report(&app.db, viewer, episode_id, report).await?.position_ms == position;
    if saved {
        app.episode_changed(viewer, episode_id, Some(&session.id));
    }
    Ok(saved)
}

async fn take(app: &Shared, viewer: &Viewer, session: &LocalSession, device: &Value) -> Result<bool> {
    if let Some(episode) = session.episode_id.as_deref() {
        return take_episode(app, viewer, session, episode, device).await;
    }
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
    client: ClientInfo,
    method: Method,
    headers: HeaderMap,
) -> Reply<Response> {
    if let Some((viewer, session)) = apps::streaming(&app.db, &app.auth, &id).await? {
        if index != 1 {
            return Err(AppError::not_found("file_not_found", "That file does not exist.").into());
        }
        let response = crate::podcasts::stream(&app, &viewer, &session.episode_id, &headers).await?;
        return Ok(app.streams.claim(&viewer, &session.episode_id)?.over(response));
    }
    let (viewer, edition_id, file) = listening::track(&app.db, &app.auth, &id, index).await?;
    let held = app.streams.claim(&viewer, &edition_id)?;
    let asking = nodes::Asking { method: &method, headers: &headers, ip: client.ip };
    let file_id = listening::file_id(&app.db, &edition_id, index).await?;
    let access = Access::Listening(id);
    let wanted = Wanted { file: &file, file_id: &file_id, access, convert: None };
    if let Some(elsewhere) = nodes::hand_over(&app, &viewer, &asking, Some(&held), wanted) {
        return Ok(held.over(elsewhere));
    }
    Ok(held.over(delivery::serve(&app, file, "inline", &headers).await?))
}

/// Plays a file, or downloads it: some apps use this address for both, and nothing tells
/// them apart. Text needs permission to download, audio does not, as in the native API.
/// Audio counts as something playing only for an account that may not download, which can
/// have no other use for it.
pub async fn file(
    State(app): State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path((item, file)): Path<(String, String)>,
    client: ClientInfo,
    method: Method,
    headers: HeaderMap,
) -> Reply<Response> {
    if let Some(episode) = podcasts::file(&app, &viewer, &item, &file, &headers, false).await? {
        return Ok(episode);
    }
    let id = file;
    let file = catalog::file_location(&app.db.read, &viewer, &id).await?;
    let audio = delivery::content_type(&file.format).starts_with("audio/");
    let mut held = None;
    if !viewer.can_download() {
        if !audio {
            return Err(AppError::forbidden().into());
        }
        held = Some(app.streams.claim(&viewer, &catalog::edition_of_file(&app.db.read, &id).await?)?);
    } else if audio {
        held = Some(app.streams.joining(&viewer, &catalog::edition_of_file(&app.db.read, &id).await?));
    }
    let asking = nodes::Asking { method: &method, headers: &headers, ip: client.ip };
    // Only audio: a node sends nothing else.
    let elsewhere = audio
        .then(|| {
            let wanted = Wanted { file: &file, file_id: &id, access: Access::SignedIn, convert: None };
            nodes::hand_over(&app, &viewer, &asking, held.as_ref(), wanted)
        })
        .flatten();
    let response = match elsewhere {
        Some(elsewhere) => elsewhere,
        None => delivery::serve(&app, file, "inline", &headers).await?,
    };
    Ok(match held {
        Some(held) => held.over(response),
        None => response,
    })
}

pub async fn download(
    State(app): State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path((item, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Reply<Response> {
    if let Some(episode) = podcasts::file(&app, &viewer, &item, &file, &headers, true).await? {
        return Ok(episode);
    }
    let file = catalog::file_location(&app.db.read, &viewer, &file).await?;
    if !viewer.can_download() {
        return Err(AppError::forbidden().into());
    }
    Ok(delivery::serve(&app, file, "attachment", &headers).await?)
}

pub async fn ebook(
    app: State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path(id): Path<String>,
    client: ClientInfo,
    method: Method,
    headers: HeaderMap,
) -> Reply<Response> {
    let item = items::get(&app.db.read, &viewer, &id).await?;
    let (file, _) =
        item.ebook.ok_or_else(|| Plain(AppError::not_found("ebook_not_found", "This book has no ebook.")))?;
    self::file(app, MediaViewer(viewer), Path((id, file)), client, method, headers).await
}

pub async fn ebook_file(
    app: State<Shared>,
    viewer: MediaViewer,
    path: Path<(String, String)>,
    client: ClientInfo,
    method: Method,
    headers: HeaderMap,
) -> Reply<Response> {
    file(app, viewer, path, client, method, headers).await
}

#[derive(Deserialize)]
pub struct CoverRequest {
    width: Option<u32>,
}

/// Authenticate even conditional requests before checking the cached image.
pub async fn cover(
    State(app): State<Shared>,
    MediaViewer(viewer): MediaViewer,
    Path(id): Path<String>,
    Query(query): Query<CoverRequest>,
    headers: HeaderMap,
) -> Reply<Response> {
    let hash = match crate::podcasts::cover_hash(&app.db, &id).await {
        Ok(hash) => hash,
        Err(_) => items::cover_hash(&app.db.read, &viewer, &id).await?,
    };
    let size = if query.width.is_some_and(|w| w <= 400) { CoverSize::Small } else { CoverSize::Large };
    Ok(delivery::cover_image(&app, &hash, size, "private, no-cache", &headers).await?)
}
