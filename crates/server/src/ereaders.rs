//! Sending a book to an e-reader by email. A person keeps their own devices' addresses and
//! sends books they may see and download. See ADR 0041.
//!
//! All that can be known of a sending is whether the mail server accepted it. What the
//! device's service does with it afterwards is not reported back.

use crate::db;
use std::sync::{Arc, Weak};
use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use shelfphonic_storage::ObjectKey;
use sqlx::FromRow;
use tokio::sync::Notify;
use utoipa::ToSchema;

use crate::App;
use crate::auth::Viewer;
use crate::catalog::{self, EditionKind, FileLocation};
use crate::db::{new_id, now_ms};
use crate::delivery::{content_type, storage_error};
use crate::email::bounces;
use crate::email::smtp::{self, Failure};
use crate::email::text::Language;
use crate::email::{self, BOOK_WITHIN, BOOKS_WAITING, GOOD_FOR_MS, RETRY_AFTER, message};
use crate::error::{AppError, Result};

const MAX_DEVICES: i64 = 5;
const MAX_NAME: usize = 60;
pub const PER_HOUR: i64 = 10;
pub const PER_DAY: i64 = 30;
/// Unfinished at once, for each person.
pub const WAITING_EACH: i64 = 3;
const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// How long the history is kept.
const KEPT_MS: i64 = 30 * DAY_MS;
const SHOWN: i64 = 20;
/// Formats that are worth sending to a reading device.
const SENT: &[&str] = &["epub", "kepub", "pdf", "mobi", "azw3", "fb2", "fbz", "cbz", "cbr", "cb7"];
/// What Amazon's service takes by email.
const KINDLE_SENT: &[&str] = &["epub", "pdf"];

const BOUNCING: &str =
    "Mail to this address has bounced, so nothing more is sent to it until that is cleared.";

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Ereader {
    pub id: String,
    pub name: String,
    pub address: String,
    pub created_at: i64,
}

/// What sending can do for this person, and where to.
#[derive(Debug, Serialize, ToSchema)]
pub struct Ereaders {
    /// Mail is set up and this account may download.
    pub available: bool,
    /// The largest file that is sent, in bytes.
    pub max_bytes: u64,
    pub devices: Vec<Ereader>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum SendState {
    Queued,
    Sending,
    /// The mail server took it. Whether it reaches the device isn't known.
    Accepted,
    Failed,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Sending {
    pub id: String,
    pub title: String,
    pub device: String,
    pub state: SendState,
    /// Why it failed.
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

fn no_device() -> AppError {
    AppError::not_found("device_not_found", "That device does not exist.")
}

fn may_download(viewer: &Viewer) -> Result<()> {
    if viewer.can_download() { Ok(()) } else { Err(AppError::forbidden()) }
}

fn not_set_up() -> AppError {
    AppError::conflict("email_not_set_up", "An administrator has not set up outgoing email.")
}

pub async fn devices(app: &App, viewer: &Viewer) -> Result<Ereaders> {
    let devices = db::query_as(
        "SELECT id, name, address, created_at FROM ereader_devices WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(&viewer.user_id)
    .fetch_all(&app.db.read)
    .await?;
    let settings = email::settings(app).await?.filter(|s| s.enabled);
    Ok(Ereaders {
        available: settings.is_some() && viewer.can_download(),
        max_bytes: settings.map_or(0, |s| u64::try_from(s.max_attachment_mb).unwrap_or(0) * 1024 * 1024),
        devices,
    })
}

pub async fn add_device(app: &App, viewer: &Viewer, name: &str, address: &str) -> Result<Ereader> {
    may_download(viewer)?;
    let name = message::line(name);
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(AppError::invalid("invalid_name", "Give the device a name of up to 60 characters."));
    }
    let address = message::parse_address(address)
        .ok_or_else(|| {
            AppError::invalid("invalid_email_address", "Enter one address, such as name@kindle.com.")
        })?
        .to_string();
    let device = Ereader { id: new_id(), name, address, created_at: now_ms() };
    let added = db::query(
        "INSERT INTO ereader_devices (id, user_id, name, address, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE (SELECT COUNT(*) FROM ereader_devices WHERE user_id = ?2) < ?6",
    )
    .bind(&device.id)
    .bind(&viewer.user_id)
    .bind(&device.name)
    .bind(&device.address)
    .bind(device.created_at)
    .bind(MAX_DEVICES)
    .execute(&app.db.write)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            AppError::conflict("device_exists", "You already have a device with that address.")
        }
        _ => error.into(),
    })?;
    if added.rows_affected() == 0 {
        return Err(AppError::conflict("too_many_devices", "There can be 5 devices. Remove one first."));
    }
    Ok(device)
}

