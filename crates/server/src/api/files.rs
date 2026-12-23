use axum::body::Body as HttpBody;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use shelfphonic_media::cover::{self, CoverSize};
use shelfphonic_storage::{ByteRange, ObjectKey, StorageError};
use utoipa::{IntoParams, ToSchema};

use super::{Path, Query, Shared};
use crate::auth::Viewer;
use crate::catalog;
use crate::error::{AppError, ErrorBody, Result};
use crate::scanner::open_storage;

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
    let bytes = match tokio::fs::read(cover::path(&app.config.covers_dir(), &hash, size)).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::not_found(
                "cover_not_found",
                "This cover is missing. A full scan restores it.",
            ));
        }
        Err(e) => return Err(e.into()),
    };
    // Private: a shared cache must not hand one person's covers to another.
    let cache = if query.v.as_deref() == Some(hash.as_str()) {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, cache)], bytes).into_response())
}

fn content_type(format: &str) -> &'static str {
    match format {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "epub" | "kepub" => "application/epub+zip",
        "pdf" => "application/pdf",
        "mobi" => "application/x-mobipocket-ebook",
        "fb2" => "application/x-fictionbook+xml",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, PartialEq)]
enum Requested {
    Whole,
    Part(ByteRange),
    Unsatisfiable,
}

/// Reads a single-range `Range` header. Anything else, including several ranges, gets
/// the whole file, as RFC 9110 allows.
fn parse_range(header: Option<&str>, size: u64) -> Requested {
    let Some((start, end)) = header
        .and_then(|h| h.strip_prefix("bytes="))
        .filter(|h| !h.contains(','))
        .and_then(|h| h.trim().split_once('-'))
    else {
        return Requested::Whole;
    };
    let range = match (start.parse::<u64>().ok(), end.parse::<u64>().ok()) {
        (Some(start), Some(last)) if last >= start => {
            ByteRange { start, end: last.saturating_add(1).min(size) }
        }
        (Some(start), None) if end.is_empty() => ByteRange { start, end: size },
        // "bytes=-500" is the last 500 bytes.
        (None, Some(0)) if start.is_empty() => return Requested::Unsatisfiable,
        (None, Some(count)) if start.is_empty() => ByteRange { start: size.saturating_sub(count), end: size },
        _ => return Requested::Whole,
    };
    if range.start >= size { Requested::Unsatisfiable } else { Requested::Part(range) }
}

/// RFC 5987 encoding, so any file name survives.
fn disposition(kind: &str, name: &str) -> String {
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("{kind}; filename*=UTF-8''{encoded}")
}

fn storage_error(error: StorageError) -> AppError {
    match error {
        StorageError::NotFound => AppError::not_found("file_missing", "This file is no longer in storage."),
        StorageError::Unavailable(_) => AppError::storage_unavailable(),
        other => AppError::internal(other),
    }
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
    serve(file, "attachment", &request).await
}

/// Play an audio file. Needs no download permission. Supports byte ranges.
#[utoipa::path(get, path = "/files/{id}/stream", tag = "files", params(("id" = String, Path)),
    responses((status = 200, content_type = "audio/*"), (status = 206, content_type = "audio/*"),
              (status = 404, body = ErrorBody), (status = 416), (status = 422, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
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
    serve(file, "inline", &request).await
}

async fn serve(file: catalog::FileLocation, kind: &str, request: &HeaderMap) -> Result<Response> {
    let storage = open_storage(&file.provider, &file.root).map_err(storage_error)?;
    let key = ObjectKey::new(file.path).map_err(AppError::internal)?;
    let meta = storage.stat(&key).await.map_err(storage_error)?;
    let etag = format!("\"{:x}-{:x}\"", meta.size, meta.modified_ms);
    let get = |name| request.get(name).and_then(|v: &HeaderValue| v.to_str().ok());

    let mut headers = HeaderMap::new();
    let mut set = |name, value: &str| -> Result<()> {
        headers.insert(name, HeaderValue::from_str(value).map_err(AppError::internal)?);
        Ok(())
    };
    set(header::ACCEPT_RANGES, "bytes")?;
    set(header::ETAG, &etag)?;
    set(header::CACHE_CONTROL, "private, no-cache")?;

    // If-Range: a resumed download must not splice two versions of a file together.
    let range = get(header::RANGE).filter(|_| get(header::IF_RANGE).is_none_or(|v| v == etag));
    let (status, part) = match parse_range(range, meta.size) {
        Requested::Whole if get(header::IF_NONE_MATCH) == Some(etag.as_str()) => {
            return Ok((StatusCode::NOT_MODIFIED, headers).into_response());
        }
        Requested::Whole => (StatusCode::OK, None),
        Requested::Part(range) => (StatusCode::PARTIAL_CONTENT, Some(range)),
        Requested::Unsatisfiable => {
            set(header::CONTENT_RANGE, &format!("bytes */{}", meta.size))?;
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response());
        }
    };
    set(header::CONTENT_TYPE, content_type(&file.format))?;
    set(header::CONTENT_DISPOSITION, &disposition(kind, key.file_name()))?;
    let length = part.map_or(meta.size, |r| r.end - r.start);
    set(header::CONTENT_LENGTH, &length.to_string())?;
    if let Some(range) = part {
        set(header::CONTENT_RANGE, &format!("bytes {}-{}/{}", range.start, range.end - 1, meta.size))?;
    }
    let stream = storage.read(&key, part).await.map_err(storage_error)?;
    Ok((status, headers, HttpBody::from_stream(stream)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let part = |start, end| Requested::Part(ByteRange { start, end });
        assert_eq!(parse_range(None, 100), Requested::Whole);
        assert_eq!(parse_range(Some("bytes=0-9"), 100), part(0, 10));
        assert_eq!(parse_range(Some("bytes=90-"), 100), part(90, 100));
        assert_eq!(parse_range(Some("bytes=-10"), 100), part(90, 100));
        assert_eq!(parse_range(Some("bytes=-500"), 100), part(0, 100));
        assert_eq!(parse_range(Some("bytes=50-999"), 100), part(50, 100));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Requested::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), Requested::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Requested::Unsatisfiable);
        for odd in ["bytes=9-1", "bytes=0-1,5-6", "bytes=a-b", "bytes=-", "items=0-1", "bytes=5-x"] {
            assert_eq!(parse_range(Some(odd), 100), Requested::Whole, "{odd}");
        }
    }

    #[test]
    fn file_names_cannot_break_the_header() {
        assert_eq!(
            disposition("attachment", "a\"\r\nb é.mp3"),
            "attachment; filename*=UTF-8''a%22%0D%0Ab%20%C3%A9.mp3"
        );
    }
}
