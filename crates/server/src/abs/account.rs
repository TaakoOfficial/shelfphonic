use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};

use super::podcast_shape::LIBRARY;
use super::{API_VERSION, Reply, Shared, places, shape};
use crate::auth::extract::ClientInfo;
use crate::auth::{IssuedTokens, Viewer};
use crate::bookmarks;
use crate::catalog::items;
use crate::error::{AppError, Result};
use crate::podcasts::apps;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).filter(|v| !v.is_empty())
}

pub async fn status(State(app): State<Shared>) -> Reply {
    Ok(Json(json!({
        // Names the protocol, for apps that check it before signing in.
        "app": "audiobookshelf",
        "server": "Shelfphonic",
        "serverVersion": API_VERSION,
        "isInit": !app.auth.needs_setup().await?,
        "language": "en-us",
        "authMethods": ["local"],
        "authFormData": {},
    })))
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
}

pub async fn login(
    State(app): State<Shared>,
    client: ClientInfo,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> Reply {
    let tokens = app.auth.login_from_app(&body.username, &body.password, &client).await?;
    let wants_refresh = header(&headers, "x-return-tokens") == Some("true");
    signed_in(&app, tokens, wants_refresh).await
}

pub async fn refresh(State(app): State<Shared>, client: ClientInfo, headers: HeaderMap) -> Reply {
    let token = header(&headers, "x-refresh-token").ok_or_else(AppError::unauthorized)?;
    signed_in(&app, app.auth.refresh(token, &client).await?, true).await
}

async fn signed_in(app: &Shared, tokens: IssuedTokens, with_refresh: bool) -> Reply {
    // Not `authenticate`: using the new token here would count as the app having received it.
    let viewer = app.auth.viewer_of(&tokens.session_id).await?.ok_or_else(AppError::unauthorized)?;
    let mut session = describe(app, &viewer).await?;
    session["user"]["accessToken"] = json!(tokens.access);
    if with_refresh {
        session["user"]["refreshToken"] = json!(tokens.refresh);
    }
    Ok(Json(session))
}

pub async fn authorize(State(app): State<Shared>, viewer: Viewer) -> Reply {
    Ok(Json(describe(&app, &viewer).await?))
}

pub async fn logout(State(app): State<Shared>, headers: HeaderMap) -> Reply {
    if let Some(token) = header(&headers, "x-refresh-token") {
        app.auth.logout(token).await?;
    }
    Ok(Json(json!({ "redirect_url": null })))
}

/// Everything an app wants to know after signing in.
async fn describe(app: &Shared, viewer: &Viewer) -> Result<Value> {
    let libraries = items::libraries(&app.db.read, viewer).await?;
    let podcasts = apps::any(&app.db).await?.then_some(LIBRARY);
    Ok(json!({
        "user": user(app, viewer).await?,
        "userDefaultLibraryId": libraries.first().map(|l| l.id.as_str()).or(podcasts),
        "serverSettings": {
            "id": "server-settings",
            "version": API_VERSION,
            "language": "en-us",
            "dateFormat": "yyyy-MM-dd",
            "timeFormat": "HH:mm",
            "sortingIgnorePrefix": true,
            "sortingPrefixes": ["the", "a", "an"],
            "homeBookshelfView": 1,
            "bookshelfView": 1,
            "chromecastEnabled": false,
            "authActiveAuthMethods": ["local"],
            // Shelfphonic has no such settings. Strict clients refuse to sign in unless
            // these are present, so they say "off" or "nothing kept".
            "scannerFindCovers": false,
            "scannerCoverProvider": "",
            "scannerParseSubtitle": false,
            "scannerPreferMatchedMetadata": false,
            "scannerDisableWatcher": true,
            "storeCoverWithItem": false,
            "storeMetadataWithItem": false,
            "metadataFileFormat": "json",
            "rateLimitLoginRequests": 0,
            "rateLimitLoginWindow": 0,
            "backupSchedule": false,
            "backupsToKeep": 0,
            "maxBackupSize": 0,
            "loggerDailyLogsToKeep": 0,
            "loggerScannerLogsToKeep": 0,
            "logLevel": 2,
        },
        "ereaderDevices": [],
        "Source": "shelfphonic",
    }))
}

pub async fn user(app: &Shared, viewer: &Viewer) -> Result<Value> {
    let (progress, bookmarks, libraries) = tokio::try_join!(
        places::all(app, viewer),
        bookmarks::list(&app.db, viewer, None),
        items::libraries(&app.db.read, viewer),
    )?;
    // An empty list means "all of them".
    let mut accessible: Vec<&str> = vec![];
    if !viewer.sees_all_libraries() {
        accessible.extend(libraries.iter().map(|l| l.id.as_str()));
        // Podcasts are everyone's.
        if apps::any(&app.db).await? {
            accessible.push(LIBRARY);
        }
    }
    Ok(json!({
        "id": viewer.user_id,
        "username": viewer.username,
        "email": null,
        "type": if viewer.is_admin() { "admin" } else { "user" },
        "mediaProgress": progress,
        "seriesHideFromContinueListening": [],
        "bookmarks": bookmarks.iter().map(shape::bookmark).collect::<Vec<_>>(),
        "isActive": true,
        "isLocked": false,
        "lastSeen": null,
        "createdAt": viewer.created_at,
        "permissions": shape::permissions(viewer),
        "librariesAccessible": accessible,
        "itemTagsSelected": [],
        "hasOpenIDLink": false,
    }))
}
