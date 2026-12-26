//! Reading a book in the browser, and the place reached in it.
//!
//! The permission is the one for listening (`files::stream`): access to the library, no
//! download permission. Taking a copy of the file stays with `files::content`.
//!
//! Everything inside a book is hostile. Entries are sent one at a time, only as plain text or
//! as an image, and with a policy that lets nothing run if one is opened by itself.

use bytes::Bytes;
use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, mpsc};

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use shelfphonic_media::reading::{self as epub, Outline, Resource};
use shelfphonic_media::{MediaError, comic, fb2_pages, mobi_pages};
use shelfphonic_storage::ObjectKey;
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::auth::Viewer;
use crate::catalog::{self, EditionKind, FileLocation};
use crate::delivery::{serve, storage_error};
use crate::error::{AppError, ErrorBody, Result};
use crate::reading::{self, ReadingProgress, ReadingReport};
use crate::reading_time::{self, ReadingTime};

pub(super) const SEALED: &str =
    "sandbox; default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'";

/// How long a request waits for its turn, and how long sending one part may take.
const WAIT: Duration = Duration::from_secs(30);
pub(super) const SEND: Duration = Duration::from_secs(120);
const PIECE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum BookFormat {
    Epub,
    Pdf,
    Comic,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BookChapter {
    /// Ask for it with this from `/editions/{id}/book/resource`.
    pub path: String,
    /// Weighs chapters against each other, to tell how much of the book is read.
    pub size: u64,
    /// It has a media overlay, so `/editions/{id}/book/narration` can say when it is read.
    pub narrated: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BookHeading {
    pub title: String,
    /// Index into `chapters`.
    pub chapter: usize,
    /// The element inside the chapter to go to.
    pub anchor: Option<String>,
    pub depth: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Book {
    pub format: BookFormat,
    /// EPUB only, in reading order.
    pub chapters: Vec<BookChapter>,
    /// EPUB only.
    pub contents: Vec<BookHeading>,
    /// Comics only.
    pub pages: usize,
    pub right_to_left: bool,
}

#[derive(Deserialize, IntoParams)]
pub struct ResourceQuery {
    /// The entry's name inside the book.
    pub(super) path: String,
}

pub(super) fn format_of(kind: EditionKind, file: &FileLocation) -> Result<BookFormat> {
    match (kind, file.format.as_str()) {
        // The others are served in the same shape as an EPUB, so the reader needs to know no
        // difference.
        (EditionKind::Ebook, "epub" | "kepub" | "fb2" | "fbz" | "mobi" | "azw3") => Ok(BookFormat::Epub),
        (EditionKind::Ebook, "pdf") => Ok(BookFormat::Pdf),
        (EditionKind::Ebook, "cbz" | "cbr" | "cb7") => Ok(BookFormat::Comic),
        _ => Err(AppError::invalid(
            "not_readable",
            "Only EPUB, MOBI, AZW3, FB2, PDF, CBZ, CBR and CB7 books can be read in the browser.",
        )),
    }
}

type Outliner = fn(&FsPath) -> std::result::Result<Outline, MediaError>;
type Entry = fn(&FsPath, &str) -> std::result::Result<Option<Resource>, MediaError>;

/// How a book served as chapters is taken apart.
fn parts_of(format: &str) -> (Outliner, Entry) {
    match format {
        "fb2" | "fbz" => (fb2_pages::outline, fb2_pages::resource),
        "mobi" | "azw3" => (mobi_pages::outline, mobi_pages::resource),
        _ => (epub::outline, epub::resource),
    }
}

/// The file behind a book of one of the wanted format, if the viewer may see it.
pub(super) async fn book(
    app: &Shared,
    viewer: &Viewer,
    id: &str,
    wanted: BookFormat,
) -> Result<FileLocation> {
    let (kind, file) = catalog::book_file(&app.db.read, viewer, id).await?;
    if format_of(kind, &file)? != wanted {
        return Err(AppError::invalid("wrong_format", "This book has no such part."));
    }
    Ok(file)
}

/// A file on disk to open: the original, or the copy kept of one that is elsewhere.
pub(super) async fn local(app: &Shared, file: FileLocation) -> Result<PathBuf> {
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = ObjectKey::new(file.path).map_err(AppError::internal)?;
    storage.local_path(&key).await.map_err(storage_error)?.ok_or_else(AppError::storage_unavailable)
}

/// Runs a parser away from the request threads. A panic in it costs one request.
pub(super) async fn parse<T: Send + 'static>(
    path: PathBuf,
    work: impl FnOnce(&FsPath) -> std::result::Result<T, MediaError> + Send + 'static,
) -> Result<T> {
    let damaged = || AppError::invalid("unreadable_book", "This book is damaged and can't be opened.");
    match tokio::task::spawn_blocking(move || work(&path)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(MediaError::Protected)) => Err(AppError::invalid(
            "protected_book",
            "This book is protected by its seller and can't be opened.",
        )),
        Ok(Err(MediaError::Unsupported)) => Err(AppError::invalid(
            "unsupported_book",
            "This book is compressed in a way that can't be read in the browser.",
        )),
        Ok(Err(error)) => {
            tracing::warn!(%error, "cannot open a book");
            Err(damaged())
        }
        Err(_) => Err(damaged()),
    }
}

/// A turn at unpacking. Waits for one rather than refusing: a reader asks for several pages
/// at once.
pub(super) async fn turn(app: &Shared) -> Result<OwnedSemaphorePermit> {
    match tokio::time::timeout(WAIT, app.reading.clone().acquire_owned()).await {
        Ok(Ok(permit)) => Ok(permit),
        _ => Err(AppError::busy()),
    }
}

/// What was made, with the turn it was made in. Unpacking goes on after a request is dropped,
/// so the turn has to stay with the work, not with the request.
fn held<T>(
    turn: OwnedSemaphorePermit,
    made: std::result::Result<T, MediaError>,
) -> std::result::Result<(T, OwnedSemaphorePermit), MediaError> {
    Ok((made?, turn))
}

/// Sends a part of a book, keeping the turn until it has gone, so that slow readers can't
/// pile up unpacked pages. One who takes too long is cut off.
fn sealed(kind: &'static str, bytes: Vec<u8>, turn: OwnedSemaphorePermit) -> Response {
    let length = bytes.len().to_string();
    let (send, receive) = mpsc::channel::<Bytes>(1);
    let mut rest = Bytes::from(bytes);
    tokio::spawn(async move {
        let _ = tokio::time::timeout(SEND, async {
            while !rest.is_empty() {
                let piece = rest.split_to(rest.len().min(PIECE));
                if send.send(piece).await.is_err() {
                    break;
                }
            }
            // Free again once the last piece has been taken.
            let _ = send.reserve().await;
        })
        .await;
        drop(turn);
    });
    let body = futures::stream::unfold(receive, async |mut receive| {
        let piece = receive.recv().await?;
        Some((Ok::<_, std::io::Error>(piece), receive))
    });
    // Compression asks again after the end, which a bare `unfold` answers with a panic.
    let body = futures::StreamExt::fuse(body);
    let headers = [
        (header::CONTENT_TYPE, kind.to_owned()),
        (header::CONTENT_SECURITY_POLICY, SEALED.to_owned()),
        (header::CACHE_CONTROL, "private, no-cache".to_owned()),
        (header::CONTENT_LENGTH, length),
    ];
    (headers, axum::body::Body::from_stream(body)).into_response()
}

pub(super) fn no_entry() -> AppError {
    AppError::not_found("entry_not_found", "The book has no such part.")
}

/// What is needed to read a book
#[utoipa::path(get, path = "/editions/{id}/book", tag = "reading", params(("id" = String, Path)),
    responses((status = 200, body = Book), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn open(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Book>> {
    let (kind, file) = catalog::book_file(&app.db.read, &viewer, &id).await?;
    let format = format_of(kind, &file)?;
    let mut book = Book { format, chapters: vec![], contents: vec![], pages: 0, right_to_left: false };
    match format {
        BookFormat::Epub => {
            let outliner = parts_of(&file.format).0;
            let path = local(&app, file).await?;
            let turn = turn(&app).await?;
            let outline = parse(path, move |path| held(turn, outliner(path))).await?.0;
            book.chapters = outline
                .chapters
                .into_iter()
                .map(|c| BookChapter { path: c.path, size: c.size, narrated: c.narrated })
                .collect();
            book.contents = outline
                .contents
                .into_iter()
                .map(|h| BookHeading { title: h.title, chapter: h.chapter, anchor: h.anchor, depth: h.depth })
                .collect();
            book.right_to_left = outline.right_to_left;
        }
        BookFormat::Comic => {
            let path = local(&app, file).await?;
            let turn = turn(&app).await?;
            book.pages = parse(path, move |path| held(turn, comic::page_count(path))).await?.0;
        }
        // The browser reads the file itself.
        BookFormat::Pdf => {}
    }
    Ok(Private(book))
}

/// A PDF, to show in the browser. Needs no download permission. Supports byte ranges.
#[utoipa::path(get, path = "/editions/{id}/book/file", tag = "reading", params(("id" = String, Path)),
    responses((status = 200, content_type = "application/pdf"), (status = 206, content_type = "application/pdf"),
              (status = 404, body = ErrorBody), (status = 416), (status = 422, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn file(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    request: HeaderMap,
) -> Result<Response> {
    let file = book(&app, &viewer, &id, BookFormat::Pdf).await?;
    let mut response = serve(&app, file, "inline", &request).await?;
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(SEALED));
    Ok(response)
}

/// A chapter, stylesheet or picture from an EPUB. Text is sent as plain text, never as a page.
#[utoipa::path(get, path = "/editions/{id}/book/resource", tag = "reading",
    params(("id" = String, Path), ResourceQuery),
    responses((status = 200, content_type = "text/plain"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn resource(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ResourceQuery>,
) -> Result<Response> {
    let file = book(&app, &viewer, &id, BookFormat::Epub).await?;
    let entry = parts_of(&file.format).1;
    let path = local(&app, file).await?;
    let turn = turn(&app).await?;
    let (found, turn) = parse(path, move |path| held(turn, entry(path, &query.path))).await?;
    Ok(match found.ok_or_else(no_entry)? {
        Resource::Text(bytes) => sealed("text/plain; charset=utf-8", bytes, turn),
        Resource::Image(bytes, kind) => sealed(kind, bytes, turn),
    })
}

/// A page of a comic, counted from 1
#[utoipa::path(get, path = "/editions/{id}/book/pages/{page}", tag = "reading",
    params(("id" = String, Path), ("page" = usize, Path)),
    responses((status = 200, content_type = "image/*"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn page(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, page)): Path<(String, usize)>,
) -> Result<Response> {
    let file = book(&app, &viewer, &id, BookFormat::Comic).await?;
    let index = page.checked_sub(1).ok_or_else(no_entry)?;
    let path = local(&app, file).await?;
    let turn = turn(&app).await?;
    let (found, turn) = parse(path, move |path| held(turn, comic::page(path, index))).await?;
    let (bytes, kind) = found.ok_or_else(no_entry)?;
    Ok(sealed(kind, bytes, turn))
}

/// Your place in a book, or null if you have not started it
#[utoipa::path(get, path = "/editions/{id}/reading", tag = "reading", params(("id" = String, Path)),
    responses((status = 200, body = Option<ReadingProgress>), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Option<ReadingProgress>>> {
    reading::get(&app.db, &viewer, &id).await.map(Private)
}

/// Save your place in a book. The answer is a newer place if the server already has one.
#[utoipa::path(put, path = "/editions/{id}/reading", tag = "reading", params(("id" = String, Path)),
    request_body = ReadingReport,
    responses((status = 200, body = ReadingProgress), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn report(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<ReadingReport>,
) -> Result<Private<ReadingProgress>> {
    let saved = reading::report(&app.db, &viewer, &id, body).await?;
    app.reading_changed(&viewer, &id);
    Ok(Private(saved))
}

/// Record time spent reading
///
/// The web reader's own count of a stretch in which you were turning pages or scrolling.
#[utoipa::path(put, path = "/reading-time/{id}", tag = "reading", params(("id" = String, Path)),
    request_body = ReadingTime,
    responses((status = 204), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn time(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<ReadingTime>,
) -> Result<StatusCode> {
    reading_time::report(&app.db, &viewer, &id, body).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Forget your place in a book
#[utoipa::path(delete, path = "/editions/{id}/reading", tag = "reading", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn forget(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    reading::forget(&app.db, &viewer, &id).await?;
    crate::koreader::forget(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
