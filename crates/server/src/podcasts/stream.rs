//! Plays an episode: from the server's copy if there is one, and otherwise passed on from
//! where the feed says it is. A listener never connects there themselves.

use crate::db;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use shelfphonic_storage::Fetched;
use sqlx::FromRow;
use tokio::sync::{OwnedSemaphorePermit, mpsc};

use super::download::file_name;
use super::{folder, no_episode};
use crate::App;
use crate::auth::Viewer;
use crate::catalog::FileLocation;
use crate::delivery::serve;
use crate::error::{AppError, Result};
use crate::relay::{Relay, RemoteError};
use crate::streams::{Media, Source as PlayedFrom};
use crate::transcode::Playable;

/// Streams one person may have open: a few devices, and the requests a player overlaps.
const EACH: usize = 6;
/// A listener who has not read for this long is let go, to free the place.
const UNREAD: Duration = Duration::from_secs(10 * 60);
const SEALED: &str = "default-src 'none'; sandbox";

/// A place among those streaming, given back when dropped.
struct Place {
    listeners: Arc<Mutex<HashMap<String, usize>>>,
    user: String,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut listeners = self.listeners.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = listeners.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                listeners.remove(&self.user);
            }
        }
    }
}

fn place(app: &App, viewer: &Viewer) -> Result<Place> {
    let busy =
        || AppError::unavailable("too_many_streams", "Too many episodes are streaming. Try again shortly.");
    let permit = app.podcasts.streaming.clone().try_acquire_owned().map_err(|_| busy())?;
    let listeners = app.podcasts.listeners.clone();
    {
        let mut counts = listeners.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(viewer.user_id.clone()).or_default();
        if *count >= EACH {
            return Err(busy());
        }
        *count += 1;
    }
    Ok(Place { listeners, user: viewer.user_id.clone(), _permit: permit })
}

/// One range, written as players write it. Anything else is not passed on.
fn range(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::RANGE)?.to_str().ok()?;
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let digits = |part: &str| part.len() <= 18 && part.bytes().all(|b| b.is_ascii_digit());
    (digits(start) && digits(end) && !(start.is_empty() && end.is_empty())).then_some(value)
}

#[derive(FromRow)]
struct Source {
    podcast_id: String,
    audio_url: String,
    audio_type: String,
    downloaded: bool,
}

/// An episode, and the server's copy of it if there is one.
async fn found(app: &App, episode_id: &str) -> Result<(Source, Option<FileLocation>)> {
    let source: Source = db::query_as(
        "SELECT podcast_id, audio_url, audio_type, download = 'done' AS downloaded FROM episodes WHERE id = ?",
    )
    .bind(episode_id)
    .fetch_optional(&app.db.read)
    .await?
    .ok_or_else(no_episode)?;
    if source.downloaded {
        let root = folder(&app.config, &source.podcast_id);
        let name = file_name(episode_id, &source.audio_type);
        // A restored backup may name copies that are not there.
        if tokio::fs::try_exists(root.join(&name)).await.unwrap_or(false) {
            let format = name.rsplit_once('.').map_or("", |(_, ending)| ending).to_owned();
            let file = FileLocation {
                location_id: String::new(),
                provider: "local".into(),
                root: root.to_string_lossy().into_owned(),
                path: name,
                format,
            };
            return Ok((source, Some(file)));
        }
    }
    Ok((source, None))
}

/// What to convert for a player that can't play an episode: the server's copy, or the
/// episode where the feed says it is.
pub async fn playable(app: &App, episode_id: &str) -> Result<Playable> {
    let (source, copy) = found(app, episode_id).await?;
    Ok(match copy {
        Some(file) => Playable::File(file),
        None => Playable::Feed { address: source.audio_url, kind: source.audio_type },
    })
}

/// Offers an episode on this machine for FFmpeg to read, fetched part by part.
pub async fn relay(app: &App, address: &str) -> Result<Relay> {
    let limit = app.config.podcast_max_episode_mb.saturating_mul(1024 * 1024);
    Relay::remote(app.podcasts.outbound.clone(), address, limit).await.map_err(|error| {
        // As for streaming, nothing here may name the host.
        let (code, message) = match error {
            RemoteError::NoRanges => (
                "cannot_convert",
                "The podcast's server can't send parts of this episode, which converting needs. \
                 Download it to the server instead.",
            ),
            RemoteError::TooLarge => ("cannot_convert", "This episode is larger than the server takes."),
            other => {
                if let RemoteError::Fetch(error) = &other {
                    tracing::debug!(why = %super::refresh::why(error), "cannot convert an episode");
                }
                return AppError::upstream(
                    "feed_unavailable",
                    "The episode can't be fetched from the podcast's server. Try again later.",
                );
            }
        };
        AppError::invalid(code, message)
    })
}

