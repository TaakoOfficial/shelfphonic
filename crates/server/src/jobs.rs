//! A durable queue with one worker. Jobs survive restarts because their state is in the
//! database and running one again is safe.

use crate::db;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::{Mutex, Notify};
use utoipa::ToSchema;

use crate::App;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::scanner::{self, ScanError, ScanProgress, ScanRequest};
use crate::webhooks::Event;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

/// Why a running job was asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Stop {
    Cancel = 1,
    Pause = 2,
    Shutdown = 3,
}

/// Lets others ask a running job to stop at its next safe point.
#[derive(Default)]
pub struct Control(AtomicU8);

impl Control {
    pub fn check(&self) -> std::result::Result<(), Stop> {
        match self.0.load(Ordering::Relaxed) {
            1 => Err(Stop::Cancel),
            2 => Err(Stop::Pause),
            3 => Err(Stop::Shutdown),
            _ => Ok(()),
        }
    }

    pub fn request(&self, stop: Stop) {
        self.0.store(stop as u8, Ordering::Relaxed);
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Job {
    pub id: String,
    pub library_id: String,
    pub library_name: String,
    pub state: JobState,
    /// Every file is read again, not only changed ones.
    pub full: bool,
    pub progress: ScanProgress,
    pub error: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(FromRow)]
struct JobRow {
    id: String,
    library_id: String,
    library_name: String,
    state: JobState,
    full: bool,
    progress: String,
    error: Option<String>,
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
}

impl From<JobRow> for Job {
    fn from(row: JobRow) -> Self {
        Self {
            progress: serde_json::from_str(&row.progress).unwrap_or_default(),
            id: row.id,
            library_id: row.library_id,
            library_name: row.library_name,
            state: row.state,
            full: row.full,
            error: row.error,
            created_at: row.created_at,
            started_at: row.started_at,
            finished_at: row.finished_at,
        }
    }
}

macro_rules! select_job {
    ($tail:literal) => {
        concat!(
            "SELECT j.id, j.library_id, l.name AS library_name, j.state, j.\"full\", j.progress, j.error,
                    j.created_at, j.started_at, j.finished_at
             FROM jobs j JOIN libraries l ON l.id = j.library_id ",
            $tail
        )
    };
}

pub struct Jobs {
    db: Db,
    wake: Notify,
    /// The running job. Held while claiming and while changing state, so a request to
    /// stop cannot slip between the two.
    running: Mutex<Option<(String, Arc<Control>)>>,
    stopping: std::sync::atomic::AtomicBool,
    /// The other queue, for work on audiobooks' files. It stops when this one does.
    pub audio: crate::audiobook::jobs::Queue,
}

fn not_found() -> AppError {
    AppError::not_found("job_not_found", "That job does not exist.")
}

impl Jobs {
    pub fn new(db: Db) -> Self {
        let audio = crate::audiobook::jobs::Queue::new(db.clone());
        Self { db, wake: Notify::new(), running: Mutex::new(None), stopping: Default::default(), audio }
    }

    /// Queues a scan, or returns the library's unfinished one.
    pub async fn enqueue_scan(
        &self,
        library_id: &str,
        full: bool,
        allow_empty: bool,
        requested_by: Option<&str>,
    ) -> Result<Job> {
        let id = new_id();
        db::query(
            "INSERT INTO jobs (id, kind, library_id, \"full\", allow_empty, state, requested_by, created_at)
             VALUES (?, 'scan', ?, ?, ?, 'queued', ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(library_id)
        .bind(full)
        .bind(allow_empty)
        .bind(requested_by)
        .bind(now_ms())
        .execute(&self.db.write)
        .await?;
        self.wake.notify_one();
        let row: JobRow = db::query_as(select_job!(
            "WHERE j.library_id = ? AND j.state IN ('queued', 'running', 'paused') OR j.id = ?
             ORDER BY j.created_at DESC LIMIT 1"
        ))
        .bind(library_id)
        .bind(&id)
        .fetch_one(&self.db.write)
        .await?;
        Ok(row.into())
    }

    pub async fn list(&self) -> Result<Vec<Job>> {
        let rows: Vec<JobRow> = db::query_as(select_job!("ORDER BY j.created_at DESC, j.id DESC LIMIT 50"))
            .fetch_all(&self.db.read)
            .await?;
        Ok(rows.into_iter().map(Job::from).collect())
    }

    pub async fn get(&self, id: &str) -> Result<Job> {
        let row: Option<JobRow> =
            db::query_as(select_job!("WHERE j.id = ?")).bind(id).fetch_optional(&self.db.read).await?;
        row.map(Job::from).ok_or_else(not_found)
    }

    pub async fn cancel(&self, id: &str) -> Result<Job> {
        self.stop(id, Stop::Cancel).await
    }

    pub async fn pause(&self, id: &str) -> Result<Job> {
        self.stop(id, Stop::Pause).await
    }

    async fn stop(&self, id: &str, stop: Stop) -> Result<Job> {
        let running = self.running.lock().await;
        match &*running {
            // The worker records the new state when it reaches a safe point.
            Some((current, control)) if current == id => control.request(stop),
            _ => {
                let statement = match stop {
                    Stop::Pause => "UPDATE jobs SET state = 'paused' WHERE id = ? AND state = 'queued'",
                    _ => {
                        "UPDATE jobs SET state = 'cancelled', finished_at = CAST(unixepoch('subsec') * 1000 AS BIGINT)
                         WHERE id = ? AND state IN ('queued', 'paused')"
                    }
                };
                db::query(statement).bind(id).execute(&self.db.write).await?;
            }
        }
        drop(running);
        self.get(id).await
    }

    pub async fn resume(&self, id: &str) -> Result<Job> {
        db::query("UPDATE jobs SET state = 'queued' WHERE id = ? AND state = 'paused'")
            .bind(id)
            .execute(&self.db.write)
            .await?;
        self.wake.notify_one();
        self.get(id).await
    }

    pub async fn is_scanning(&self, library_id: &str) -> Result<bool> {
        Ok(db::query_scalar("SELECT EXISTS (SELECT 1 FROM jobs WHERE library_id = ? AND state = 'running')")
            .bind(library_id)
            .fetch_one(&self.db.write)
            .await?)
    }

    /// Whether a scan has begun and not ended. A queued one has not looked at anything yet.
    pub async fn is_unfinished(&self, library_id: &str) -> Result<bool> {
        Ok(db::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE library_id = ? AND state IN ('running', 'paused'))",
        )
        .bind(library_id)
        .fetch_one(&self.db.write)
        .await?)
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    /// Puts a running scan back in the queue, to be taken up again later.
    pub async fn hold(&self) {
        if let Some((_, control)) = &*self.running.lock().await {
            control.request(Stop::Shutdown);
        }
    }

    /// Looks at the queue again now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Stops the worker. A running job goes back to the queue.
    pub async fn shutdown(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        if let Some((_, control)) = &*self.running.lock().await {
            control.request(Stop::Shutdown);
        }
        self.wake.notify_one();
        self.audio.shutdown().await;
    }

    /// Puts jobs interrupted by a crash back in the queue.
    pub async fn recover(&self) -> sqlx::Result<u64> {
        db::query("UPDATE jobs SET state = 'queued' WHERE state = 'running'")
            .execute(&self.db.write)
            .await
            .map(|done| done.rows_affected())
    }

    async fn claim(&self) -> sqlx::Result<Option<(ScanRequest, Arc<Control>)>> {
        let mut running = self.running.lock().await;
        if self.stopping.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let row: Option<(String, String, bool, bool)> = db::query_as(
            "UPDATE jobs SET state = 'running', started_at = COALESCE(started_at, ?), error = NULL
             WHERE id = (SELECT id FROM jobs WHERE state = 'queued' ORDER BY created_at, id LIMIT 1)
             RETURNING id, library_id, \"full\", allow_empty",
        )
        .bind(now_ms())
        .fetch_optional(&self.db.write)
        .await?;
        Ok(row.map(|(job_id, library_id, full, allow_empty)| {
            let control = Arc::new(Control::default());
            *running = Some((job_id.clone(), control.clone()));
            (ScanRequest { job_id, library_id, full, allow_empty }, control)
        }))
    }

    async fn finish(&self, id: &str, result: std::result::Result<(), ScanError>) -> sqlx::Result<()> {
        let (state, error) = match result {
            Ok(()) => (JobState::Completed, None),
            Err(ScanError::Stopped(Stop::Cancel)) => (JobState::Cancelled, None),
            Err(ScanError::Stopped(Stop::Pause)) => (JobState::Paused, None),
            Err(ScanError::Stopped(Stop::Shutdown)) => (JobState::Queued, None),
            Err(ScanError::Failed(reason)) => (JobState::Failed, Some(reason)),
            Err(ScanError::Database(error)) => {
                tracing::error!(job = id, %error, "scan failed");
                (JobState::Failed, Some("The database reported an error. See the server log.".into()))
            }
        };
        tracing::info!(job = id, ?state, error, "scan finished");
        let ended = !matches!(state, JobState::Paused | JobState::Queued);
        let mut running = self.running.lock().await;
        db::query("UPDATE jobs SET state = ?, error = ?, finished_at = ? WHERE id = ?")
            .bind(state)
            .bind(error)
            .bind(ended.then(now_ms))
            .bind(id)
            .execute(&self.db.write)
            .await?;
        *running = None;
        Ok(())
    }

    async fn enqueue_due_scans(&self) -> Result<()> {
        let due: Vec<String> = db::query_scalar(
            "SELECT id FROM libraries l WHERE scan_interval_minutes IS NOT NULL
               AND ?1 - MAX(COALESCE(last_scan_at, created_at),
                     COALESCE((SELECT MAX(created_at) FROM jobs WHERE library_id = l.id), 0))
                   >= scan_interval_minutes * 60000",
        )
        .bind(now_ms())
        .fetch_all(&self.db.read)
        .await?;
        for library in due {
            self.enqueue_scan(&library, false, false, None).await?;
        }
        Ok(())
    }
}

/// Tells webhooks that a scan ended. A paused one, or one put back in the queue, has not.
/// What went wrong is left out: it names folders on the server.
async fn announce(app: &App, id: &str) {
    let Ok(job) = app.jobs.get(id).await else { return };
    if !matches!(job.state, JobState::Completed | JobState::Failed | JobState::Cancelled) {
        return;
    }
    app.webhooks
        .emit(
            Event::ScanFinished,
            serde_json::json!({
                "library": { "id": job.library_id, "name": job.library_name },
                "state": job.state,
                "progress": job.progress,
            }),
        )
        .await;
}

/// Runs queued jobs until shutdown, and queues scheduled scans.
pub async fn work(app: Weak<App>) {
    loop {
        let Some(app) = app.upgrade() else { return };
        if app.jobs.stopping.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = app.jobs.enqueue_due_scans().await {
            tracing::error!(%error, "cannot queue scheduled scans");
        }
        let next = if app.instance.suspended() { Ok(None) } else { app.jobs.claim().await };
        match next {
            Ok(Some((request, control))) => {
                tracing::info!(job = %request.job_id, library = %request.library_id, "scan started");
                let result = scanner::run(&app, &request, &control).await;
                match app.jobs.finish(&request.job_id, result).await {
                    Ok(()) => announce(&app, &request.job_id).await,
                    Err(error) => tracing::error!(%error, "cannot record that a job finished"),
                }
                continue;
            }
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "cannot read the job queue"),
        }
        tokio::select! {
            () = app.jobs.wake.notified() => {}
            () = tokio::time::sleep(Duration::from_secs(30)) => {}
        }
    }
}
