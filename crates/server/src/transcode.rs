//! Converts audio to MP3 while it is listened to, for a player that can't play the original.
//! Nothing is stored. Each conversion is an FFmpeg process, so only a few run at once.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures::stream;
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, mpsc};

use crate::App;
use crate::catalog::FileLocation;
use crate::delivery::storage_error;
use crate::error::{AppError, Result};

const CHUNK: usize = 64 * 1024;
/// How long FFmpeg may take to produce something.
const STALLED: Duration = Duration::from_secs(60);
/// A listener who pauses stops reading. After this long FFmpeg is stopped, so that others
/// can have the place; the player asks again from where it got to.
const UNREAD: Duration = Duration::from_secs(10 * 60);

fn cannot() -> AppError {
    AppError::invalid("cannot_convert", "This file can't be converted.")
}

/// The next piece of output, or None at its end or if FFmpeg stops producing any.
async fn next_piece(output: &mut (impl AsyncReadExt + Unpin)) -> Option<Bytes> {
    let mut piece = vec![0; CHUNK];
    let read = tokio::time::timeout(STALLED, output.read(&mut piece)).await.ok()?.ok()?;
    piece.truncate(read);
    (read > 0).then(|| piece.into())
}

pub async fn serve(app: &App, file: FileLocation, start_ms: i64) -> Result<Response> {
    if app.config.max_transcodes == 0 {
        return Err(AppError::not_found("conversion_off", "Converting audio is turned off."));
    }
    // Taken before anything is fetched, so that this also limits downloads from a bucket.
    let permit: OwnedSemaphorePermit =
        Arc::clone(&app.transcodes).try_acquire_owned().map_err(|_| AppError::busy())?;
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = shelfphonic_storage::ObjectKey::new(file.path).map_err(AppError::internal)?;
    let path = storage.local_path(&key).await.map_err(storage_error)?.ok_or_else(cannot)?;
    let mut child = app.audio_tools().convert(&path, start_ms.max(0)).map_err(AppError::internal)?;
    let mut output = child.stdout.take().ok_or_else(cannot)?;
    // Waiting for the first piece lets a failure answer with an error instead of silence.
    let first = next_piece(&mut output).await.ok_or_else(cannot)?;

    let (send, receive) = mpsc::channel::<Bytes>(4);
    tokio::spawn(async move {
        let mut piece = Some(first);
        while let Some(bytes) = piece {
            // Fails when the listener has gone, or has not read for a long while.
            if send.send_timeout(bytes, UNREAD).await.is_err() {
                break;
            }
            piece = next_piece(&mut output).await;
        }
        drop(child); // Stops FFmpeg if it is still running.
        drop(permit);
    });
    let body = stream::unfold(receive, async |mut receive| {
        let piece = receive.recv().await?;
        Some((Ok::<_, std::io::Error>(piece), receive))
    });
    let headers = [(header::CONTENT_TYPE, "audio/mpeg"), (header::CACHE_CONTROL, "private, no-store")];
    Ok((headers, Body::from_stream(body)).into_response())
}
