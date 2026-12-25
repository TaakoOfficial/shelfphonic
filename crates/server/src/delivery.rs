//! Sends covers and media files, with byte ranges and caching. Whoever calls this has
//! already decided that the recipient may have them.

use axum::body::Body as HttpBody;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use shelfphonic_media::cover::{self, CoverSize};
use shelfphonic_storage::{ByteRange, ObjectKey, ObjectMeta, StorageError, StorageProvider};

use crate::App;
use crate::catalog;
use crate::error::{AppError, Result};
use crate::streams::Media;

pub async fn cover_image(
    app: &App,
    hash: &str,
    size: CoverSize,
    cache: &'static str,
    request: &HeaderMap,
) -> Result<Response> {
    let etag = format!("\"{hash}\"");
    if request.get(header::IF_NONE_MATCH).is_some_and(|v| v.as_bytes() == etag.as_bytes()) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response());
    }
    let bytes = match tokio::fs::read(cover::path(&app.config.covers_dir(), hash, size)).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::not_found(
                "cover_not_found",
                "This cover is missing. A full scan restores it.",
            ));
        }
        Err(e) => return Err(e.into()),
    };
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg".to_owned()),
        (header::CACHE_CONTROL, cache.to_owned()),
        (header::ETAG, etag),
    ];
    Ok((headers, bytes).into_response())
}

const WMA: &str = "audio/x-ms-wma";

/// Whether no browser or phone plays audio of this type as it is, so that it has to be
/// converted. Takes what [`content_type`] gives.
pub fn needs_conversion(content_type: &str) -> bool {
    content_type == WMA
}

pub fn content_type(format: &str) -> &'static str {
    match format {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "wma" => WMA,
        "epub" | "kepub" => "application/epub+zip",
        "pdf" => "application/pdf",
        "cbz" => "application/vnd.comicbook+zip",
        "cbr" => "application/vnd.comicbook-rar",
        "cb7" => "application/x-cb7",
        "mobi" => "application/x-mobipocket-ebook",
        "azw3" => "application/vnd.amazon.mobi8-ebook",
        "fb2" => "application/x-fictionbook+xml",
        "fbz" => "application/x-zip-compressed-fb2",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Requested {
    Whole,
    Part(ByteRange),
    Unsatisfiable,
}

/// Reads a single-range `Range` header. Anything else, including several ranges, gets
/// the whole file, as RFC 9110 allows.
pub(crate) fn parse_range(header: Option<&str>, size: u64) -> Requested {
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
pub(crate) fn disposition(kind: &str, name: &str) -> String {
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

pub fn storage_error(error: StorageError) -> AppError {
    match error {
        StorageError::NotFound => AppError::not_found("file_missing", "This file is no longer in storage."),
        StorageError::Unavailable(_) => AppError::storage_unavailable(),
        StorageError::Resting { retry_in, .. } => AppError::storage_resting(retry_in),
        other => AppError::internal(other),
    }
}

pub async fn serve(
    app: &App,
    file: catalog::FileLocation,
    kind: &str,
    request: &HeaderMap,
) -> Result<Response> {
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = ObjectKey::new(file.path.clone()).map_err(AppError::internal)?;
    let meta = storage.stat(&key).await.map_err(storage_error)?;
    let mut response =
        send(storage.as_ref(), &key, meta.size, &etag(&meta), &file.format, kind, request).await?;
    if response.status().is_success() {
        response.extensions_mut().insert(Media::file(&file, false));
    }
    Ok(response)
}

pub fn etag(meta: &ObjectMeta) -> String {
    format!("\"{:x}-{:x}\"", meta.size, meta.modified_ms)
}

/// One file of `size` bytes, with the headers that let it be fetched in parts.
pub async fn send(
    storage: &dyn StorageProvider,
    key: &ObjectKey,
    size: u64,
    etag: &str,
    format: &str,
    kind: &str,
    request: &HeaderMap,
) -> Result<Response> {
    let get = |name| request.get(name).and_then(|v: &HeaderValue| v.to_str().ok());

    let mut headers = HeaderMap::new();
    let mut set = |name, value: &str| -> Result<()> {
        headers.insert(name, HeaderValue::from_str(value).map_err(AppError::internal)?);
        Ok(())
    };
    set(header::ACCEPT_RANGES, "bytes")?;
    set(header::ETAG, etag)?;
    set(header::CACHE_CONTROL, "private, no-cache")?;

    // If-Range: a resumed download must not splice two versions of a file together.
    let range = get(header::RANGE).filter(|_| get(header::IF_RANGE).is_none_or(|v| v == etag));
    let (status, part) = match parse_range(range, size) {
        Requested::Whole if get(header::IF_NONE_MATCH) == Some(etag) => {
            return Ok((StatusCode::NOT_MODIFIED, headers).into_response());
        }
        Requested::Whole => (StatusCode::OK, None),
        Requested::Part(range) => (StatusCode::PARTIAL_CONTENT, Some(range)),
        Requested::Unsatisfiable => {
            set(header::CONTENT_RANGE, &format!("bytes */{}", size))?;
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response());
        }
    };
    set(header::CONTENT_TYPE, content_type(format))?;
    set(header::CONTENT_DISPOSITION, &disposition(kind, key.file_name()))?;
    let length = part.map_or(size, |r| r.end - r.start);
    set(header::CONTENT_LENGTH, &length.to_string())?;
    if let Some(range) = part {
        set(header::CONTENT_RANGE, &format!("bytes {}-{}/{}", range.start, range.end - 1, size))?;
    }
    let stream = storage.read(key, part).await.map_err(storage_error)?;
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
