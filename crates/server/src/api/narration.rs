//! Read-along: the times a book's media overlay gives, and the recordings they are for.
//! See docs/decisions/0048-read-along.md.
//!
//! The permission is the one for reading. The recordings are played, so they also take one of
//! the account's places, as other audio does.

use std::io::SeekFrom;
use std::path::PathBuf;

use axum::body::Body as HttpBody;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Serialize;
use shelfphonic_media::overlay::{self, Recording};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use utoipa::ToSchema;

use super::reading::{BookFormat, ResourceQuery, SEALED, SEND, book, local, no_entry, parse, turn};
use super::{Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::catalog::FileLocation;
use crate::delivery::{Requested, parse_range};
use crate::error::{AppError, ErrorBody, Result};
use crate::streams::Media;

const PIECE: usize = 64 * 1024;
/// The most of a compressed recording given for one range. Players ask again for more.
const WINDOW: u64 = 2 * 1024 * 1024;

#[derive(Debug, Serialize, ToSchema)]
pub struct BookClip {
    /// The element of the chapter that is read, or null if the book only names the chapter.
    pub anchor: Option<String>,
    /// Ask for the recording with this from `/editions/{id}/book/audio`.
    pub audio: String,
    pub start_ms: u64,
    /// Null: to the end of the recording.
    pub end_ms: Option<u64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BookNarration {
    /// In the order they are read. Empty for a chapter without a media overlay.
    pub clips: Vec<BookClip>,
}

/// An EPUB, which alone among the formats can hold a media overlay.
async fn narrated(app: &Shared, viewer: &Viewer, id: &str) -> Result<Option<FileLocation>> {
    let file = book(app, viewer, id, BookFormat::Epub).await?;
    Ok(matches!(file.format.as_str(), "epub" | "kepub").then_some(file))
}

/// When each part of a chapter is read aloud, as an EPUB's media overlay says
#[utoipa::path(get, path = "/editions/{id}/book/narration", tag = "reading",
    params(("id" = String, Path), ResourceQuery),
    responses((status = 200, body = BookNarration), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn narration(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ResourceQuery>,
) -> Result<Private<BookNarration>> {
    let Some(file) = narrated(&app, &viewer, &id).await? else {
        return Ok(Private(BookNarration { clips: Vec::new() }));
    };
    let path = local(&app, file).await?;
    let turn = turn(&app).await?;
    let (found, _turn) = parse(path, move |path| {
        let found = overlay::narration(path, &query.path)?;
        Ok((found, turn))
    })
    .await?;
    let clips = found
        .unwrap_or_default()
        .into_iter()
        .map(|c| BookClip { anchor: c.anchor, audio: c.audio, start_ms: c.start_ms, end_ms: c.end_ms })
        .collect();
    Ok(Private(BookNarration { clips }))
}

/// A recording a media overlay reads from. Supports byte ranges; for a recording that is
/// compressed inside the book, one answer may hold less than the range asked for.
#[utoipa::path(get, path = "/editions/{id}/book/audio", tag = "reading",
    params(("id" = String, Path), ResourceQuery),
    responses((status = 200, content_type = "audio/*"), (status = 206, content_type = "audio/*"),
              (status = 404, body = ErrorBody), (status = 409, body = ErrorBody), (status = 416),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn audio(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ResourceQuery>,
    request: HeaderMap,
) -> Result<Response> {
    let file = narrated(&app, &viewer, &id).await?.ok_or_else(no_entry)?;
    let held = app.streams.claim(&viewer, &id)?;
    let mut media = Media::file(&file, false);
    let path = local(&app, file).await?;
    let name = query.path.clone();
    let turn = turn(&app).await?;
    let (found, turn) = parse(path.clone(), move |path| {
        let found = overlay::recording(path, &name)?;
        Ok((found, turn))
    })
    .await?;
    let recording = found.ok_or_else(no_entry)?;
    media.format = query.path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let mut response = send(path, query.path, recording, turn, &request).await?;
    if response.status().is_success() {
        response.extensions_mut().insert(media);
    }
    Ok(held.over(response))
}

async fn send(
    path: PathBuf,
    name: String,
    recording: Recording,
    turn: OwnedSemaphorePermit,
    request: &HeaderMap,
) -> Result<Response> {
    let get = |name| request.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    let Recording { content_type, size, offset } = recording;
    let changed = tokio::fs::metadata(&path).await?;
    let modified = changed.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let etag = format!("\"{:x}-{:x}-{:x}\"", changed.len(), modified.map_or(0, |d| d.as_millis()), size);
    let range = get(header::RANGE).filter(|_| get(header::IF_RANGE).is_none_or(|v| v == etag));
    let mut headers = vec![
        (header::ACCEPT_RANGES, "bytes".to_owned()),
        (header::CACHE_CONTROL, "private, no-cache".to_owned()),
        (header::ETAG, etag.clone()),
        (header::CONTENT_SECURITY_POLICY, SEALED.to_owned()),
    ];
    let (status, start, mut end) = match parse_range(range, size) {
        Requested::Whole => (StatusCode::OK, 0, size),
        Requested::Part(part) => (StatusCode::PARTIAL_CONTENT, part.start, part.end),
        Requested::Unsatisfiable => {
            headers.push((header::CONTENT_RANGE, format!("bytes */{size}")));
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, header_map(headers)?).into_response());
        }
    };
    if offset.is_none() && status == StatusCode::PARTIAL_CONTENT {
        end = end.min(start + WINDOW);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        headers.push((header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", end - 1)));
    }
    headers.push((header::CONTENT_TYPE, content_type.to_owned()));
    headers.push((header::CONTENT_LENGTH, (end - start).to_string()));
    let body = match offset {
        // Stored as it is: sent straight from the book's file, like any other file.
        Some(offset) => stored(path, offset + start, end - start).await?,
        None => unpacked(path, name, start, end, turn),
    };
    Ok((status, header_map(headers)?, body).into_response())
}

fn header_map(headers: Vec<(header::HeaderName, String)>) -> Result<HeaderMap> {
    headers
        .into_iter()
        .map(|(name, value)| Ok((name, HeaderValue::from_str(&value).map_err(AppError::internal)?)))
        .collect()
}

async fn stored(path: PathBuf, from: u64, length: u64) -> Result<HttpBody> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(SeekFrom::Start(from)).await?;
    let pieces = futures::stream::try_unfold(file.take(length), async |mut file| {
        let mut piece = vec![0; PIECE];
        let got = file.read(&mut piece).await?;
        piece.truncate(got);
        Ok::<_, std::io::Error>((got > 0).then(|| (Bytes::from(piece), file)))
    });
    // Compression asks again after the end.
    Ok(HttpBody::from_stream(futures::StreamExt::fuse(Box::pin(pieces))))
}

/// Unpacks as it is sent, so that little is held at once. The turn is kept until it has gone,
/// and a listener who takes nothing for too long is cut off.
fn unpacked(path: PathBuf, name: String, start: u64, end: u64, turn: OwnedSemaphorePermit) -> HttpBody {
    let (send, receive) = mpsc::channel::<std::io::Result<Bytes>>(4);
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let patient = |piece| {
            runtime.block_on(tokio::time::timeout(SEND, send.send(piece))).is_ok_and(|sent| sent.is_ok())
        };
        let done =
            overlay::unpack(&path, &name, start, end, |piece| patient(Ok(Bytes::copy_from_slice(piece))));
        if let Err(error) = done {
            tracing::warn!(%error, "cannot unpack a recording");
            patient(Err(std::io::Error::other("the recording is damaged")));
        }
        drop(turn);
    });
    let body = futures::stream::unfold(receive, async |mut receive| Some((receive.recv().await?, receive)));
    HttpBody::from_stream(futures::StreamExt::fuse(Box::pin(body)))
}
