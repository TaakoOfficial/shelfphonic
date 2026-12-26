//! Brings the catalog in line with storage. The rules that protect the library are in
//! docs/architecture/overview.md.

use crate::db;
mod apply;
mod group;
mod read;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use shelfphonic_storage::{ListEntry, ObjectMeta, StorageError, StorageProvider};
use sqlx::FromRow;
use tokio::time::Instant;
use utoipa::ToSchema;

use crate::App;
use crate::catalog::{EditionKind, EditionStatus, write};
use crate::db::now_ms;
use crate::instance::usage;
use crate::jobs::{Control, Stop};
use crate::webhooks::Event;
use group::{FoundBook, FoundEdition};
use read::ReadFailure;
pub(crate) use read::{ReadFile, build_chapters, order_tracks};

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct ScanProgress {
    /// Books found in storage.
    #[schema(required = true)]
    pub found: u64,
    #[schema(required = true)]
    pub processed: u64,
    #[schema(required = true)]
    pub added: u64,
    #[schema(required = true)]
    pub updated: u64,
    #[schema(required = true)]
    pub moved: u64,
    #[schema(required = true)]
    pub unchanged: u64,
    #[schema(required = true)]
    pub missing: u64,
    /// Files that could not be read. Their books are still listed.
    #[schema(required = true)]
    pub unreadable_files: u64,
    /// Folders that could not be opened.
    #[schema(required = true)]
    pub unreadable_folders: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("stopped")]
    Stopped(Stop),
    #[error("{0}")]
    Failed(String),
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct ScanRequest {
    pub job_id: String,
    pub library_id: String,
    pub full: bool,
    pub allow_empty: bool,
}

#[derive(Debug, Clone, FromRow)]
struct Location {
    id: String,
    provider: String,
    path: String,
}

/// An edition as the database remembers it.
struct Known {
    id: String,
    work_id: String,
    location_id: String,
    root: String,
    fingerprint: String,
    present: bool,
    pinned: bool,
    /// What its Calibre record looked like when it was read.
    sidecar: Option<String>,
    /// path -> (size, modified)
    files: HashMap<String, (i64, i64)>,
}

struct Listed {
    location: Location,
    storage: Arc<dyn StorageProvider>,
    books: Vec<FoundBook>,
    /// Folders that could not be read; `None` means any part may be incomplete.
    unreadable: Vec<Option<String>>,
}

impl Listed {
    /// True when a listing gap could explain what we see (or don't) at `root`.
    fn uncertain(&self, root: &str) -> bool {
        let inside = |child: &str, parent: &str| {
            child == parent || child.strip_prefix(parent).is_some_and(|rest| rest.starts_with('/'))
        };
        self.unreadable.iter().any(|gap| match gap {
            Some(prefix) => inside(root, prefix) || inside(prefix, root),
            None => true,
        })
    }
}

/// One book to read and store.
struct Task {
    book: FoundBook,
    location_id: String,
    storage: Arc<dyn StorageProvider>,
    /// Indexes into `book.editions` that need reading.
    changed: Vec<usize>,
}

struct Reporter<'a> {
    app: &'a App,
    job_id: &'a str,
    progress: ScanProgress,
    last: Instant,
    /// The first books this scan made, and how many it made in all.
    created: Vec<String>,
    created_count: u64,
}

impl Reporter<'_> {
    async fn save(&mut self) -> Result<(), sqlx::Error> {
        self.last = Instant::now();
        let json = serde_json::to_string(&self.progress).unwrap_or_else(|_| "{}".to_owned());
        db::query("UPDATE jobs SET progress = ? WHERE id = ?")
            .bind(json)
            .bind(self.job_id)
            .execute(&self.app.db.write)
            .await
            .map(drop)
    }

    fn created(&mut self, ids: Vec<String>) {
        self.created_count += ids.len() as u64;
        let room = NAMED.saturating_sub(self.created.len());
        self.created.extend(ids.into_iter().take(room));
    }

    async fn tick(&mut self) -> Result<(), sqlx::Error> {
        if self.last.elapsed() >= Duration::from_millis(500) { self.save().await } else { Ok(()) }
    }
}

/// Books named in one announcement. The count says how many there were.
const NAMED: usize = 50;

