//! A person's own fonts for reading. Any account may keep some; each sees only its own.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa::IntoParams;

use super::{Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::error::{ErrorBody, Result};
use crate::fonts::{self, Font, MAX_BYTES};

/// Opened by itself, a font file may do nothing.
const SEALED: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct FontQuery {
    /// What to call it, up to 80 characters.
    name: String,
}

/// Your fonts
#[utoipa::path(get, path = "/fonts", tag = "fonts", responses((status = 200, body = [Font])))]
pub async fn list(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Font>>> {
    fonts::list(&app.db, &viewer).await.map(Private)
}

/// Add a font
///
/// The body is the file itself: TrueType, OpenType, WOFF or WOFF2, 5 MB at most. Ten can be kept.
#[utoipa::path(post, path = "/fonts", tag = "fonts", params(FontQuery),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 200, body = Font), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<FontQuery>,
    // Taken raw, so the size limit for JSON does not apply; this one does.
    body: axum::body::Body,
) -> Result<Private<Font>> {
    let data = axum::body::to_bytes(body, MAX_BYTES).await.map_err(|_| fonts::too_large())?;
    crate::instance::usage::check_room(&app, data.len() as u64).await?;
    fonts::add(&app.db, &viewer, &query.name, data.into()).await.map(Private)
}

/// One of your fonts, to read with
#[utoipa::path(get, path = "/fonts/{id}/file", tag = "fonts", params(("id" = String, Path)),
    responses((status = 200, content_type = "font/ttf"), (status = 404, body = ErrorBody)))]
pub async fn file(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<Response> {
    let (format, data) = fonts::file(&app.db, &viewer, &id).await?;
    let headers = [
        (header::CONTENT_TYPE, format!("font/{format}")),
        (header::CONTENT_SECURITY_POLICY, SEALED.to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"font.{format}\"")),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((headers, data).into_response())
}

/// Remove one of your fonts
#[utoipa::path(delete, path = "/fonts/{id}", tag = "fonts", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn remove(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    fonts::remove(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
