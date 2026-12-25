//! A durable queue with one worker for work on audiobooks' files. A job that was running
//! when the server stopped starts again from nothing.

use crate::db;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::{Mutex, Notify};
use utoipa::ToSchema;

use super::{Loaded, load, made, produce, require_editor};
use crate::App;
use crate::auth::Viewer;
use crate::catalog::EditionStatus;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::jobs::{Control, JobState, Stop};

pub(super) const OUTPUT_FULL: &str =
    "The files made so far leave no room for this. An administrator can delete some of them.";

/// Jobs that may wait at once, over all books.
const MAX_WAITING: i64 = 20;
/// Jobs listed for one edition.
const LISTED: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum AudioJobKind {
    /// One M4B with chapters, details and the cover.
    Combine,
    /// A copy of each file with details, chapters and the cover written into it.
    Embed,
    /// Reads every file from start to end, looking for damage and doubles.
    Check,
    /// Takes the chapters from the files again, undoing hand edits.
    RestoreChapters,
    /// Puts the tracks back in the order their numbers or names give.
    RestoreTracks,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioJobRequest {
    pub kind: AudioJobKind,
    /// Even out loudness. Only when combining, which encodes the audio again.
    #[serde(default)]
    pub normalise: bool,
    /// 32 to 192 when combining. Left out, 64 for each channel.
    pub bitrate_kbps: Option<u32>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Options {
    pub normalise: bool,
    pub bitrate_kbps: Option<u32>,
}

/// A file a job made. Where it is stays on the server.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct OutputFile {
    pub name: String,
    pub size: u64,
    /// Below the output folder.
    #[serde(default, skip_serializing)]
    pub path: String,
}

/// As stored, which keeps the path that answers to clients leave out.
#[derive(Serialize)]
struct Stored<'a> {
    name: &'a str,
    size: u64,
    path: &'a str,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AudioJob {
    pub id: String,
    pub edition_id: String,
    pub kind: AudioJobKind,
    /// Never `paused`.
    pub state: JobState,
    /// From 0 to 1000.
    pub progress: i64,
    pub error: Option<String>,
    pub files: Vec<OutputFile>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    edition_id: String,
    kind: AudioJobKind,
    state: JobState,
    progress: i64,
    error: Option<String>,
    outputs: String,
    created_at: i64,
    finished_at: Option<i64>,
}

impl From<Row> for AudioJob {
    fn from(row: Row) -> Self {
        Self {
            files: serde_json::from_str(&row.outputs).unwrap_or_default(),
            id: row.id,
            edition_id: row.edition_id,
            kind: row.kind,
            state: row.state,
            progress: row.progress,
            error: row.error,
            created_at: row.created_at,
            finished_at: row.finished_at,
        }
    }
}

macro_rules! select_job {
    ($tail:literal) => {
        concat!(
            "SELECT id, edition_id, kind, state, progress, error, outputs, created_at, finished_at
             FROM audio_jobs ",
            $tail
        )
    };
}

/// What the worker picked up.
pub(super) struct Claimed {
    pub id: String,
    pub edition_id: String,
    pub kind: AudioJobKind,
    pub options: Options,
}

/// How far a job is, noted as it goes.
#[derive(Default)]
pub(super) struct Progress(AtomicI64);

impl Progress {
    /// `done` of `total`, shown as the stretch from `from` to `to` thousandths.
    pub fn set(&self, done: i64, total: i64, from: i64, to: i64) {
        let share = if total > 0 { done.clamp(0, total) as f64 / total as f64 } else { 0.0 };
        self.0.store(from + ((to - from) as f64 * share) as i64, Ordering::Relaxed);
    }
}

pub struct Queue {
    db: Db,
    wake: Notify,
    /// The running job. Held while claiming and while changing state, so a request to
    /// stop cannot slip between the two.
    running: Mutex<Option<(String, Arc<Control>)>>,
    stopping: AtomicBool,
}

fn not_found() -> AppError {
    AppError::not_found("job_not_found", "That job does not exist.")
}

/// Where a job puts things together, inside the output folder. Scans skip hidden folders.
pub(super) fn staging(output: &Path, id: &str) -> PathBuf {
    output.join(".shelfphonic-staging").join(id)
}

/// Removes what a job left unfinished. Only ever a folder named for one of our jobs.
async fn clear(output: &Path, id: &str) {
    let folder = staging(output, id);
    for attempt in 1..=20 {
        match tokio::fs::remove_dir_all(&folder).await {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            // Windows lets go of a stopped tool's files a moment after it ends.
            Err(_) if attempt < 20 => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(error) => tracing::warn!(%error, "cannot remove a job's unfinished files"),
        }
    }
}

