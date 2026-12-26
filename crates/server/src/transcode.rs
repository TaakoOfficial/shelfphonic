//! Converts audio to MP3 while it is listened to, for a player that can't play the original.
//! Nothing is stored. Each conversion is an FFmpeg process, so only a few run at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures::stream;
use shelfphonic_media::audio::Input;
use shelfphonic_media::launcher::ToolChild;
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, mpsc};

use crate::App;
use crate::catalog::FileLocation;
use crate::delivery::storage_error;
use crate::error::{AppError, Result};
use crate::instance::Conversion;
use crate::relay::Relay;
use crate::streams::{Media, Source};

const CHUNK: usize = 64 * 1024;
/// The most one conversion sends: about ninety hours of it.
pub const MOST: u64 = 4 * 1024 * 1024 * 1024;
/// How long FFmpeg may take to produce something.
const STALLED: Duration = Duration::from_secs(60);
/// A listener who pauses stops reading. After this long FFmpeg is stopped, so that others
/// can have the place; the player asks again from where it got to.
const UNREAD: Duration = Duration::from_secs(10 * 60);
/// How long a segment waits for its turn.
const WAIT: Duration = Duration::from_secs(20);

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

/// The file on this machine to convert: the original, or a copy of one that is elsewhere.
async fn on_this_machine(app: &App, file: &FileLocation) -> Result<std::path::PathBuf> {
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = shelfphonic_storage::ObjectKey::new(file.path.clone()).map_err(AppError::internal)?;
    storage.local_path(&key).await.map_err(storage_error)?.ok_or_else(cannot)
}

/// What is converted.
pub enum Playable {
    File(FileLocation),
    /// A podcast episode the server has no copy of, read from its publisher part by part.
    Feed {
        address: String,
        kind: String,
    },
}

impl Playable {
    /// What statistics are told is playing.
    fn media(&self) -> Media {
        match self {
            Self::File(file) => Media::file(file, true),
            Self::Feed { kind, .. } => Media {
                format: kind.rsplit_once('/').map_or(kind.as_str(), |(_, kind)| kind).into(),
                converted: true,
                source: Source::Feed,
            },
        }
    }
}

/// Where FFmpeg finds what it converts, for as long as this is kept.
enum Opened {
    File(std::path::PathBuf),
    Feed(Relay),
}

impl Opened {
    fn input(&self) -> Input<'_> {
        match self {
            Self::File(path) => Input::File(path),
            Self::Feed(relay) => Input::Http(relay.url()),
        }
    }

    /// Whether what was made can't be trusted, because not all of it arrived.
    fn failed(&self) -> bool {
        matches!(self, Self::Feed(relay) if relay.failure().is_some())
    }
}

async fn open(app: &App, what: &Playable) -> Result<Opened> {
    Ok(match what {
        Playable::File(file) => Opened::File(on_this_machine(app, file).await?),
        Playable::Feed { address, .. } => Opened::Feed(crate::podcasts::relay(app, address).await?),
    })
}

/// Segments and playlists one person may have in hand at once: a few devices. Without this,
/// one account could fill the line for a conversion.
const EACH: usize = 3;

/// Who is being served a segment or a playlist, and how many times over.
pub type Waiting = Arc<Mutex<HashMap<String, usize>>>;

/// One of a person's places in line, given back when dropped.
struct Turn {
    waiting: Waiting,
    user: String,
}

impl Turn {
    fn take(app: &App, user: &str) -> Result<Self> {
        let mut counts = app.converting.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(user.to_owned()).or_default();
        if *count >= EACH {
            return Err(AppError::busy());
        }
        *count += 1;
        Ok(Self { waiting: app.converting.clone(), user: user.to_owned() })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut counts = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.user) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.user);
            }
        }
    }
}

