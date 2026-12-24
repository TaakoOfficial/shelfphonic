//! Scheduled database snapshots. Only published files in the reserved namespace count
//! towards retention. Their timestamps survive a restart or a restore of the live database.

use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::ensure;
use tokio::fs;

use crate::{App, db};

#[derive(Default)]
pub(crate) struct Status {
    pub latest_ms: AtomicI64,
    pub failures: AtomicU64,
}

pub(super) async fn work(app: Weak<App>) {
    loop {
        let delay = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            match run(&app, db::now_ms()).await {
                Ok(delay) => delay,
                Err(error) => {
                    app.backups.failures.fetch_add(1, Ordering::Relaxed);
                    tracing::error!(error = %format_args!("{error:#}"), "scheduled backup failed, retrying in five minutes");
                    Duration::from_secs(300)
                }
            }
        };
        tokio::time::sleep(delay).await;
    }
}

fn timestamp(name: &str) -> Option<i64> {
    let (ms, id) = name.strip_prefix("auto-")?.strip_suffix(".db")?.split_once('-')?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let uuid = uuid::Uuid::parse_str(id).ok()?;
    if uuid.get_version_num() != 7 || uuid.to_string() != id {
        return None;
    }
    ms.parse().ok()
}

async fn snapshots(dir: &Path, now: i64) -> anyhow::Result<Vec<(i64, PathBuf)>> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    builder.mode(0o700);
    match builder.create(dir).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    ensure!(fs::symlink_metadata(dir).await?.is_dir(), "expected a real directory at {}", dir.display());
    let mut files = fs::read_dir(dir).await?;
    let mut saved = Vec::new();
    while let Some(entry) = files.next_entry().await? {
        let Some(at) = entry.file_name().to_str().and_then(timestamp) else { continue };
        // Clock changes must not suppress new backups or prune a future-dated file.
        if at <= now && entry.file_type().await?.is_file() {
            saved.push((at, entry.path()));
        }
    }
    saved.sort_unstable_by_key(|(at, _)| std::cmp::Reverse(*at));
    Ok(saved)
}

/// One worker runs one copy at a time. Return how long to wait before looking again.
async fn run(app: &App, now: i64) -> anyhow::Result<Duration> {
    let configured: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users)").fetch_one(&app.db.read).await?;
    if !configured {
        // Don't displace an existing backup with an empty server awaiting setup.
        return Ok(Duration::from_secs(60));
    }
    let dir = app.config.data_dir.join("backups");
    let interval = Duration::from_secs(u64::from(app.config.backup_interval_hours) * 3600);
    let saved = snapshots(&dir, now).await?;
    if let Some((at, path)) = saved.first() {
        let age = Duration::from_millis((now - at) as u64);
        if age < interval {
            match db::check(path).await {
                Ok(()) => {
                    app.backups.latest_ms.store(*at, Ordering::Relaxed);
                    return Ok(interval - age);
                }
                Err(error) => {
                    tracing::warn!(%error, "latest scheduled backup failed verification, taking a new one");
                }
            }
        }
    }

    let target = dir.join(format!("auto-{now}-{}.db", db::new_id()));
    app.db.backup(&target).await?;
    tracing::info!(file = %target.display(), "scheduled database backup verified");
    // Always keep the new file. Leave the previous set untouched on any copy or check error.
    for (_, old) in saved.into_iter().skip(app.config.backup_keep - 1) {
        if let Err(error) = fs::remove_file(&old).await {
            app.backups.failures.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%error, file = %old.display(), "could not remove old scheduled backup");
        }
    }
    app.backups.latest_ms.store(now, Ordering::Relaxed);
    Ok(interval)
}