/// Left in every folder a job publishes, holding the job's id. Hidden, so scans skip it.
pub(super) const MARKER: &str = ".shelfphonic-job";

/// Removes what a job that didn't finish had made: its staging folder, and a folder it had
/// already published, known by the marker inside.
async fn discard(output: &Path, id: &str) {
    clear(output, id).await;
    for author in folders(output).await {
        for folder in folders(&author).await {
            let marked = tokio::fs::read_to_string(folder.join(MARKER)).await;
            if marked.is_ok_and(|held| held == id)
                && let Err(error) = tokio::fs::remove_dir_all(&folder).await
            {
                tracing::warn!(%error, "cannot remove an unfinished job's files");
            }
        }
    }
}

/// The folders directly in one, not following links.
async fn folders(of: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(of).await else { return found };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_type().await.is_ok_and(|kind| kind.is_dir()) {
            found.push(entry.path());
        }
    }
    found
}

/// Roughly what a job that makes files will write: a copy of the book, or what its length
/// comes to at the bitrate asked for, whichever is more.
pub(super) fn made_size(book: &Loaded, kind: AudioJobKind, bitrate_kbps: Option<u32>) -> u64 {
    let copied: u64 = book.files.iter().map(|f| u64::try_from(f.size).unwrap_or(0)).sum();
    if kind != AudioJobKind::Combine {
        return copied;
    }
    let seconds = u64::try_from(book.duration_ms() / 1000).unwrap_or(0);
    let bitrate = u64::from(bitrate_kbps.unwrap_or(128));
    copied.max(seconds.saturating_mul(bitrate).saturating_mul(125))
}

impl Queue {
    pub fn new(db: Db) -> Self {
        Self { db, wake: Notify::new(), running: Mutex::new(None), stopping: AtomicBool::default() }
    }