/// How long a file plays, for a playlist of its segments.
pub async fn duration(app: &App, user: &str, what: &Playable) -> Result<i64> {
    let _turn = Turn::take(app, user)?;
    let _place = place(app).await?;
    let opened = open(app, what).await?;
    let info = app.audio_tools().probe(opened.input()).await.map_err(|_| cannot())?;
    Ok(info.duration_ms)
}

/// A place among the conversions. A player asks for segments one after another, so a short
/// wait is better than a refusal.
async fn place(app: &App) -> Result<(OwnedSemaphorePermit, Conversion)> {
    check_on(app)?;
    let waiting = async {
        let permit = Arc::clone(&app.transcodes).acquire_owned().await.map_err(AppError::internal)?;
        // The limit set from outside, which may be lower and may change.
        let counted = loop {
            match app.instance.conversion() {
                Some(counted) => break counted,
                None => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        };
        Ok((permit, counted))
    };
    tokio::time::timeout(WAIT, waiting).await.map_err(|_| AppError::busy())?
}

pub fn check_on(app: &App) -> Result<()> {
    let limit = app.instance.settings().limits.max_conversions;
    if app.config.max_transcodes == 0 || limit == Some(0) {
        return Err(AppError::not_found("conversion_off", "Converting audio is turned off."));
    }
    Ok(())
}

/// One stretch of a file as MPEG-TS, for players that take audio in segments. `at_ms` is
/// where the stretch belongs in the whole recording.
pub async fn segment(
    app: &App,
    user: &str,
    what: &Playable,
    start_ms: i64,
    length_ms: i64,
    at_ms: i64,
) -> Result<Response> {
    let _turn = Turn::take(app, user)?;
    let place = place(app).await?;
    let opened = open(app, what).await?;
    let made = app.audio_tools().segment(opened.input(), start_ms, length_ms, at_ms).await;
    drop(place);
    let mut response = segment_response(made.ok().filter(|_| !opened.failed()))?;
    response.extensions_mut().insert(what.media());
    Ok(response)
}

/// What FFmpeg made of one stretch, if anything.
pub fn segment_response(made: Option<Vec<u8>>) -> Result<Response> {
    // From a point past the end, nothing comes out.
    let bytes = made.filter(|bytes| !bytes.is_empty()).ok_or_else(|| {
        AppError::not_found("segment_not_found", "That part of the recording does not exist.")
    })?;
    let headers = [(header::CONTENT_TYPE, "video/mp2t"), (header::CACHE_CONTROL, "private, no-store")];
    Ok((headers, bytes).into_response())
}

pub async fn serve(app: &App, what: Playable, start_ms: i64) -> Result<Response> {
    check_on(app)?;
    // Taken before anything is fetched, so that this also limits downloads from a bucket.
    let permit: OwnedSemaphorePermit =
        Arc::clone(&app.transcodes).try_acquire_owned().map_err(|_| AppError::busy())?;
    let counted = app.instance.conversion().ok_or_else(AppError::busy)?;
    let opened = open(app, &what).await?;
    let child = app.audio_tools().convert(opened.input(), start_ms.max(0)).map_err(AppError::internal)?;
    // What is being read stays offered until the conversion ends.
    let mut response = piped(child, (permit, counted, opened)).await?;
    response.extensions_mut().insert(what.media());
    Ok(response)
}

/// What a running conversion writes, as it writes it. `holding` is kept until it ends.
pub async fn piped(mut child: ToolChild, holding: impl Send + 'static) -> Result<Response> {
    // A file made to seem endless stops here.
    let mut output = child.stdout.take().ok_or_else(cannot)?.take(MOST);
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
        drop(holding);
    });
    let body = stream::unfold(receive, async |mut receive| {
        let piece = receive.recv().await?;
        Some((Ok::<_, std::io::Error>(piece), receive))
    });
    let headers = [(header::CONTENT_TYPE, "audio/mpeg"), (header::CACHE_CONTROL, "private, no-store")];
    Ok((headers, Body::from_stream(body)).into_response())
}
