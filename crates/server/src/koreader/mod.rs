//! KOReader's progress sync protocol, written from the client it publishes
//! (`plugins/kosync.koplugin`) and the documentation of its sync server. It only keeps and
//! returns places: no accounts are made here, and only KOReader passwords open it. See
//! docs/decisions/0021-koreader-sync.md.

mod files;
mod places;

pub use files::work;
pub use places::forget;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::App;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::error::AppError;

type Shared = Arc<App>;

/// A push or a pull for each page turned would be far fewer than this. It bounds what one
/// password can make the server do, while letting a queue kept offline drain.
const PER_MINUTE: u32 = 120;
const MAX_BODY: usize = 16 * 1024;
const MAX_DOCUMENT: usize = 64;
const MAX_PROGRESS: usize = 1000;
const MAX_DEVICE: usize = 100;

#[derive(Default)]
pub struct Sync {
    /// Wakes the worker that identifies ebooks.
    pub waiting: Arc<Notify>,
    requests: Mutex<HashMap<String, (u32, Instant)>>,
}

impl Sync {
    /// One entry for each account with a KOReader password, so it needs no clearing.
    fn allow(&self, user_id: &str) -> bool {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = requests.entry(user_id.to_owned()).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= Duration::from_secs(60) {
            *entry = (0, Instant::now());
        }
        entry.0 = entry.0.saturating_add(1);
        entry.0 <= PER_MINUTE
    }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/kosync/users/create", post(register))
        .route("/kosync/users/auth", get(authorize))
        .route("/kosync/syncs/progress", put(update))
        .route("/kosync/syncs/progress/{document}", get(progress))
        .route("/kosync/healthcheck", get(|| async { Json(json!({ "state": "OK" })) }))
        // Without this the web app's page would answer, which KOReader doesn't understand.
        .route("/kosync", any(unknown))
        .route("/kosync/{*rest}", any(unknown))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

/// A refusal in the shape KOReader shows: a number and a sentence.
struct Refusal(StatusCode, u32, String);

impl From<AppError> for Refusal {
    fn from(error: AppError) -> Self {
        let status = error.status();
        let code = if status == StatusCode::UNAUTHORIZED { 2001 } else { 2000 };
        Self(status, code, error.to_string())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "code": self.1, "message": self.2 }))).into_response()
    }
}

fn invalid(message: &str) -> Refusal {
    Refusal(StatusCode::FORBIDDEN, 2003, message.to_owned())
}

fn private(value: Value) -> Response {
    ([(header::CACHE_CONTROL, "private, no-store")], Json(value)).into_response()
}

/// Someone whose KOReader sent their name and the MD5 of a KOReader password.
struct Device(Viewer);

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    // Usernames need not be ASCII.
    std::str::from_utf8(headers.get(name)?.as_bytes()).ok().filter(|v| v.len() <= 256)
}

impl FromRequestParts<Shared> for Device {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Refusal> {
        let (Some(username), Some(key)) =
            (text(&parts.headers, "x-auth-user"), text(&parts.headers, "x-auth-key"))
        else {
            return Err(AppError::unauthorized().into());
        };
        let (username, key) = (username.to_owned(), key.to_owned());
        let Ok(client) = ClientInfo::from_request_parts(parts, app).await;
        let viewer = app.auth.authenticate_koreader(&username, &key, &client).await?;
        if !app.koreader.allow(&viewer.user_id) {
            let wait = "Too many requests. Try again in a minute.".to_owned();
            return Err(Refusal(StatusCode::TOO_MANY_REQUESTS, 2000, wait));
        }
        Ok(Self(viewer))
    }
}

/// KOReader offers to register. Accounts are made by the administrator, not from here.
async fn register() -> Refusal {
    let how = "Sign in instead. Use your Shelfphonic username and a KOReader password, made under \
               Settings, Reading apps.";
    Refusal(StatusCode::PAYMENT_REQUIRED, 2005, how.to_owned())
}

async fn authorize(Device(_): Device) -> Response {
    private(json!({ "authorized": "OK" }))
}

#[derive(Deserialize)]
struct Update {
    document: String,
    progress: Value,
    percentage: f64,
    device: String,
    #[serde(default)]
    device_id: Option<String>,
}

/// KOReader's identifiers are hex digests; the official server takes this much.
fn is_document(value: &str) -> bool {
    (1..=MAX_DOCUMENT).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

async fn update(State(app): State<Shared>, Device(viewer): Device, body: Bytes) -> Result<Response, Refusal> {
    let update: Update = serde_json::from_slice(&body).map_err(|_| invalid("Invalid request"))?;
    let progress = match update.progress {
        Value::String(text) => text,
        Value::Number(number) => number.to_string(),
        _ => return Err(invalid("Invalid request")),
    };
    let device_id = update.device_id.unwrap_or_default();
    if !is_document(&update.document)
        || progress.len() > MAX_PROGRESS
        || !(0.0..=1.0).contains(&update.percentage)
        || update.device.len() > MAX_DEVICE
        || device_id.len() > MAX_DEVICE
    {
        return Err(invalid("Invalid request"));
    }
    let document = update.document.clone();
    let report = places::Report {
        document: update.document,
        progress,
        percentage: update.percentage,
        device: update.device,
        device_id,
    };
    let at = places::report(&app, &viewer, report).await?;
    Ok(private(json!({ "document": document, "timestamp": at / 1000 })))
}

async fn progress(
    State(app): State<Shared>,
    Device(viewer): Device,
    Path(document): Path<String>,
) -> Result<Response, Refusal> {
    if !is_document(&document) {
        return Err(invalid("Invalid request"));
    }
    let Some(place) = places::latest(&app.db, &viewer, &document).await? else {
        app.koreader.waiting.notify_one();
        return Ok(private(json!({})));
    };
    Ok(private(json!({
        "document": document,
        "progress": place.progress,
        "percentage": place.percentage,
        "device": place.device,
        "device_id": place.device_id,
        "timestamp": place.updated_at / 1000,
    })))
}

async fn unknown() -> Refusal {
    Refusal(StatusCode::NOT_FOUND, 2000, "There is no such address.".to_owned())
}
