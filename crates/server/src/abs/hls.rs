//! Audio for a player that can't play the original: a playlist of short MPEG-TS segments,
//! each converted when it is asked for, so that the player can seek. Nothing is stored. The
//! session's id is the credential, as for the files themselves.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, header};
use axum::response::{IntoResponse, Response};

use super::{Reply, Shared};
use crate::App;
use crate::auth::extract::ClientInfo;
use crate::catalog;
use crate::error::{AppError, Result};
use crate::nodes::{self, Access, Convert, Wanted};
use crate::podcasts::apps;
use crate::streams::Held;
use crate::transcode::Playable;
use crate::{listening, transcode};

pub const SEGMENT_MS: i64 = 10_000;
/// A remainder this short joins the segment before it.
const SHORT_MS: i64 = 500;
/// The longest recording that gets a playlist. A file can claim any length, and the
/// playlist grows with it.
const LONGEST_MS: i64 = 200 * 60 * 60 * 1000;

/// Whether a recording of files this long is converted at all.
pub fn fits(durations: impl IntoIterator<Item = i64>) -> bool {
    durations.into_iter().fold(0i64, |sum, d| sum.saturating_add(d.max(0))) <= LONGEST_MS
}

fn too_long() -> AppError {
    AppError::invalid("cannot_convert", "This recording is too long to convert.")
}

/// The playlist a session's `audioTracks` point at.
pub fn address(session_id: &str) -> String {
    format!("/public/session/{session_id}/hls/output.m3u8")
}

fn count(duration_ms: i64) -> i64 {
    ((duration_ms - SHORT_MS + SEGMENT_MS - 1) / SEGMENT_MS).max(1)
}

/// The last segment of each file is named apart, so that converting it needs no lengths.
fn playlist(durations: &[i64]) -> String {
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n\
         #EXT-X-PLAYLIST-TYPE:VOD\n",
        SEGMENT_MS / 1000 + 1
    );
    let mut number = 0;
    for &duration in durations {
        let segments = count(duration);
        for at in 0..segments {
            let last = at == segments - 1;
            let length = if last { duration - at * SEGMENT_MS } else { SEGMENT_MS };
            let name = if last { "end" } else { "seg" };
            out.push_str(&format!("#EXTINF:{:.3},\n{name}-{number}.ts\n", length as f64 / 1000.0));
            number += 1;
        }
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// Which file a segment is in, where it begins there, and where in the whole recording.
fn locate(durations: &[i64], mut number: i64) -> Option<(usize, i64, i64)> {
    let mut before = 0;
    for (index, &duration) in durations.iter().enumerate() {
        let segments = count(duration);
        if number < segments {
            return Some((index, number * SEGMENT_MS, before + number * SEGMENT_MS));
        }
        number -= segments;
        before += duration;
    }
    None
}

fn gone() -> AppError {
    AppError::not_found("segment_not_found", "That part of the recording does not exist.")
}

/// The segment a name asks for, or none for the playlist.
fn wanted(name: &str) -> Result<Option<(bool, i64)>> {
    let number = |name: &str| {
        let (kind, number) = name.strip_suffix(".ts")?.split_once('-')?;
        let number: i64 = number.parse().ok().filter(|n| *n >= 0)?;
        matches!(kind, "seg" | "end").then_some((kind == "end", number))
    };
    match name {
        "output.m3u8" => Ok(None),
        other => number(other).map(Some).ok_or_else(gone),
    }
}

fn text(body: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
        (header::CACHE_CONTROL, "private, no-store"),
    ];
    (headers, body).into_response()
}

/// Asking for twice the length is safe: conversion stops where the file does.
fn length(last: bool) -> i64 {
    if last { SEGMENT_MS * 2 } else { SEGMENT_MS }
}

/// The playlist or a segment of one file. Its length is measured if it is not known.
pub(crate) async fn single(
    app: &App,
    user: &str,
    held: Held,
    what: Playable,
    duration_ms: Option<i64>,
    name: &str,
) -> Result<Response> {
    match wanted(name)? {
        None => {
            let duration = match duration_ms.filter(|&d| d > 0) {
                Some(duration) => duration,
                None => transcode::duration(app, user, &what).await?,
            };
            if !fits([duration]) {
                return Err(too_long());
            }
            Ok(text(playlist(&[duration])))
        }
        Some((last, number)) => {
            let start = number.checked_mul(SEGMENT_MS).ok_or_else(gone)?;
            let segment = transcode::segment(app, user, &what, start, length(last), start).await?;
            Ok(held.over(segment))
        }
    }
}

pub(super) async fn file(
    State(app): State<Shared>,
    Path((id, name)): Path<(String, String)>,
    client: ClientInfo,
    method: Method,
    headers: HeaderMap,
) -> Reply<Response> {
    let asking = nodes::Asking { method: &method, headers: &headers, ip: client.ip };
    Ok(answer(&app, &asking, &id, &name).await?)
}

async fn answer(app: &Shared, asking: &nodes::Asking<'_>, id: &str, name: &str) -> Result<Response> {
    let wanted = wanted(name)?;

    if let Some((viewer, session)) = apps::streaming(&app.db, &app.auth, id).await? {
        apps::episode(&app.db, &viewer, &session.episode_id).await?;
        let what = crate::podcasts::playable(app, &session.episode_id).await?;
        let held = app.streams.claim(&viewer, &session.episode_id)?;
        return single(app, &viewer.user_id, held, what, None, name).await;
    }
    let (viewer, edition_id, files) = listening::recording(&app.db, &app.auth, id).await?;
    let held = app.streams.claim(&viewer, &edition_id)?;
    let durations: Vec<i64> = files.iter().map(|f| f.1).collect();
    if !fits(durations.iter().copied()) {
        return Err(too_long());
    }
    match wanted {
        None => Ok(text(playlist(&durations))),
        Some((last, number)) => {
            let (index, start, at) = locate(&durations, number).ok_or_else(gone)?;
            let file = catalog::file_location(&app.db.read, &viewer, &files[index].0).await?;
            transcode::check_on(app)?;
            let convert = Some(Convert::Segment { start_ms: start, length_ms: length(last), at_ms: at });
            let access = Access::Listening(id.to_owned());
            let wanted = Wanted { file: &file, file_id: &files[index].0, access, convert };
            if let Some(elsewhere) = nodes::hand_over(app, &viewer, asking, Some(&held), wanted) {
                return Ok(held.over(elsewhere));
            }
            let what = Playable::File(file);
            let segment = transcode::segment(app, &viewer.user_id, &what, start, length(last), at).await?;
            Ok(held.over(segment))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absurd_length_gets_no_playlist() {
        assert!(fits([LONGEST_MS]));
        assert!(!fits([LONGEST_MS, 1]));
        assert!(!fits([i64::MAX, i64::MAX]));
    }

    #[test]
    fn segments_follow_the_files() {
        assert_eq!(count(0), 1);
        assert_eq!(count(10_000), 1);
        assert_eq!(count(10_400), 1);
        assert_eq!(count(10_600), 2);
        let text = playlist(&[25_000, 4_000]);
        assert!(text.contains("#EXTINF:5.000,\nend-2.ts\n#EXTINF:4.000,\nend-3.ts"), "{text}");
        assert_eq!(locate(&[25_000, 4_000], 2), Some((0, 20_000, 20_000)));
        assert_eq!(locate(&[25_000, 4_000], 3), Some((1, 0, 25_000)));
        assert_eq!(locate(&[25_000, 4_000], 4), None);
    }
}
