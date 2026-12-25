//! Fetching books into the folder an administrator chose, one at a time. The queue is a
//! table, so it survives restarts.
//!
//! A book is put together in a hidden folder that scans pass over, and then moved to a
//! folder of its own that did not exist before. Nothing that was already there is opened
//! for writing, renamed or removed.

use crate::db;
use crate::db::Conn;
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::io::AsyncWriteExt;
use utoipa::ToSchema;

use super::{About, FileKind, Plan, PlanFile, enabled_provider, file_name};
use crate::App;
use crate::auth::Viewer;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};

const MB: u64 = 1024 * 1024;
/// Where books are put together, inside the chosen folder. Scans skip hidden folders.
const STAGING: &str = ".shelfphonic-incoming";
const MAX_QUEUED: i64 = 20;
const MAX_QUEUED_EACH: i64 = 5;
/// One person's share of what a source gives the server in a day, as a fraction of it.
/// Administrators are held only to the whole.
const SHARE: i64 = 4;
const MAX_EBOOK: u64 = 200 * MB;
const MAX_AUDIO_FILE: u64 = 1024 * MB;
const MAX_IMAGE: u64 = 8 * MB;
const FILE_WITHIN: Duration = Duration::from_secs(60 * 60);
const BOOK_WITHIN: Duration = Duration::from_secs(12 * 60 * 60);
/// How often a running download looks whether it is still wanted and notes how far it is.
const LOOK_EVERY: u64 = 4 * MB;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How long finished downloads stay listed.
const KEEP_MS: i64 = 30 * DAY_MS;

#[derive(Serialize, ToSchema)]
pub struct Destination {
    pub library_id: String,
    pub library_name: String,
    /// The folder added books go to. Only shown to administrators.
    pub folder: Option<String>,
    /// Whether books can be added to this library.
    pub ready: bool,
}

/// The libraries a person can see; those without a folder only for an administrator.
pub async fn destinations(app: &App, viewer: &Viewer) -> Result<Vec<Destination>> {
    let rows: Vec<(String, String, Option<String>)> = db::query_as(
        "SELECT id, name, added_books_folder FROM libraries
         WHERE ?1 OR id IN (SELECT library_id FROM user_libraries WHERE user_id = ?2)
         ORDER BY name",
    )
    .bind(viewer.sees_all_libraries())
    .bind(&viewer.user_id)
    .fetch_all(&app.db.read)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|row| viewer.is_admin() || row.2.is_some())
        .map(|(library_id, library_name, folder)| Destination {
            library_id,
            library_name,
            ready: folder.is_some(),
            folder: folder.filter(|_| viewer.is_admin()),
        })
        .collect())
}

/// The folders of libraries on this computer, with the library of each.
async fn library_folders(app: &App) -> Result<Vec<(String, PathBuf)>> {
    let rows: Vec<(String, String)> =
        db::query_as("SELECT library_id, path FROM storage_locations WHERE provider = 'local'")
            .fetch_all(&app.db.write)
            .await?;
    Ok(rows.into_iter().map(|(library, path)| (library, PathBuf::from(path))).collect())
}

