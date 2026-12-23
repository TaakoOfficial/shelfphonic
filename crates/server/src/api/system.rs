use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;
use shelfphonic_media::audio::AudioTools;
use utoipa::ToSchema;

use super::{Path, Private, Shared};
use crate::auth::extract::Admin;
use crate::db::now_ms;
use crate::error::{ErrorBody, Result};
use crate::jobs::Job;

/// Answers 200 once the database can be read and written.
pub async fn ready(State(app): State<Shared>) -> (StatusCode, &'static str) {
    let read = sqlx::query("SELECT 1 FROM users LIMIT 1").execute(&app.db.read).await;
    // Takes and releases the write lock without changing anything.
    let write = sqlx::query("DELETE FROM jobs WHERE 0").execute(&app.db.write).await;
    match (read, write) {
        (Ok(_), Ok(_)) => (StatusCode::OK, "ready"),
        (read, write) => {
            tracing::error!(?read, ?write, "not ready");
            (StatusCode::SERVICE_UNAVAILABLE, "database unavailable")
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct SystemInfo {
    version: &'static str,
    uptime_seconds: i64,
    database_bytes: u64,
    /// Without FFmpeg, audiobooks can't be scanned.
    ffmpeg_available: bool,
}

/// Version and health of the server
#[utoipa::path(get, path = "/system", tag = "system", responses((status = 200, body = SystemInfo)))]
pub async fn info(State(app): State<Shared>, _: Admin) -> Result<Private<SystemInfo>> {
    let tools = AudioTools { ffprobe: app.config.ffprobe.clone(), ffmpeg: app.config.ffmpeg.clone() };
    Ok(Private(SystemInfo {
        version: env!("CARGO_PKG_VERSION"),
        uptime_seconds: (now_ms() - app.started_at) / 1000,
        database_bytes: tokio::fs::metadata(app.config.database_path()).await?.len(),
        ffmpeg_available: tools.available().await,
    }))
}

/// The 50 most recent scans
#[utoipa::path(get, path = "/jobs", tag = "system", responses((status = 200, body = [Job])))]
pub async fn list_jobs(State(app): State<Shared>, _: Admin) -> Result<Private<Vec<Job>>> {
    app.jobs.list().await.map(Private)
}

/// One scan
#[utoipa::path(get, path = "/jobs/{id}", tag = "system", params(("id" = String, Path)),
    responses((status = 200, body = Job), (status = 404, body = ErrorBody)))]
pub async fn get_job(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Job>> {
    app.jobs.get(&id).await.map(Private)
}

/// Stop a scan. Books already stored are kept.
#[utoipa::path(post, path = "/jobs/{id}/cancel", tag = "system", params(("id" = String, Path)),
    responses((status = 200, body = Job), (status = 404, body = ErrorBody)))]
pub async fn cancel_job(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Job>> {
    app.jobs.cancel(&id).await.map(Private)
}

/// Pause a scan
#[utoipa::path(post, path = "/jobs/{id}/pause", tag = "system", params(("id" = String, Path)),
    responses((status = 200, body = Job), (status = 404, body = ErrorBody)))]
pub async fn pause_job(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Job>> {
    app.jobs.pause(&id).await.map(Private)
}

/// Continue a paused scan
#[utoipa::path(post, path = "/jobs/{id}/resume", tag = "system", params(("id" = String, Path)),
    responses((status = 200, body = Job), (status = 404, body = ErrorBody)))]
pub async fn resume_job(State(app): State<Shared>, _: Admin, Path(id): Path<String>) -> Result<Private<Job>> {
    app.jobs.resume(&id).await.map(Private)
}