async fn announce_books(app: &App, library_id: &str, report: &Reporter<'_>) -> Result<(), sqlx::Error> {
    if report.created_count == 0 {
        return Ok(());
    }
    let library: Option<String> = db::query_scalar("SELECT name FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(&app.db.read)
        .await?;
    let Some(library) = library else { return Ok(()) };
    let mut books = Vec::new();
    for id in &report.created {
        let title: Option<String> = db::query_scalar("SELECT title FROM works WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db.read)
            .await?;
        if let Some(title) = title {
            books.push(serde_json::json!({ "id": id, "title": title }));
        }
    }
    app.webhooks
        .emit(
            Event::BooksAdded,
            serde_json::json!({
                "library": { "id": library_id, "name": library },
                "count": report.created_count,
                "books": books,
            }),
        )
        .await;
    Ok(())
}

pub async fn run(app: &App, request: &ScanRequest, control: &Control) -> Result<(), ScanError> {
    let mut report = Reporter {
        app,
        job_id: &request.job_id,
        progress: ScanProgress::default(),
        last: Instant::now(),
        created: Vec::new(),
        created_count: 0,
    };
    let result = scan(app, request, control, &mut report).await;
    // Books stored before a scan failed or was stopped are in the library all the same.
    // Telling about them must not change how the scan went.
    if let Err(error) = announce_books(app, &request.library_id, &report).await {
        tracing::warn!(%error, "cannot tell webhooks about new books");
    }
    report.save().await?;
    result
}

async fn scan(
    app: &App,
    request: &ScanRequest,
    control: &Control,
    report: &mut Reporter<'_>,
) -> Result<(), ScanError> {
    let locations: Vec<Location> =
        db::query_as("SELECT id, provider, path FROM storage_locations WHERE library_id = ? ORDER BY id")
            .bind(&request.library_id)
            .fetch_all(&app.db.read)
            .await?;
    if locations.is_empty() {
        return Err(ScanError::Failed("This library has no folders yet.".into()));
    }
    let known = load_known(app, &request.library_id).await?;

    // List everything first: a book can move from one location to another.
    let mut listed = Vec::new();
    let mut problems = Vec::new();
    for location in locations {
        control.check().map_err(ScanError::Stopped)?;
        let expected: usize =
            known.iter().filter(|k| k.present && k.location_id == location.id).map(|k| k.files.len()).sum();
        let result = list(app, &location, expected, request.allow_empty, control).await;
        let error = match &result {
            Err(ListError::Stopped(stop)) => return Err(ScanError::Stopped(*stop)),
            Err(ListError::Offline(reason)) => Some(reason.clone()),
            Ok(_) => None,
        };
        set_location_status(app, &location.id, error.as_deref()).await?;
        match (result, error) {
            (Ok(found), _) => listed.push(found),
            (_, Some(reason)) => problems.push(format!("{}: {reason}", location.path)),
            _ => {}
        }
    }

    let found_roots: HashSet<(&str, &str)> = listed
        .iter()
        .flat_map(|l| l.books.iter().map(move |b| (l, b)))
        .flat_map(|(l, b)| b.editions.iter().map(move |e| (l.location.id.as_str(), e.root.as_str())))
        .collect();
    // Known editions that are certainly gone from where they were.
    let mut vanished: HashSet<&str> = known
        .iter()
        .filter(|k| !found_roots.contains(&(k.location_id.as_str(), k.root.as_str())))
        .filter(|k| listed.iter().any(|l| l.location.id == k.location_id && !l.uncertain(&k.root)))
        .map(|k| k.id.as_str())
        .collect();

    let by_root: HashMap<(&str, &str), &Known> =
        known.iter().map(|k| ((k.location_id.as_str(), k.root.as_str()), k)).collect();
    report.progress.found = listed.iter().map(|l| l.books.len() as u64).sum();
    report.progress.unreadable_folders = listed.iter().map(|l| l.unreadable.len() as u64).sum();

    let mut tasks = Vec::new();
    for source in &listed {
        for book in &source.books {
            let changed: Vec<usize> = book
                .editions
                .iter()
                .enumerate()
                .filter(|(_, edition)| {
                    match by_root.get(&(source.location.id.as_str(), edition.root.as_str())) {
                        // Files may be hidden by the gap; don't record them as removed.
                        Some(_) if source.uncertain(&edition.root) => false,
                        Some(known) => {
                            request.full
                                || !known.present
                                || !same_files(known, edition)
                                || known.sidecar.as_deref() != book.sidecar.as_ref().map(|s| &*s.stamp)
                        }
                        None => true,
                    }
                })
                .map(|(index, _)| index)
                .collect();
            if changed.is_empty() {
                report.progress.unchanged += 1;
                report.progress.processed += 1;
            } else {
                tasks.push(Task {
                    book: book.clone(),
                    location_id: source.location.id.clone(),
                    storage: source.storage.clone(),
                    changed,
                });
            }
        }
    }
    report.save().await?;

    let tools = app.audio_tools();
    let has_audio =
        tasks.iter().any(|t| t.changed.iter().any(|&i| t.book.editions[i].kind == EditionKind::Audiobook));
    if has_audio && !tools.available().await {
        return Err(ScanError::Failed(
            "FFprobe could not be started, so audiobooks can't be read. Install FFmpeg or set \
             SHELFPHONIC_FFPROBE."
                .into(),
        ));
    }

    // Under a storage limit, what each book would add is checked against what is left. Books
    // that have gone make room at once.
    let limit = app.instance.settings().limits.max_storage_bytes;
    let mut stored = match limit {
        Some(_) => {
            let gone: u64 =
                known.iter().filter(|k| k.present && vanished.contains(k.id.as_str())).map(known_size).sum();
            usage::stored_bytes(app)
                .await
                .map_err(|error| ScanError::Failed(error.to_string()))?
                .saturating_sub(gone)
        }
        None => 0,
    };
    let mut refused = 0u64;

    let covers = app.config.covers_dir();
    let pdftoppm = app.config.pdftoppm.as_str();
    let mut results = futures::stream::iter(tasks.into_iter().map(|task| {
        let (tools, covers) = (&tools, &covers);
        async move {
            let read = read::read_book(&task, tools, pdftoppm, covers).await;
            (task, read)
        }
    }))
    .buffer_unordered(app.config.scan_workers);
    let mut unfetched: Vec<String> = Vec::new();

    while let Some((task, read)) = results.next().await {
        control.check().map_err(ScanError::Stopped)?;
        let read = match read {
            Ok(read) => read,
            Err(ReadFailure::Offline(reason)) => {
                set_location_status(app, &task.location_id, Some(&reason)).await?;
                return Err(ScanError::Failed(reason));
            }
            Err(ReadFailure::Unfetched(reason)) => {
                tracing::warn!(book = %task.book.name_path, %reason, "cannot fetch a book's files");
                unfetched.push(reason);
                report.progress.processed += 1;
                report.tick().await?;
                continue;
            }
        };
        if let Some(limit) = limit {
            let (mut added, mut replaced) = (0u64, 0u64);
            for edition in &read.editions {
                added += edition.files.iter().map(|f| f.meta.size).sum::<u64>();
                let root = task.book.editions[edition.index].root.as_str();
                if let Some(known) = by_root.get(&(task.location_id.as_str(), root)).filter(|k| k.present) {
                    replaced += known_size(known);
                }
            }
            let after = stored.saturating_add(added).saturating_sub(replaced);
            // A book that takes no more than before is stored even on a server that is over.
            if added > replaced && after > limit {
                refused += 1;
                report.progress.processed += 1;
                report.tick().await?;
                continue;
            }
            stored = after;
        }
        report.progress.unreadable_files += read.unreadable_files();
        let outcome = apply::store_book(
            &app.db,
            &request.library_id,
            &task.location_id,
            &task.book,
            read,
            &by_root,
            &known,
            &mut vanished,
        )
        .await?;
        report.progress.added += u64::from(outcome.added);
        report.created(outcome.created);
        report.progress.moved += u64::from(outcome.moved);
        report.progress.updated += u64::from(outcome.updated);
        report.progress.processed += 1;
        report.tick().await?;
    }
    drop(results);

    report.progress.missing = mark_missing(app, &known, &vanished).await?;
    let mut tx = app.db.write.begin().await?;
    write::delete_orphans(&mut tx).await?;
    tx.commit().await?;

    if let Some(reason) = unfetched.first() {
        problems.push(format!(
            "{} book(s) couldn't be fetched and were left as they were: {reason}",
            unfetched.len()
        ));
    }
    if refused > 0 {
        problems.push(format!("{refused} book(s) weren't added: the storage limit is reached."));
    }
    if problems.is_empty() {
        db::query("UPDATE libraries SET last_scan_at = ? WHERE id = ?")
            .bind(now_ms())
            .bind(&request.library_id)
            .execute(&app.db.write)
            .await?;
        Ok(())
    } else {
        Err(ScanError::Failed(problems.join("\n")))
    }
}

fn known_size(known: &Known) -> u64 {
    known.files.values().map(|&(size, _)| u64::try_from(size).unwrap_or(0)).sum()
}

fn same_files(known: &Known, found: &FoundEdition) -> bool {
    known.files.len() == found.files.len()
        && found.files.iter().all(|f| {
            known
                .files
                .get(f.key.as_str())
                .is_some_and(|&(size, modified)| size == f.size as i64 && modified == f.modified_ms)
        })
}

async fn load_known(app: &App, library_id: &str) -> Result<Vec<Known>, sqlx::Error> {
    type Row = (String, String, String, String, String, EditionStatus, bool, Option<String>);
    let rows: Vec<Row> = db::query_as(
        "SELECT e.id, e.work_id, e.location_id, e.root_path, e.fingerprint, e.status, e.work_pinned, e.sidecar
         FROM editions e JOIN storage_locations l ON l.id = e.location_id WHERE l.library_id = ?",
    )
    .bind(library_id)
    .fetch_all(&app.db.read)
    .await?;
    let files: Vec<(String, String, i64, i64)> = db::query_as(
        "SELECT f.edition_id, f.path, f.size, f.modified_ms
         FROM media_files f JOIN storage_locations l ON l.id = f.location_id WHERE l.library_id = ?",
    )
    .bind(library_id)
    .fetch_all(&app.db.read)
    .await?;
    let mut by_edition: HashMap<String, HashMap<String, (i64, i64)>> = HashMap::new();
    for (edition, path, size, modified) in files {
        by_edition.entry(edition).or_default().insert(path, (size, modified));
    }
    Ok(rows
        .into_iter()
        .map(|(id, work_id, location_id, root, fingerprint, status, pinned, sidecar)| Known {
            files: by_edition.remove(&id).unwrap_or_default(),
            present: status == EditionStatus::Present,
            id,
            work_id,
            location_id,
            root,
            fingerprint,
            pinned,
            sidecar,
        })
        .collect())
}

enum ListError {
    Stopped(Stop),
    Offline(String),
}

async fn list(
    app: &App,
    location: &Location,
    expected: usize,
    allow_empty: bool,
    control: &Control,
) -> Result<Listed, ListError> {
    let offline = |e: StorageError| ListError::Offline(e.to_string());
    let storage = app
        .storage
        .open(&app.db.read, &location.id, &location.provider, &location.path)
        .await
        .map_err(offline)?;
    let mut entries = storage.list().await.map_err(offline)?;
    let mut objects: Vec<ObjectMeta> = Vec::new();
    let mut unreadable = Vec::new();
    let mut media = 0usize;
    while let Some(entry) = entries.next().await {
        match entry {
            ListEntry::Object(object) => {
                media += usize::from(group::is_media(&object.key));
                objects.push(object);
            }
            ListEntry::Unreadable { prefix, reason } => {
                tracing::warn!(location = %location.path, folder = prefix, %reason, "cannot read part of a library");
                unreadable.push(prefix);
            }
        }
        // A slow server can spend a long time on few files, so this is asked every time.
        control.check().map_err(ListError::Stopped)?;
    }
    // A listing from elsewhere that broke off may mean that the server has gone meanwhile.
    if location.provider != "local" && unreadable.iter().any(Option::is_none) {
        storage.health().await.map_err(offline)?;
    }
    if media == 0 && expected > 0 && !allow_empty {
        return Err(ListError::Offline(format!(
            "the folder is empty, but {expected} files were here before. If a drive is \
             disconnected, reconnect it. If you removed the files, scan again and confirm"
        )));
    }
    Ok(Listed { location: location.clone(), storage, books: group::group(objects), unreadable })
}

async fn set_location_status(app: &App, id: &str, error: Option<&str>) -> Result<(), sqlx::Error> {
    db::query("UPDATE storage_locations SET status = ?, last_error = ?, checked_at = ? WHERE id = ?")
        .bind(if error.is_some() { "offline" } else { "online" })
        .bind(error)
        .bind(now_ms())
        .bind(id)
        .execute(&app.db.write)
        .await
        .map(drop)
}

async fn mark_missing(app: &App, known: &[Known], vanished: &HashSet<&str>) -> Result<u64, sqlx::Error> {
    let ids: Vec<&str> = known
        .iter()
        .filter(|k| k.present && vanished.contains(k.id.as_str()))
        .map(|k| k.id.as_str())
        .collect();
    if ids.is_empty() {
        return Ok(0);
    }
    let ids = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_owned());
    let done = db::query(
        "UPDATE editions SET status = 'missing', missing_since = ?
         WHERE status = 'present' AND id IN (SELECT value FROM json_each(?))",
    )
    .bind(now_ms())
    .bind(ids)
    .execute(&app.db.write)
    .await?;
    Ok(done.rows_affected())
}