pub async fn stream(app: &App, viewer: &Viewer, episode_id: &str, request: &HeaderMap) -> Result<Response> {
    let (source, copy) = found(app, episode_id).await?;
    if let Some(file) = copy {
        return serve(app, file, "inline", request).await;
    }
    let place = place(app, viewer)?;
    let asked: Vec<(&str, &str)> = range(request).map(|r| ("range", r)).into_iter().collect();
    let found = app
        .podcasts
        .outbound
        .fetch(&source.audio_url, &asked)
        .await
        // The reason can name the host, which only those who manage podcasts may learn.
        .map_err(|error| {
            tracing::debug!(why = %super::refresh::why(&error), "cannot stream an episode");
            AppError::upstream("feed_unavailable", "The podcast's server can't be reached. Try again later.")
        })?;
    let status = match found.status() {
        200 => StatusCode::OK,
        206 if !asked.is_empty() => StatusCode::PARTIAL_CONTENT,
        416 => StatusCode::RANGE_NOT_SATISFIABLE,
        other => {
            return Err(AppError::upstream(
                "feed_unavailable",
                format!(
                    "The podcast's server answered with error {other}. The episode may have been withdrawn."
                ),
            ));
        }
    };
    if found.header("content-type").is_some_and(|kind| kind.starts_with("text/html")) {
        return Err(AppError::upstream(
            "feed_unavailable",
            "The podcast's server sent a web page instead of the episode.",
        ));
    }

    let mut headers = HeaderMap::new();
    let fixed = |headers: &mut HeaderMap, name: HeaderName, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    // Our own word for what this is, never the other server's.
    fixed(&mut headers, header::CONTENT_TYPE, &source.audio_type);
    fixed(&mut headers, header::CONTENT_SECURITY_POLICY, SEALED);
    fixed(&mut headers, header::CACHE_CONTROL, "private, no-store");
    if let Some(length) = found.header("content-length").and_then(|v| v.parse::<u64>().ok()) {
        fixed(&mut headers, header::CONTENT_LENGTH, &length.to_string());
    }
    let content_range = found
        .header("content-range")
        .filter(|v| v.len() < 100 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b" -/*".contains(&b)));
    if let Some(value) = content_range {
        fixed(&mut headers, header::CONTENT_RANGE, value);
    }
    if status == StatusCode::PARTIAL_CONTENT || found.header("accept-ranges") == Some("bytes") {
        fixed(&mut headers, header::ACCEPT_RANGES, "bytes");
    }
    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        headers.remove(header::CONTENT_LENGTH);
        return Ok((status, headers).into_response());
    }
    let limit = app.config.podcast_max_episode_mb.saturating_mul(1024 * 1024);
    let mut response = (status, headers, pass_on(found, limit, place)).into_response();
    let kind = source.audio_type.rsplit_once('/').map_or(source.audio_type.as_str(), |(_, kind)| kind);
    response.extensions_mut().insert(Media {
        format: kind.into(),
        converted: false,
        source: PlayedFrom::Feed,
    });
    Ok(response)
}

/// Sends the body on as the listener reads it, holding their place until it is over.
fn pass_on(mut found: Fetched, limit: u64, place: Place) -> Body {
    let (send, receive) = mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::spawn(async move {
        let mut sent = 0u64;
        loop {
            let piece = tokio::select! {
                piece = found.chunk() => piece,
                () = send.closed() => break,
            };
            let piece = match piece {
                Ok(Some(piece)) => {
                    sent += piece.len() as u64;
                    if sent > limit {
                        Err(std::io::Error::other("the episode is too large"))
                    } else {
                        Ok(piece)
                    }
                }
                Ok(None) => break,
                Err(error) => Err(std::io::Error::other(error.to_string())),
            };
            let failed = piece.is_err();
            // Fails when the listener has gone, or has not read for a long while.
            if send.send_timeout(piece, UNREAD).await.is_err() || failed {
                break;
            }
        }
        drop(place);
    });
    let body = futures::stream::unfold(receive, async |mut receive| {
        let piece = receive.recv().await?;
        Some((piece, receive))
    });
    Body::from_stream(body.fuse())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_ranges_are_passed_on() {
        let asked = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::RANGE, value.parse().unwrap_or(HeaderValue::from_static("")));
            range(&headers).is_some()
        };
        assert!(asked("bytes=0-") && asked("bytes=5-10") && asked("bytes=-500"));
        assert!(!asked("bytes=-") && !asked("bytes=0-1,3-4") && !asked("items=1-2") && !asked("bytes=a-"));
    }
}