/// Chooses where a library's added books go, or with `None` that it takes none. `folder`
/// has been checked as a library folder is. One outside the library's folders becomes one
/// of them, so that scans find what is put there.
pub async fn set_destination(app: &App, library_id: &str, folder: Option<String>) -> Result<bool> {
    let exists: bool = db::query_scalar("SELECT EXISTS (SELECT 1 FROM libraries WHERE id = ?)")
        .bind(library_id)
        .fetch_one(&app.db.write)
        .await?;
    if !exists {
        return Err(AppError::not_found("library_not_found", "That library does not exist."));
    }
    let mut add = false;
    if let Some(folder) = &folder {
        let chosen = Path::new(folder);
        let (own, others): (Vec<_>, Vec<_>) =
            library_folders(app).await?.into_iter().partition(|(library, _)| library == library_id);
        if others.iter().any(|(_, path)| chosen.starts_with(path) || path.starts_with(chosen)) {
            return Err(AppError::conflict(
                "folder_shared",
                "That folder is part of another library, or holds one of its folders. Choose a \
                 folder for this library alone.",
            ));
        }
        let inside = own.iter().any(|(_, path)| chosen.starts_with(path));
        if !inside && own.iter().any(|(_, path)| path.starts_with(chosen)) {
            return Err(AppError::conflict(
                "folder_holds_library",
                "That folder holds one of this library's folders. Choose the library's folder, \
                 one inside it, or a separate one.",
            ));
        }
        add = !inside;
    }
    let mut tx = app.db.write.begin().await?;
    if add && let Some(folder) = &folder {
        db::query(
            "INSERT INTO storage_locations (id, library_id, provider, path, created_at)
             VALUES (?, ?, 'local', ?, ?)",
        )
        .bind(new_id())
        .bind(library_id)
        .bind(folder)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
    }
    db::query("UPDATE libraries SET added_books_folder = ? WHERE id = ?")
        .bind(folder)
        .bind(library_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(add)
}

fn no_folder() -> AppError {
    AppError::conflict(
        "no_folder",
        "No folder for added books is set for that library. An administrator can choose one in \
         Settings, under Content sources.",
    )
}

/// The chosen folder of a library, if it is still there and still part of the library.
async fn destination(app: &App, library_id: &str) -> Result<PathBuf> {
    let folder: Option<String> = db::query_scalar("SELECT added_books_folder FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(&app.db.write)
        .await?
        .flatten();
    let folder = folder.ok_or_else(no_folder)?;
    let folders = library_folders(app).await?;
    let gone = || {
        AppError::conflict(
            "folder_unavailable",
            "The folder for added books can't be used. Check that it exists, is still part of \
             the library and is allowed, or choose it again.",
        )
    };
    let found =
        tokio::task::spawn_blocking(move || dunce::canonicalize(&folder).ok().filter(|path| path.is_dir()))
            .await
            .map_err(AppError::internal)?
            .ok_or_else(gone)?;
    let roots = &app.config.media_roots;
    let part = folders.iter().any(|(library, path)| library == library_id && found.starts_with(path));
    let data = dunce::canonicalize(&app.config.data_dir).map_err(|_| gone())?;
    // Another library may have been given a folder here since this one was chosen.
    let shared = folders.iter().any(|(library, path)| {
        library != library_id && (found.starts_with(path) || path.starts_with(&found))
    });
    if !part
        || shared
        || (!roots.is_empty() && !roots.iter().any(|root| found.starts_with(root)))
        || found.starts_with(&data)
        || data.starts_with(&found)
    {
        return Err(gone());
    }
    Ok(found)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum DownloadState {
    Queued,
    Downloading,
    Done,
    Failed,
    Cancelled,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct QueuedBook {
    pub id: String,
    pub provider: String,
    pub item_id: String,
    pub title: String,
    /// Separated by commas.
    pub authors: String,
    pub library_id: String,
    pub library_name: String,
    /// Who asked. Only administrators see other people's.
    pub requested_by: Option<String>,
    pub state: DownloadState,
    pub error: Option<String>,
    /// Bytes fetched so far.
    pub bytes: i64,
    pub files_done: i64,
    pub files_total: i64,
    pub created_at: i64,
}

/// Your own, or for an administrator everyone's.
pub async fn list(app: &App, viewer: &Viewer) -> Result<Vec<QueuedBook>> {
    Ok(db::query_as(
        "SELECT d.id, d.provider, d.item_id, d.title, d.authors, d.library_id, l.name AS library_name,
                u.username AS requested_by, d.state, d.error, d.bytes, d.files_done, d.files_total,
                d.created_at
         FROM content_downloads d
         JOIN libraries l ON l.id = d.library_id
         LEFT JOIN users u ON u.id = d.requested_by
         WHERE NOT d.hidden AND (?1 OR d.requested_by = ?2 AND (?3 OR d.library_id IN
               (SELECT library_id FROM user_libraries WHERE user_id = ?2)))
         ORDER BY d.created_at DESC, d.id DESC LIMIT 100",
    )
    .bind(viewer.is_admin())
    .bind(&viewer.user_id)
    .bind(viewer.sees_all_libraries())
    .fetch_all(&app.db.read)
    .await?)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewDownload {
    /// Which source, such as `gutenberg`.
    pub provider: String,
    /// The `id` a search of that source gave.
    pub item_id: String,
    pub library_id: String,
}

async fn limits(db: &mut Conn, viewer: &Viewer, about: &About) -> Result<()> {
    let (all, own, today, own_today): (i64, i64, i64, i64) = db::query_as(
        "SELECT COUNT(*) FILTER (WHERE state IN ('queued', 'downloading')),
                COUNT(*) FILTER (WHERE state IN ('queued', 'downloading') AND requested_by = ?1),
                COUNT(*) FILTER (WHERE provider = ?2 AND (state = 'queued' OR started_at > ?3)),
                COUNT(*) FILTER (WHERE provider = ?2 AND (state = 'queued' OR started_at > ?3)
                                   AND requested_by = ?1)
         FROM content_downloads",
    )
    .bind(&viewer.user_id)
    .bind(about.id.as_ref())
    .bind(now_ms() - DAY_MS)
    .fetch_one(db)
    .await?;
    if all >= MAX_QUEUED || own >= MAX_QUEUED_EACH {
        return Err(AppError::conflict(
            "queue_full",
            "Wait for the books in the queue to finish, or cancel one.",
        ));
    }
    if today >= about.daily_limit {
        return Err(AppError::conflict(
            "daily_limit",
            format!(
                "This server has added as many books from {} as it does in a day ({}). Try \
                 again tomorrow.",
                about.name, about.daily_limit
            ),
        ));
    }
    let share = (about.daily_limit / SHARE).max(1);
    if !viewer.is_admin() && own_today >= share {
        return Err(AppError::conflict(
            "daily_limit",
            format!("You have added {share} books from {} in a day. Try again tomorrow.", about.name),
        ));
    }
    Ok(())
}

/// Puts a book in the queue. The library has been checked to be one the person can see.
pub async fn queue(app: &App, viewer: &Viewer, new: NewDownload) -> Result<String> {
    let provider = enabled_provider(&app.content, &app.db, &new.provider).await?;
    let about = provider.about();
    let folder = destination(app, &new.library_id).await?;
    // Before asking the source anything.
    limits(&mut *app.db.write.acquire().await?, viewer, about).await?;
    // The title and authors are the source's word, not the browser's.
    let plan = provider.plan(&new.item_id).await?;
    let earlier: Vec<(DownloadState, Option<String>)> = db::query_as(
        "SELECT state, folder FROM content_downloads
         WHERE provider = ? AND item_id = ? AND library_id = ? AND state IN ('queued', 'downloading', 'done')",
    )
    .bind(about.id.as_ref())
    .bind(&new.item_id)
    .bind(&new.library_id)
    .fetch_all(&app.db.write)
    .await?;
    let already = || AppError::conflict("already_added", "That book is already added or on its way.");
    for (state, added) in earlier {
        // One that was added and then deleted by hand may be added again.
        if state != DownloadState::Done || added.is_some_and(|added| Path::new(&added).exists()) {
            return Err(already());
        }
    }
    if target(&folder, about, &new.item_id, &plan).try_exists().unwrap_or(true) {
        return Err(already());
    }
    // Counted again with the writing, so that asking many times at once gains nothing.
    let mut tx = app.db.write.begin().await?;
    limits(&mut tx, viewer, about).await?;
    let id = new_id();
    db::query(
        "INSERT INTO content_downloads
             (id, provider, item_id, title, authors, library_id, requested_by, files_total, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(about.id.as_ref())
    .bind(&new.item_id)
    .bind(&plan.title)
    .bind(plan.authors.join(", "))
    .bind(&new.library_id)
    .bind(&viewer.user_id)
    .bind(i64::try_from(plan.files.len()).unwrap_or(i64::MAX))
    .bind(now_ms())
    .execute(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => already(),
        _ => e.into(),
    })?;
    tx.commit().await?;
    app.content.downloads_waiting.notify_one();
    Ok(id)
}

/// Cancels a download that has not finished, or takes a finished one off the list. Books
/// that were added stay.
pub async fn dismiss(app: &App, viewer: &Viewer, id: &str) -> Result<()> {
    let done = db::query(
        "UPDATE content_downloads
         SET hidden = CASE WHEN state IN ('queued', 'downloading') THEN FALSE ELSE TRUE END,
             finished_at = COALESCE(finished_at, ?4),
             state = CASE WHEN state IN ('queued', 'downloading') THEN 'cancelled' ELSE state END
         WHERE id = ?1 AND NOT hidden AND (?2 OR requested_by = ?3)",
    )
    .bind(id)
    .bind(viewer.is_admin())
    .bind(&viewer.user_id)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("download_not_found", "That download does not exist."));
    }
    Ok(())
}

/// `Author/Title (Source 123)` under the chosen folder.
fn target(folder: &Path, about: &About, item_id: &str, plan: &Plan) -> PathBuf {
    let author = plan.authors.first().map_or("Unknown author", String::as_str);
    // Sources that number their books may have the same title twice.
    // Only a short number: a plugin chooses its ids, and the name has to fit.
    let numbered = item_id.len() <= 20 && item_id.bytes().all(|b| b.is_ascii_digit());
    let number = if numbered { item_id } else { "" };
    let label = format!(" ({} {number}", file_name(&about.name, 60));
    let label = format!("{})", label.trim_end());
    let title = file_name(&plan.title, 150usize.saturating_sub(label.len()));
    folder.join(file_name(author, 100)).join(format!("{title}{label}"))
}

#[derive(FromRow)]
struct Waiting {
    id: String,
    provider: String,
    item_id: String,
    library_id: String,
    requested_by: Option<String>,
}

async fn claim(app: &App) -> Result<Option<Waiting>> {
    Ok(db::query_as(
        "UPDATE content_downloads SET state = 'downloading', started_at = ?
         WHERE id = (SELECT id FROM content_downloads WHERE state = 'queued' ORDER BY created_at, id LIMIT 1)
         RETURNING id, provider, item_id, library_id, requested_by",
    )
    .bind(now_ms())
    .fetch_optional(&app.db.write)
    .await?)
}

enum Stopped {
    /// Someone withdrew the wish for this book.
    Unwanted,
    Because(String),
}

impl From<AppError> for Stopped {
    fn from(error: AppError) -> Self {
        Self::Because(error.to_string())
    }
}

impl From<super::Failure> for Stopped {
    fn from(failure: super::Failure) -> Self {
        Self::Because(failure.to_string())
    }
}

impl From<std::io::Error> for Stopped {
    fn from(error: std::io::Error) -> Self {
        Self::Because(match error.kind() {
            std::io::ErrorKind::StorageFull => "The disk that holds the folder is full.".into(),
            std::io::ErrorKind::PermissionDenied => {
                "The server isn't allowed to write to the folder for added books.".into()
            }
            std::io::ErrorKind::ReadOnlyFilesystem => "The folder for added books is read-only.".into(),
            kind => format!("The files could not be written: {kind}."),
        })
    }
}

fn because(why: impl Into<String>) -> Stopped {
    Stopped::Because(why.into())
}

/// Notes how far a download is. False once it is no longer wanted.
async fn note(app: &App, id: &str, bytes: u64, files_done: usize) -> bool {
    db::query("UPDATE content_downloads SET bytes = ?, files_done = ? WHERE id = ? AND state = 'downloading'")
        .bind(i64::try_from(bytes).unwrap_or(i64::MAX))
        .bind(i64::try_from(files_done).unwrap_or(i64::MAX))
        .bind(id)
        .execute(&app.db.write)
        .await
        .is_ok_and(|done| done.rows_affected() == 1)
}

fn begins_well(kind: FileKind, start: &[u8]) -> bool {
    match kind {
        FileKind::Epub => start.starts_with(b"PK\x03\x04"),
        FileKind::Mp3 => {
            start.starts_with(b"ID3") || matches!(start, [0xff, second, ..] if second & 0xe0 == 0xe0)
        }
        FileKind::Jpeg => start.starts_with(&[0xff, 0xd8, 0xff]),
    }
}

/// How much of a book has arrived, over all its files.
struct Progress<'a> {
    id: &'a str,
    bytes: u64,
    files_done: usize,
    /// The most the whole book may take.
    most: u64,
    /// Whether that is what is left under the storage limit.
    full: bool,
}

async fn fetch_file(
    app: &App,
    provider: &dyn super::ContentProvider,
    file: &PlanFile,
    path: &Path,
    progress: &mut Progress<'_>,
) -> std::result::Result<(), Stopped> {
    let mut urls = file.urls.iter();
    let mut found = loop {
        let Some(url) = urls.next() else { return Err(because("The source has no file for this book.")) };
        match provider.file(url).await {
            Ok(found) => break found,
            Err(super::Failure::NotFound(_)) if urls.len() > 0 => {}
            Err(failure) => return Err(failure.into()),
        }
    };
    let each = match file.kind {
        FileKind::Epub => MAX_EBOOK,
        FileKind::Mp3 => MAX_AUDIO_FILE,
        FileKind::Jpeg => MAX_IMAGE,
    };
    let limit = each.min(progress.most.saturating_sub(progress.bytes));
    let too_large = || {
        if progress.full {
            return because("This server's storage limit is reached, so there isn't room for this book.");
        }
        because(format!(
            "The book is larger than this server accepts ({} MB for a whole book, \
             SHELFPHONIC_CONTENT_MAX_BOOK_MB).",
            app.config.content_max_book_mb
        ))
    };
    if found.header("content-type").is_some_and(|kind| kind.starts_with("text/html")) {
        return Err(because("The source sent a web page instead of the file."));
    }
    let promised: Option<u64> = found.header("content-length").and_then(|v| v.parse().ok());
    if promised.is_some_and(|length| length > limit) {
        return Err(too_large());
    }
    let mut out = tokio::fs::OpenOptions::new().write(true).create_new(true).open(path).await?;
    let (mut written, mut looked, mut start) = (0u64, 0u64, Vec::with_capacity(4));
    while let Some(piece) = found.chunk().await.map_err(|_| because("The download broke off. Try again."))? {
        written += piece.len() as u64;
        if written > limit {
            return Err(too_large());
        }
        start.extend(piece.iter().take(4usize.saturating_sub(start.len())));
        out.write_all(&piece).await?;
        if written - looked >= LOOK_EVERY {
            looked = written;
            if !note(app, progress.id, progress.bytes + written, progress.files_done).await {
                return Err(Stopped::Unwanted);
            }
        }
    }
    if written == 0 || promised.is_some_and(|length| length != written) {
        return Err(because("The file arrived incomplete. Try again."));
    }
    if !begins_well(file.kind, &start) {
        return Err(because("The source sent something other than the expected file."));
    }
    out.sync_all().await?;
    progress.bytes += written;
    Ok(())
}

/// Whether there is a real folder at `path`, making one if there is nothing.
async fn folder_at(path: &Path) -> std::result::Result<(), Stopped> {
    match tokio::fs::create_dir(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            // A link would lead the book somewhere nobody chose.
            if tokio::fs::symlink_metadata(path).await?.is_dir() {
                Ok(())
            } else {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Err(because(format!("“{name}” in the folder for added books is not a folder.")))
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// Removes what one download put in the hidden folder, and that folder once it is empty.
async fn clear_staging(folder: &Path, id: &str) {
    let staging = folder.join(STAGING);
    let real = tokio::fs::symlink_metadata(&staging).await.is_ok_and(|found| found.is_dir());
    if !real {
        return;
    }
    if let Err(error) = tokio::fs::remove_dir_all(staging.join(id)).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "cannot remove a partly downloaded book");
    }
    // Fails while another is in it, which is as it should be.
    let _ = tokio::fs::remove_dir(&staging).await;
}

/// Whether whoever asked may still add to that library. It may be hours since they did.
async fn still_allowed(app: &App, job: &Waiting) -> Result<bool> {
    Ok(db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM usable_accounts u WHERE u.id = ?1 AND (u.role = 'admin'
           OR u.can_add_books AND (u.all_libraries OR EXISTS
              (SELECT 1 FROM user_libraries WHERE user_id = u.id AND library_id = ?2))))",
    )
    .bind(&job.requested_by)
    .bind(&job.library_id)
    .fetch_one(&app.db.write)
    .await?)
}

/// Fetches one book and moves it into place. Returns where it is now.
async fn fetch_book(app: &App, job: &Waiting, folder: &Path) -> std::result::Result<PathBuf, Stopped> {
    if !still_allowed(app, job).await? {
        return Err(because("Whoever asked for this may no longer add it."));
    }
    let provider = enabled_provider(&app.content, &app.db, &job.provider).await?;
    // Searches give up after a while behind others. A queued book has no one waiting on it.
    let plan = loop {
        match provider.plan(&job.item_id).await {
            Err(super::Failure::Busy(_)) => tokio::time::sleep(Duration::from_secs(1)).await,
            plan => break plan?,
        }
    };
    let target = target(folder, provider.about(), &job.item_id, &plan);
    let exists = || because("A folder for this book is already there. Nothing was changed.");
    if target.try_exists()? {
        return Err(exists());
    }
    let staging = folder.join(STAGING);
    folder_at(&staging).await?;
    let work = staging.join(&job.id);
    tokio::fs::create_dir(&work).await?;
    let most = app.config.content_max_book_mb.saturating_mul(MB);
    let room = crate::instance::usage::room(app).await.map_err(|error| because(error.to_string()))?;
    let full = room.is_some_and(|room| room < most);
    let mut progress =
        Progress { id: &job.id, bytes: 0, files_done: 0, most: room.map_or(most, |r| r.min(most)), full };
    for file in &plan.files {
        if !note(app, &job.id, progress.bytes, progress.files_done).await {
            return Err(Stopped::Unwanted);
        }
        let path = work.join(&file.name);
        let fetched =
            tokio::time::timeout(FILE_WITHIN, fetch_file(app, provider.as_ref(), file, &path, &mut progress))
                .await
                .unwrap_or_else(|_| Err(because("A file took longer than an hour to arrive.")));
        match fetched {
            Ok(()) => {}
            Err(Stopped::Because(why)) if file.optional => {
                tracing::info!(download = %job.id, why, "added a book without one of its extras");
                let _ = tokio::fs::remove_file(&path).await;
            }
            Err(stopped) => return Err(stopped),
        }
        progress.files_done += 1;
    }
    if !note(app, &job.id, progress.bytes, progress.files_done).await {
        return Err(Stopped::Unwanted);
    }
    let author = target.parent().ok_or_else(|| because("The book has no folder."))?;
    folder_at(author).await?;
    // Never onto something that is there: a move may replace an empty folder.
    if target.try_exists()? {
        return Err(exists());
    }
    tokio::fs::rename(&work, &target).await?;
    // Remembered, so that it counts towards a storage limit even once no library holds it.
    if let Some(path) = target.to_str() {
        let noted = db::query("INSERT INTO added_folders (path) VALUES (?) ON CONFLICT DO NOTHING")
            .bind(path)
            .execute(&app.db.write)
            .await;
        if let Err(error) = noted {
            tracing::error!(%error, "cannot record an added book's folder");
        }
    }
    Ok(target)
}

/// Looks for the new book once no scan is partway through the library, which might already
/// have passed where it went.
fn scan_soon(app: Weak<App>, library_id: String, requested_by: Option<String>) {
    tokio::spawn(async move {
        loop {
            let Some(app) = app.upgrade() else { return };
            match app.jobs.is_scanning(&library_id).await {
                Ok(true) => {}
                Ok(false) => {
                    if let Err(error) =
                        app.jobs.enqueue_scan(&library_id, false, false, requested_by.as_deref()).await
                    {
                        tracing::warn!(%error, "cannot scan for an added book");
                    }
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot scan for an added book");
                    return;
                }
            }
            drop(app);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

async fn download(weak: &Weak<App>, app: &App, job: Waiting) -> Result<()> {
    let folder = destination(app, &job.library_id).await;
    let outcome = match &folder {
        Ok(folder) => {
            let outcome = tokio::time::timeout(BOOK_WITHIN, fetch_book(app, &job, folder))
                .await
                .unwrap_or_else(|_| Err(because("The book took longer than twelve hours.")));
            clear_staging(folder, &job.id).await;
            outcome
        }
        Err(error) => Err(because(error.to_string())),
    };
    let (state, error, added) = match outcome {
        Ok(target) => (DownloadState::Done, None, Some(target)),
        Err(Stopped::Because(why)) => (DownloadState::Failed, Some(why), None),
        Err(Stopped::Unwanted) => return Ok(()),
    };
    // Where someone cancelled at the last moment, the book is here all the same, and says so.
    db::query(
        "UPDATE content_downloads SET state = ?2, error = ?3, folder = ?4, finished_at = ?5
         WHERE id = ?1 AND (state = 'downloading' OR ?2 = 'done')",
    )
    .bind(&job.id)
    .bind(state)
    .bind(error)
    .bind(added.as_ref().and_then(|path| path.to_str()))
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    if added.is_some() {
        scan_soon(weak.clone(), job.library_id, job.requested_by);
    }
    Ok(())
}

/// Puts downloads cut off by a restart back in the queue, without what they had fetched.
async fn recover(app: &App) -> Result<()> {
    let cut: Vec<(String, String)> =
        db::query_as("SELECT id, library_id FROM content_downloads WHERE state = 'downloading'")
            .fetch_all(&app.db.write)
            .await?;
    for (id, library) in cut {
        if let Ok(folder) = destination(app, &library).await {
            clear_staging(&folder, &id).await;
        }
    }
    db::query("UPDATE content_downloads SET state = 'queued' WHERE state = 'downloading'")
        .execute(&app.db.write)
        .await?;
    Ok(())
}

async fn forget_old(app: &App) -> Result<()> {
    db::query(
        "DELETE FROM content_downloads
         WHERE state IN ('failed', 'cancelled') AND finished_at < ?1
            OR hidden AND finished_at < ?1",
    )
    .bind(now_ms() - KEEP_MS)
    .execute(&app.db.write)
    .await?;
    Ok(())
}

pub async fn work(weak: Weak<App>) {
    let Some(wake) = weak.upgrade().map(|app| app.content.downloads_waiting.clone()) else { return };
    if let Some(app) = weak.upgrade()
        && let Err(error) = recover(&app).await
    {
        tracing::error!(%error, "cannot restart added books");
    }
    loop {
        let Some(app) = weak.upgrade() else { return };
        if let Err(error) = forget_old(&app).await {
            tracing::warn!(%error, "cannot tidy the list of added books");
        }
        let next = if app.instance.suspended() { Ok(None) } else { claim(&app).await };
        match next {
            Ok(Some(job)) => {
                let id = job.id.clone();
                if let Err(error) = download(&weak, &app, job).await {
                    tracing::error!(download = %id, %error, "cannot record an added book");
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "cannot read the queue of added books"),
        }
        drop(app);
        let _ = tokio::time::timeout(Duration::from_secs(60), wake.notified()).await;
    }
}