    pub async fn enqueue(
        &self,
        app: &App,
        viewer: &Viewer,
        edition_id: &str,
        request: AudioJobRequest,
    ) -> Result<AudioJob> {
        require_editor(viewer)?;
        let mut conn = app.db.read.acquire().await?;
        let book = load(&mut conn, Some(viewer), edition_id).await?;
        drop(conn);
        if request.kind != AudioJobKind::Combine && (request.normalise || request.bitrate_kbps.is_some()) {
            return Err(AppError::invalid(
                "invalid_options",
                "Loudness and bitrate are choices for combining only.",
            ));
        }
        if request.bitrate_kbps.is_some_and(|rate| !(32..=192).contains(&rate)) {
            return Err(AppError::invalid("invalid_options", "Choose a bitrate from 32 to 192."));
        }
        if book.status != EditionStatus::Present {
            return Err(AppError::conflict("files_missing", "This book's files can't be found."));
        }
        if book.files.is_empty() {
            return Err(AppError::conflict("files_missing", "This book has no files."));
        }
        let makes = matches!(request.kind, AudioJobKind::Combine | AudioJobKind::Embed);
        if makes && book.files.iter().any(|f| f.error.is_some() || f.duration_ms.unwrap_or(0) <= 0) {
            return Err(AppError::conflict(
                "unreadable_files",
                "Some files of this book can't be read. See the report, replace them and scan again.",
            ));
        }
        if makes {
            let size = made_size(&book, request.kind, request.bitrate_kbps);
            crate::instance::usage::check_room(app, size).await?;
            if !made::fits(app, size).await? {
                return Err(AppError::conflict("output_full", OUTPUT_FULL));
            }
        }
        let waiting: i64 =
            db::query_scalar("SELECT COUNT(*) FROM audio_jobs WHERE state IN ('queued', 'running')")
                .fetch_one(&self.db.write)
                .await?;
        if waiting >= MAX_WAITING {
            return Err(AppError::conflict("queue_full", "Too many jobs are waiting. Try again later."));
        }
        let id = new_id();
        let options = Options { normalise: request.normalise, bitrate_kbps: request.bitrate_kbps };
        let added = db::query(
            "INSERT INTO audio_jobs (id, edition_id, kind, options, state, requested_by, created_at)
             VALUES (?, ?, ?, ?, 'queued', ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(edition_id)
        .bind(request.kind)
        .bind(serde_json::to_string(&options).unwrap_or_else(|_| "{}".to_owned()))
        .bind(&viewer.user_id)
        .bind(now_ms())
        .execute(&self.db.write)
        .await?;
        if added.rows_affected() == 0 {
            return Err(AppError::conflict("job_unfinished", "This book already has a job under way."));
        }
        self.wake.notify_one();
        self.row(&id).await.map(AudioJob::from)
    }

    async fn row(&self, id: &str) -> Result<Row> {
        db::query_as(select_job!("WHERE id = ?"))
            .bind(id)
            .fetch_optional(&self.db.write)
            .await?
            .ok_or_else(not_found)
    }

    pub async fn of_edition(&self, edition_id: &str) -> Result<Vec<AudioJob>> {
        let rows: Vec<Row> =
            db::query_as(select_job!("WHERE edition_id = ? ORDER BY created_at DESC, id DESC LIMIT ?"))
                .bind(edition_id)
                .bind(LISTED)
                .fetch_all(&self.db.read)
                .await?;
        Ok(rows.into_iter().map(AudioJob::from).collect())
    }

    /// A job of a book the viewer may edit. Others are reported as absent.
    pub async fn get(&self, viewer: &Viewer, id: &str) -> Result<AudioJob> {
        require_editor(viewer)?;
        let row = self.row(id).await.map_err(|_| not_found())?;
        let mut conn = self.db.read.acquire().await?;
        load(&mut conn, Some(viewer), &row.edition_id).await.map_err(|_| not_found())?;
        Ok(row.into())
    }

    pub async fn cancel(&self, viewer: &Viewer, id: &str) -> Result<AudioJob> {
        self.get(viewer, id).await?;
        let running = self.running.lock().await;
        match &*running {
            // The worker records the new state once the tool has been stopped.
            Some((current, control)) if current == id => control.request(Stop::Cancel),
            _ => {
                db::query(
                    "UPDATE audio_jobs SET state = 'cancelled', finished_at = ?
                     WHERE id = ? AND state = 'queued'",
                )
                .bind(now_ms())
                .bind(id)
                .execute(&self.db.write)
                .await?;
            }
        }
        drop(running);
        self.row(id).await.map(AudioJob::from)
    }

    /// Removes the files a finished job made. The job stays in the list.
    pub async fn delete_files(&self, app: &App, viewer: &Viewer, id: &str) -> Result<AudioJob> {
        let job = self.get(viewer, id).await?;
        if job.state != JobState::Completed {
            return Err(AppError::conflict("job_unfinished", "This job has not finished."));
        }
        let names = job.files.into_iter().map(|f| f.name).collect();
        made::delete_of_job(app, id, names).await?;
        self.row(id).await.map(AudioJob::from)
    }

    pub(crate) async fn shutdown(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        if let Some((_, control)) = &*self.running.lock().await {
            control.request(Stop::Shutdown);
        }
        self.wake.notify_one();
        // Waited for, so that what it had made is gone and its place in the queue is noted
        // before the database closes.
        for _ in 0..200 {
            if self.running.lock().await.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Puts jobs interrupted by a crash back in the queue, without what they had made.
    pub(crate) async fn recover(&self, app: &App) -> sqlx::Result<()> {
        let interrupted: Vec<String> = db::query_scalar(
            "UPDATE audio_jobs SET state = 'queued', progress = 0 WHERE state = 'running' RETURNING id",
        )
        .fetch_all(&self.db.write)
        .await?;
        for id in interrupted {
            discard(&app.config.output_root(), &id).await;
        }
        Ok(())
    }

    /// Ends a job whose result could not be recorded, so that it doesn't stay "running".
    async fn abandon(&self, app: &App, id: &str) {
        discard(&app.config.output_root(), id).await;
        let failed = db::query(
            "UPDATE audio_jobs SET state = 'failed', progress = 0, finished_at = ?,
                    error = 'The result could not be saved. Try again.'
             WHERE id = ? AND state = 'running'",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&self.db.write)
        .await;
        if let Err(error) = failed {
            tracing::error!(%error, "cannot end an audio job");
        }
        self.running.lock().await.take();
    }

    async fn claim(&self) -> sqlx::Result<Option<(Claimed, Arc<Control>)>> {
        let mut running = self.running.lock().await;
        if self.stopping.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let row: Option<(String, String, AudioJobKind, String)> = db::query_as(
            "UPDATE audio_jobs SET state = 'running', progress = 0, error = NULL, started_at = ?
             WHERE id = (SELECT id FROM audio_jobs WHERE state = 'queued' ORDER BY created_at, id LIMIT 1)
             RETURNING id, edition_id, kind, options",
        )
        .bind(now_ms())
        .fetch_optional(&self.db.write)
        .await?;
        Ok(row.map(|(id, edition_id, kind, options)| {
            let control = Arc::new(Control::default());
            *running = Some((id.clone(), control.clone()));
            let options = serde_json::from_str(&options).unwrap_or_default();
            (Claimed { id, edition_id, kind, options }, control)
        }))
    }

    async fn run_one(&self, app: &App, job: Claimed, control: &Control) -> sqlx::Result<()> {
        let output = app.config.output_root();
        clear(&output, &job.id).await;
        let result = self.supervise(app, &job, control).await;
        clear(&output, &job.id).await;
        self.record(&job.id, result).await
    }

    /// Runs a job, noting how far it is, until it ends or is asked to stop.
    async fn supervise(
        &self,
        app: &App,
        job: &Claimed,
        control: &Control,
    ) -> std::result::Result<std::result::Result<Vec<OutputFile>, produce::Failure>, Stop> {
        let progress = Progress::default();
        let work = produce::run(app, job, &progress);
        tokio::pin!(work);
        let mut noted = 0;
        // The database has one connection for writing, and the work may be the one holding it.
        // So a note of progress is written beside the work, never by pausing it.
        let mut noting = None;
        let mut ticks = tokio::time::interval(Duration::from_millis(200));
        // Dropping the work stops its tools and rolls back what it had not committed.
        loop {
            tokio::select! {
                result = &mut work => return Ok(result),
                // Only for showing how far it is, so a failure changes nothing.
                _ = async { noting.as_mut().expect("guarded").await }, if noting.is_some() => noting = None,
                _ = ticks.tick() => {
                    control.check()?;
                    let now = progress.0.load(Ordering::Relaxed);
                    if now != noted && noting.is_none() {
                        noted = now;
                        noting = Some(Box::pin(
                            db::query("UPDATE audio_jobs SET progress = ? WHERE id = ?")
                                .bind(now)
                                .bind(&job.id)
                                .execute(&self.db.write),
                        ));
                    }
                }
            }
        }
    }

    async fn record(
        &self,
        id: &str,
        result: std::result::Result<std::result::Result<Vec<OutputFile>, produce::Failure>, Stop>,
    ) -> sqlx::Result<()> {
        let (state, error, outputs) = match result {
            Ok(Ok(outputs)) => (JobState::Completed, None, outputs),
            Ok(Err(failure)) => (JobState::Failed, Some(failure.0), Vec::new()),
            Err(Stop::Shutdown) => (JobState::Queued, None, Vec::new()),
            Err(_) => (JobState::Cancelled, None, Vec::new()),
        };
        tracing::info!(job = id, ?state, error, "audio job finished");
        let stored: Vec<Stored> =
            outputs.iter().map(|f| Stored { name: &f.name, size: f.size, path: &f.path }).collect();
        let mut running = self.running.lock().await;
        db::query(
            "UPDATE audio_jobs SET state = ?, error = ?, outputs = ?, finished_at = ?,
               progress = ?
             WHERE id = ?",
        )
        .bind(state)
        .bind(error)
        .bind(serde_json::to_string(&stored).unwrap_or_else(|_| "[]".to_owned()))
        .bind((state != JobState::Queued).then(now_ms))
        .bind(if state == JobState::Completed { 1000 } else { 0 })
        .bind(id)
        .execute(&self.db.write)
        .await?;
        *running = None;
        Ok(())
    }
}

/// Runs queued jobs until shutdown.
pub(crate) async fn work(app: Weak<App>) {
    loop {
        let Some(app) = app.upgrade() else { return };
        let queue = &app.jobs.audio;
        if queue.stopping.load(Ordering::Relaxed) {
            return;
        }
        let next = if app.instance.suspended() { Ok(None) } else { queue.claim().await };
        match next {
            Ok(Some((job, control))) => {
                tracing::info!(job = %job.id, kind = ?job.kind, "audio job started");
                let id = job.id.clone();
                if let Err(error) = queue.run_one(&app, job, &control).await {
                    tracing::error!(%error, "cannot record an audio job");
                    queue.abandon(&app, &id).await;
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "cannot read the audio job queue"),
        }
        tokio::select! {
            () = queue.wake.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(30)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_interrupted_job_loses_only_what_it_published() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, id) in [("Ann/Mine", Some("job-1")), ("Ann/Other", Some("job-2")), ("Ann/Plain", None)] {
            let folder = dir.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            if let Some(id) = id {
                std::fs::write(folder.join(MARKER), id).unwrap();
            }
        }
        discard(dir.path(), "job-1").await;
        assert!(!dir.path().join("Ann/Mine").exists());
        assert!(dir.path().join("Ann/Other").exists() && dir.path().join("Ann/Plain").exists());
    }
}
