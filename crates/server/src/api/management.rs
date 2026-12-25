//! For whoever hosts this server, under `/management/v1`. Off unless a management token is
//! configured, and reached with nothing but that token: no account, session or API key.
//! See docs/decisions/0043-hosting-management.md and docs/api.

use crate::db;
use axum::extract::{DefaultBodyLimit, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::secrets_match;
use crate::backups::{self, Snapshot};
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::instance::usage::{Usage, usage};
use crate::instance::{Branding, Limits, MAX_LOGO_BYTES, Suspension};

/// A caller who holds the management token.
struct Operator;

impl FromRequestParts<Shared> for Operator {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Response> {
        let Some(token) = &app.config.management_token else {
            return Err(StatusCode::NOT_FOUND.into_response());
        };
        let given = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        if !given.is_some_and(|given| secrets_match(token, given)) {
            tracing::warn!("a management request without the right token was refused");
            let challenge = [(header::WWW_AUTHENTICATE, "Bearer")];
            return Err((challenge, AppError::unauthorized()).into_response());
        }
        Ok(Self)
    }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/status", get(status))
        .route("/limits", get(limits).put(set_limits))
        .route("/suspend", post(suspend))
        .route("/reactivate", post(reactivate))
        .route("/branding", get(branding).put(set_branding))
        .route(
            "/branding/logo",
            put(set_logo).delete(remove_logo).layer(DefaultBodyLimit::max(MAX_LOGO_BYTES)),
        )
        .route("/backups", get(list_backups).post(take_backup))
        .route("/backups/{name}", get(fetch_backup))
        .fallback(|| async { StatusCode::NOT_FOUND })
}

#[derive(Serialize)]
struct Checks {
    database: bool,
    /// Library folders that couldn't be reached at their last scan.
    storage_offline: i64,
    ffmpeg: bool,
    /// The newest verified snapshot in the data folder.
    last_backup_at: Option<i64>,
    /// Scheduled backups that failed since the server started.
    backup_failures: u64,
}

#[derive(Serialize)]
struct Status {
    version: &'static str,
    uptime_seconds: i64,
    /// The database answers, and every library folder could be reached.
    healthy: bool,
    suspension: Option<Suspension>,
    checks: Checks,
    usage: Usage,
    limits: Limits,
}

async fn status(State(app): State<Shared>, _: Operator) -> Result<Private<Status>> {
    let written = db::query("DELETE FROM jobs WHERE 1 = 0").execute(&app.db.write).await.is_ok();
    let storage_offline: i64 =
        db::query_scalar("SELECT COUNT(*) FROM storage_locations WHERE status = 'offline'")
            .fetch_one(&app.db.read)
            .await?;
    let settings = app.instance.settings();
    let usage = usage(&app).await?;
    let newest = backups::list(&app).await.map_err(AppError::internal)?.first().map(|s| s.created_at);
    let checks = Checks {
        database: written,
        storage_offline,
        ffmpeg: app.audio_tools().available().await,
        last_backup_at: newest,
        backup_failures: app.backups.failures.load(std::sync::atomic::Ordering::Relaxed),
    };
    Ok(Private(Status {
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: (now_ms() - app.started_at) / 1000,
        healthy: checks.database && checks.storage_offline == 0,
        suspension: settings.suspension.clone(),
        checks,
        usage,
        limits: settings.limits,
    }))
}

async fn limits(State(app): State<Shared>, _: Operator) -> Private<Limits> {
    Private(app.instance.settings().limits)
}

/// Replaces every limit: one that is left out is taken away.
async fn set_limits(
    State(app): State<Shared>,
    _: Operator,
    Body(limits): Body<Limits>,
) -> Result<Private<Limits>> {
    app.instance.set_limits(limits).await?;
    audit::record(&app.db, None, "instance.limits_changed", None, None).await;
    Ok(Private(limits))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct SuspendRequest {
    /// Shown to whoever tries to use the server.
    message: Option<String>,
}

async fn suspend(
    State(app): State<Shared>,
    _: Operator,
    Body(body): Body<SuspendRequest>,
) -> Result<Private<Value>> {
    app.instance.suspend(body.message.as_deref()).await?;
    app.jobs.hold().await;
    audit::record(&app.db, None, "instance.suspended", None, None).await;
    Ok(Private(json!({ "suspension": app.instance.settings().suspension })))
}

async fn reactivate(State(app): State<Shared>, _: Operator) -> Result<Private<Value>> {
    app.instance.reactivate().await?;
    app.jobs.wake();
    audit::record(&app.db, None, "instance.reactivated", None, None).await;
    Ok(Private(json!({ "suspension": null })))
}

#[derive(Serialize)]
struct BrandingReport {
    #[serde(flatten)]
    branding: Branding,
    logo_version: Option<String>,
}

fn branding_of(app: &Shared) -> Private<BrandingReport> {
    let settings = app.instance.settings();
    Private(BrandingReport { branding: settings.branding.clone(), logo_version: settings.logo_hash.clone() })
}

async fn branding(State(app): State<Shared>, _: Operator) -> Private<BrandingReport> {
    branding_of(&app)
}

/// Replaces the name, colour and support address. The logo is set on its own.
async fn set_branding(
    State(app): State<Shared>,
    _: Operator,
    Body(body): Body<Branding>,
) -> Result<Private<BrandingReport>> {
    app.instance.set_branding(body).await?;
    audit::record(&app.db, None, "instance.branding_changed", None, None).await;
    Ok(branding_of(&app))
}

/// The body is a PNG or JPEG. It is decoded and written out again, so that only a picture is
/// ever kept and served.
async fn set_logo(
    State(app): State<Shared>,
    _: Operator,
    body: axum::body::Bytes,
) -> Result<Private<BrandingReport>> {
    let png = tokio::task::spawn_blocking(move || shelfphonic_media::cover::logo(&body))
        .await
        .map_err(AppError::internal)?
        .map_err(|_| AppError::invalid("invalid_logo", "Send a PNG or JPEG picture."))?;
    app.instance.set_logo(Some(png)).await?;
    audit::record(&app.db, None, "instance.branding_changed", None, None).await;
    Ok(branding_of(&app))
}

async fn remove_logo(State(app): State<Shared>, _: Operator) -> Result<StatusCode> {
    app.instance.set_logo(None).await?;
    audit::record(&app.db, None, "instance.branding_changed", None, None).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_backups(State(app): State<Shared>, _: Operator) -> Result<Private<Vec<Snapshot>>> {
    backups::list(&app).await.map(Private).map_err(AppError::internal)
}

/// Takes a verified snapshot of the database now.
async fn take_backup(State(app): State<Shared>, _: Operator) -> Result<Json<Snapshot>> {
    let snapshot =
        backups::take(&app).await.map_err(|e| AppError::internal(format_args!("backup: {e:#}")))?;
    audit::record(&app.db, None, "instance.backup_taken", None, None).await;
    Ok(Json(snapshot))
}

/// A snapshot holds every account. Whoever holds the token is trusted with that already.
async fn fetch_backup(State(app): State<Shared>, _: Operator, Path(name): Path<String>) -> Result<Response> {
    let missing = || AppError::not_found("backup_not_found", "There is no such backup.");
    let path = backups::path_of(&app, &name).await.map_err(AppError::internal)?.ok_or_else(missing)?;
    let file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    let pieces = futures::stream::try_unfold(file, |mut file| async move {
        let mut piece = bytes::BytesMut::with_capacity(64 * 1024);
        let read = tokio::io::AsyncReadExt::read_buf(&mut file, &mut piece).await?;
        Ok::<_, std::io::Error>((read > 0).then(|| (piece.freeze(), file)))
    });
    audit::record(&app.db, None, "instance.backup_fetched", None, None).await;
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_LENGTH, length.to_string()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
    ];
    Ok((headers, axum::body::Body::from_stream(pieces)).into_response())
}
