use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use shelfphonic_media::cover::CoverSize;
use utoipa::{IntoParams, ToSchema};

use super::{Path, Query, Shared};
use crate::auth::Viewer;
use crate::catalog;
use crate::delivery::{content_type, cover_image, serve};
use crate::error::{AppError, ErrorBody, Result};
use crate::transcode;

#[derive(Debug, Default, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum SizeParam {
    /// At most 400 pixels wide.
    #[default]
    Small,
    /// At most 1200 pixels wide.
    Large,
}

#[derive(Deserialize, IntoParams)]
pub struct CoverQuery {
    #[param(inline)]
    size: Option<SizeParam>,
    /// The cover's `version`. With it, the response can be cached for good.
    v: Option<String>,
}

#[derive(Deserialize, IntoParams)]
pub struct ConvertQuery {
    /// Where in the file to begin.
    start_ms: Option<i64>,
}

/// Play an audio file as MP3, converted as it is sent, for a player that can't play it.
///
/// There are no byte ranges: to seek, ask again from another point.
#[utoipa::path(get, path = "/files/{id}/converted", tag = "files", params(("id" = String, Path), ConvertQuery),
    responses((status = 200, content_type = "audio/mpeg"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn converted(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ConvertQuery>,
) -> Result<Response> {
    let file = catalog::file_location(&app.db.read, &viewer, &id).await?;
    if !content_type(&file.format).starts_with("audio/") {
        return Err(AppError::invalid("not_audio", "Only audio files can be played."));
    }
    let held = app.streams.claim(&viewer, &catalog::edition_of_file(&app.db.read, &id).await?)?;
    Ok(held.over(transcode::serve(&app, file, query.start_ms.unwrap_or(0)).await?))
}

/// A book's cover
#[utoipa::path(get, path = "/works/{id}/cover", tag = "files", params(("id" = String, Path), CoverQuery),
    responses((status = 200, content_type = "image/jpeg"), (status = 404, body = ErrorBody)))]
pub async fn cover(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<CoverQuery>,
) -> Result<Response> {
    let hash = catalog::cover_hash(&app.db.read, &viewer, &id).await?;
    let size = match query.size.unwrap_or_default() {
        SizeParam::Small => CoverSize::Small,
        SizeParam::Large => CoverSize::Large,
    };
    // Private: a shared cache must not hand one person's covers to another.
    let cache = if query.v.as_deref() == Some(hash.as_str()) {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    cover_image(&app, &hash, size, cache, &HeaderMap::new()).await
}

/// Download a media file. Supports byte ranges.
#[utoipa::path(get, path = "/files/{id}/content", tag = "files", params(("id" = String, Path)),
    responses((status = 200, content_type = "application/octet-stream"),
              (status = 206, content_type = "application/octet-stream"),
              (status = 403, body = ErrorBody), (status = 404, body = ErrorBody), (status = 416),
              (status = 503, body = ErrorBody)))]
pub async fn content(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    request: HeaderMap,
) -> Result<Response> {
    let file = catalog::file_location(&app.db.read, &viewer, &id).await?;
    if !viewer.can_download() {
        return Err(AppError::forbidden());
    }
    serve(&app, file, "attachment", &request).await
}

/// Download every file of an edition as one ZIP, made while it is sent.
///
/// The length isn't known beforehand and there are no byte ranges. A download that fails part
/// way ends early. Four can run at once.
#[utoipa::path(get, path = "/editions/{id}/download", tag = "files", params(("id" = String, Path)),
    responses((status = 200, content_type = "application/zip"), (status = 403, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn archive(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<Response> {
    let (title, files) = catalog::edition_files(&app.db.read, &viewer, &id).await?;
    if !viewer.can_download() {
        return Err(AppError::forbidden());
    }
    crate::archive::serve(&app, &title, files).await
}

/// Play an audio file. Needs no download permission. Supports byte ranges.
#[utoipa::path(get, path = "/files/{id}/stream", tag = "files", params(("id" = String, Path)),
    responses((status = 200, content_type = "audio/*"), (status = 206, content_type = "audio/*"),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody), (status = 416),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn stream(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    request: HeaderMap,
) -> Result<Response> {
    let file = catalog::file_location(&app.db.read, &viewer, &id).await?;
    if !content_type(&file.format).starts_with("audio/") {
        return Err(AppError::invalid("not_audio", "Only audio files can be played."));
    }
    let held = app.streams.claim(&viewer, &catalog::edition_of_file(&app.db.read, &id).await?)?;
    Ok(held.over(serve(&app, file, "inline", &request).await?))
}