pub async fn remove_device(app: &App, viewer: &Viewer, id: &str) -> Result<()> {
    let gone = db::query("DELETE FROM ereader_devices WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&viewer.user_id)
        .execute(&app.db.write)
        .await?;
    if gone.rows_affected() == 0 { Err(no_device()) } else { Ok(()) }
}

pub async fn history(app: &App, viewer: &Viewer) -> Result<Vec<Sending>> {
    Ok(db::query_as(
        "SELECT id, title, device, state, error, created_at, finished_at FROM ereader_sends
         WHERE user_id = ? ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(&viewer.user_id)
    .bind(SHOWN)
    .fetch_all(&app.db.read)
    .await?)
}

/// The one file that is sent for an edition, if this person may have it.
struct Book {
    title: String,
    file: FileLocation,
    size: u64,
}

/// Every rule about who may have the file: their libraries, their age rating and whether they
/// may download.
async fn book(app: &App, viewer: &Viewer, edition_id: &str, max: u64) -> Result<Book> {
    let (title, mut files) = catalog::edition_files(&app.db.read, viewer, edition_id).await?;
    may_download(viewer)?;
    let (kind, _) = catalog::edition_length(&app.db.read, viewer, edition_id).await?;
    if kind != EditionKind::Ebook || files.len() != 1 {
        return Err(AppError::invalid("not_an_ebook", "Only an ebook or comic in one file can be sent."));
    }
    let file = files.remove(0);
    if !SENT.contains(&file.format.as_str()) {
        return Err(AppError::invalid("unsendable_format", "This format can't be sent to an e-reader."));
    }
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = ObjectKey::new(file.path.clone()).map_err(AppError::internal)?;
    let size = storage.stat(&key).await.map_err(storage_error)?.size;
    if size > max {
        return Err(AppError::invalid(
            "book_too_large",
            format!("This book is larger than the {} MB that can be sent by email.", max / (1024 * 1024)),
        ));
    }
    Ok(Book { title, file, size })
}

fn check_kindle(address: &str, format: &str) -> Result<()> {
    let kindle = address
        .rsplit_once('@')
        .is_some_and(|(_, d)| ["kindle.com", "free.kindle.com"].iter().any(|k| d.eq_ignore_ascii_case(k)));
    if kindle && !KINDLE_SENT.contains(&format) {
        return Err(AppError::invalid(
            "unsendable_format",
            "Kindle takes EPUB and PDF by email, and this book is neither.",
        ));
    }
    Ok(())
}

/// Checks everything, records the sending and queues it.
pub async fn send(app: &App, viewer: &Viewer, device_id: &str, edition_id: &str) -> Result<Sending> {
    app.instance.check_transfer()?;
    let settings = email::settings(app).await?.filter(|s| s.enabled).ok_or_else(not_set_up)?;
    let (device, address): (String, String) =
        db::query_as("SELECT name, address FROM ereader_devices WHERE id = ? AND user_id = ?")
            .bind(device_id)
            .bind(&viewer.user_id)
            .fetch_optional(&app.db.read)
            .await?
            .ok_or_else(no_device)?;
    if bounces::blocked(&app.db, &address).await? {
        return Err(AppError::conflict("address_bounces", BOUNCING));
    }
    let max = u64::try_from(settings.max_attachment_mb).unwrap_or(0) * 1024 * 1024;
    let book = book(app, viewer, edition_id, max).await?;
    check_kindle(&address, &book.file.format)?;
    let now = now_ms();
    db::query("DELETE FROM ereader_sends WHERE created_at < ?")
        .bind(now - KEPT_MS)
        .execute(&app.db.write)
        .await?;
    let sending = Sending {
        id: new_id(),
        title: book.title,
        device,
        state: SendState::Queued,
        error: None,
        created_at: now,
        finished_at: None,
    };
    // Counted and inserted in one statement, so that requests sent at once can't pass the limit.
    let added = db::query(
        "INSERT INTO ereader_sends (id, user_id, edition_id, title, device, address, state, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7
         WHERE (SELECT COUNT(*) FROM ereader_sends WHERE user_id = ?2 AND created_at > ?7 - ?8) < ?9
           AND (SELECT COUNT(*) FROM ereader_sends WHERE user_id = ?2 AND created_at > ?7 - ?10) < ?11
           -- The queue is shared, so one person may only hold a little of it.
           AND (SELECT COUNT(*) FROM ereader_sends WHERE user_id = ?2 AND state IN ('queued', 'sending')) < ?12
           AND (SELECT COUNT(*) FROM ereader_sends WHERE state IN ('queued', 'sending')) < ?13",
    )
    .bind(&sending.id)
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(&sending.title)
    .bind(&sending.device)
    .bind(&address)
    .bind(now)
    .bind(HOUR_MS)
    .bind(PER_HOUR)
    .bind(DAY_MS)
    .bind(PER_DAY)
    .bind(WAITING_EACH)
    .bind(BOOKS_WAITING)
    .execute(&app.db.write)
    .await?;
    if added.rows_affected() == 0 {
        let waiting: i64 =
            db::query_scalar("SELECT COUNT(*) FROM ereader_sends WHERE state IN ('queued', 'sending')")
                .fetch_one(&app.db.read)
                .await?;
        if waiting >= BOOKS_WAITING {
            return Err(AppError::unavailable(
                "mail_busy",
                "Too many books are waiting to be sent. Try again shortly.",
            ));
        }
        return Err(AppError::too_many(
            "too_many_sendings",
            format!(
                "You can send {PER_HOUR} books an hour and {PER_DAY} a day, {WAITING_EACH} at a time. \
                 Try again later."
            ),
        ));
    }
    app.mail.post_book();
    Ok(sending)
}

/// Sorts out what a restart or a failure here interrupted. What the mail server may already have taken is not
/// sent again by itself, since the person can ask for that. The rest goes back in the queue.
pub async fn recover(app: &App) -> Result<()> {
    for (which, why) in [
        ("handed_over", "Sending it was interrupted. It may or may not have arrived."),
        ("attempts >= 3", "The server stopped each time it was tried."),
    ] {
        db::query(sqlx::AssertSqlSafe(format!(
            "UPDATE ereader_sends SET state = 'failed', finished_at = ?, error = ?
             WHERE state = 'sending' AND {which}"
        )))
        .bind(now_ms())
        .bind(why)
        .execute(&app.db.write)
        .await?;
    }
    db::query("UPDATE ereader_sends SET state = 'queued' WHERE state = 'sending'")
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// The whole file, no longer than it was found to be.
async fn read(app: &App, book: &Book) -> Result<Vec<u8>> {
    let file = &book.file;
    let storage = app
        .storage
        .open(&app.db.read, &file.location_id, &file.provider, &file.root)
        .await
        .map_err(storage_error)?;
    let key = ObjectKey::new(file.path.clone()).map_err(AppError::internal)?;
    let mut stream = storage.read(&key, None).await.map_err(storage_error)?;
    let changed =
        || AppError::conflict("file_changed", "The file changed or arrived incomplete while it was read.");
    let mut bytes = Vec::new();
    while let Some(piece) = stream.next().await {
        let piece = piece?;
        if (bytes.len() + piece.len()) as u64 > book.size {
            return Err(changed());
        }
        bytes.extend_from_slice(&piece);
    }
    if bytes.len() as u64 != book.size { Err(changed()) } else { Ok(bytes) }
}

async fn record(app: &App, id: &str, state: SendState, error: Option<&str>) -> Result<()> {
    let finished = matches!(state, SendState::Accepted | SendState::Failed).then(now_ms);
    db::query("UPDATE ereader_sends SET state = ?, error = ?, finished_at = ? WHERE id = ?")
        .bind(state)
        .bind(error)
        .bind(finished)
        .bind(id)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// One attempt. Permissions are read again each time: they may have changed while it waited.
async fn attempt(app: &App, id: &str) -> std::result::Result<(), Failure> {
    let stopped = |why: String| Failure::Refused { permanent: true, code: None, reply: why };
    let gone = |error: AppError| stopped(error.to_string());
    let (user_id, edition_id, address): (String, String, String) =
        db::query_as("SELECT user_id, edition_id, address FROM ereader_sends WHERE id = ?")
            .bind(id)
            .fetch_one(&app.db.read)
            .await
            .map_err(|_| stopped("It was removed.".into()))?;
    let viewer = app
        .auth
        .usable_account(&user_id)
        .await
        .map_err(gone)?
        .ok_or_else(|| stopped("The account can no longer be used.".into()))?;
    let kept: bool =
        db::query_scalar("SELECT EXISTS (SELECT 1 FROM ereader_devices WHERE user_id = ? AND address = ?)")
            .bind(&user_id)
            .bind(&address)
            .fetch_one(&app.db.read)
            .await
            .map_err(AppError::from)
            .map_err(gone)?;
    if !kept {
        return Err(stopped("The device was removed.".into()));
    }
    if bounces::blocked(&app.db, &address).await.map_err(gone)? {
        return Err(stopped(BOUNCING.into()));
    }
    let ready = email::current(app)
        .await
        .map_err(gone)?
        .ok_or_else(|| stopped("Outgoing email was turned off.".into()))??;
    let book = book(app, &viewer, &edition_id, ready.max_attachment).await.map_err(gone)?;
    check_kindle(&address, &book.file.format).map_err(gone)?;
    // It may have been queued before either of these.
    if app.instance.suspended() {
        return Err(stopped("This server is suspended.".into()));
    }
    app.instance.check_transfer().map_err(gone)?;
    let bytes = read(app, &book).await.map_err(gone)?;
    let format = book.file.format.as_str();
    // A Kobo file is an EPUB with more in it, and keeps the name that says so.
    let extension = if format == "kepub" { "kepub.epub" } else { format };
    let file = message::File {
        name: message::file_name(&book.title, extension),
        content_type: content_type(format),
        bytes,
    };
    let language = Language::of(&app.db, &user_id).await.map_err(gone)?;
    let letter = message::build(&ready.from, &address, &book.title, language.book(), Some(file))
        .ok_or_else(|| stopped("The message could not be built.".into()))?;
    handed_over(app, id, true).await.map_err(gone)?;
    if let Err(failure) = smtp::send(&app.mail.outbound, &ready.server, &letter, BOOK_WITHIN).await {
        bounces::refused(&app.db, &address, &failure).await.map_err(gone)?;
        return Err(failure);
    }
    bounces::sent(&app.db, &letter, &address, Some(id)).await.map_err(gone)?;
    app.instance.sent(book.size);
    Ok(())
}

async fn handed_over(app: &App, id: &str, yes: bool) -> Result<()> {
    db::query("UPDATE ereader_sends SET handed_over = ? WHERE id = ?")
        .bind(yes)
        .bind(id)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// One attempt at a queued book, recording how it went. How long to wait before the next, if
/// there is to be one.
async fn step(app: &Arc<App>, id: &str) -> Result<Option<Duration>> {
    if app.jobs.is_stopping() {
        // Between attempts, so the next run can safely send it.
        db::query("UPDATE ereader_sends SET state = 'queued' WHERE id = ? AND state = 'sending'")
            .bind(id)
            .execute(&app.db.write)
            .await?;
        return Ok(None);
    }
    // Held until the outcome is written down, which a shutdown waits for.
    let _sending = app.sending.clone().read_owned().await;
    // Counted before it is made, so that one that brings the server down is not tried for ever.
    let number: Option<i64> = db::query_scalar(
        "UPDATE ereader_sends SET state = 'sending', attempts = attempts + 1
         WHERE id = ? AND state IN ('queued', 'sending') RETURNING attempts",
    )
    .bind(id)
    .fetch_optional(&app.db.write)
    .await?;
    let Some(number) = number else { return Ok(None) };
    let created: i64 = db::query_scalar("SELECT created_at FROM ereader_sends WHERE id = ?")
        .bind(id)
        .fetch_one(&app.db.read)
        .await?;
    if now_ms() - created > GOOD_FOR_MS {
        record(app, id, SendState::Failed, Some("It waited more than a day to be sent.")).await?;
        return Ok(None);
    }
    let Err(failure) = attempt(app, id).await else {
        record(app, id, SendState::Accepted, None).await?;
        return Ok(None);
    };
    handed_over(app, id, false).await?;
    let wait = usize::try_from(number - 1).ok().and_then(|n| RETRY_AFTER.get(n));
    if let Some(wait) = wait.filter(|_| failure.again()) {
        return Ok(Some(*wait));
    }
    tracing::warn!(error = %failure.detailed(), "a book could not be sent by email");
    // What this server found out is for the person; what the mail server said is not.
    let why = match &failure {
        Failure::Refused { code: None, permanent: true, reply } => reply.clone(),
        other => other.brief(),
    };
    record(app, id, SendState::Failed, Some(&why)).await?;
    Ok(None)
}

async fn deliver(app: &Weak<App>, id: &str) -> Result<()> {
    loop {
        let Some(strong) = app.upgrade() else { return Ok(()) };
        let next = step(&strong, id).await?;
        drop(strong);
        match next {
            Some(wait) => tokio::time::sleep(wait).await,
            None => return Ok(()),
        }
    }
}

/// Sends the queued books one at a time, oldest first.
pub async fn work(app: Weak<App>, wake: Arc<Notify>) {
    loop {
        let next: sqlx::Result<Option<String>> = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            db::query_scalar(
                "SELECT id FROM ereader_sends WHERE state = 'queued' ORDER BY created_at, id LIMIT 1",
            )
            .fetch_optional(&app.db.read)
            .await
        };
        let sent = match next {
            Ok(Some(id)) => deliver(&app, &id).await,
            Ok(None) => {
                wake.notified().await;
                continue;
            }
            Err(error) => Err(error.into()),
        };
        if let Err(error) = sent {
            tracing::error!(%error, "cannot send a queued book");
            tokio::time::sleep(Duration::from_secs(60)).await;
            // Nothing else sends books, so one still marked as being sent was left behind.
            if let Some(app) = app.upgrade()
                && let Err(error) = recover(&app).await
            {
                tracing::error!(%error, "cannot put an interrupted book back");
            }
        }
    }
}
