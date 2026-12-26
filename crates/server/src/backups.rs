//! Scheduled database snapshots. Only published files in the reserved namespace count
//! towards retention. Their timestamps survive a restart or a restore of the live database.

pub(crate) mod destination;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use anyhow::{Context, ensure};
use shelfphonic_storage::{S3Storage, StorageError, WebDavStorage};
use tokio::fs;

use crate::webhooks::Event;
use crate::{App, db};

#[derive(Default)]
pub(crate) struct Status {
    pub latest_ms: AtomicI64,
    /// When the snapshot that the newest encrypted copy holds was taken.
    pub copied_ms: AtomicI64,
    /// The same for the newest copy in the bucket.
    pub uploaded_ms: AtomicI64,
    /// The same for the newest copy in the WebDAV folder.
    pub webdav_ms: AtomicI64,
    /// Why the last copy to that folder failed, for an administrator.
    pub webdav_error: Mutex<Option<String>>,
    /// Says that there is somewhere new to send to.
    pub changed: Arc<tokio::sync::Notify>,
    pub failures: AtomicU64,
}

pub(super) async fn work(app: Weak<App>) {
    // Webhooks hear about the first failure, not each retry of it.
    let mut failing = false;
    loop {
        let (delay, changed) = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            let delay = match run(&app, db::now_ms()).await {
                Ok(delay) => {
                    failing = false;
                    delay
                }
                Err(error) => {
                    if !std::mem::replace(&mut failing, true) {
                        app.webhooks.emit(Event::BackupFailed, serde_json::json!({})).await;
                    }
                    app.backups.failures.fetch_add(1, Ordering::Relaxed);
                    tracing::error!(error = %format_args!("{error:#}"), "scheduled backup failed, retrying in five minutes");
                    Duration::from_secs(300)
                }
            };
            (delay, app.backups.changed.clone())
        };
        // Woken early when there is somewhere new to send to.
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = changed.notified() => {}
        }
    }
}

fn timestamp(name: &str) -> Option<i64> {
    taken(name, "auto-")
}

/// When a snapshot with a name of ours, beginning so, was taken.
fn taken(name: &str, prefix: &str) -> Option<i64> {
    let (ms, id) = name.strip_prefix(prefix)?.strip_suffix(".db")?.split_once('-')?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let uuid = uuid::Uuid::parse_str(id).ok()?;
    if uuid.get_version_num() != 7 || uuid.to_string() != id {
        return None;
    }
    ms.parse().ok()
}

/// Snapshots asked for through the management API, which are kept apart from scheduled ones.
const ASKED: &str = "manual-";
/// Snapshots a plugin asked for, counted apart again so that they never push out the others.
const BY_PLUGIN: &str = "plugin-";

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct Snapshot {
    pub name: String,
    pub created_at: i64,
    pub size: u64,
}

/// Every verified snapshot in the data folder, newest first.
pub(crate) async fn list(app: &App) -> anyhow::Result<Vec<Snapshot>> {
    let dir = app.config.data_dir.join("backups");
    let mut files = match fs::read_dir(&dir).await {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut found = Vec::new();
    while let Some(entry) = files.next_entry().await? {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let Some(created_at) =
            timestamp(&name).or_else(|| taken(&name, ASKED)).or_else(|| taken(&name, BY_PLUGIN))
        else {
            continue;
        };
        let meta = entry.metadata().await?;
        if meta.is_file() {
            found.push(Snapshot { name, created_at, size: meta.len() });
        }
    }
    found.sort_unstable_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.name.cmp(&a.name)));
    Ok(found)
}

/// Where the snapshot of that name is. Only names this server makes are looked for, so a
/// name can't lead anywhere else.
pub(crate) async fn path_of(app: &App, name: &str) -> anyhow::Result<Option<PathBuf>> {
    Ok(list(app)
        .await?
        .iter()
        .any(|snapshot| snapshot.name == name)
        .then(|| app.config.data_dir.join("backups").join(name)))
}

/// Takes a snapshot now. As many of these are kept as of the scheduled ones.
pub(crate) async fn take(app: &App) -> anyhow::Result<Snapshot> {
    take_as(app, ASKED).await
}

/// Takes a snapshot because a plugin asked for one.
pub(crate) async fn take_for_plugin(app: &App) -> anyhow::Result<Snapshot> {
    take_as(app, BY_PLUGIN).await
}

async fn take_as(app: &App, prefix: &str) -> anyhow::Result<Snapshot> {
    let dir = app.config.data_dir.join("backups");
    let now = db::now_ms();
    // Makes the folder, if this is the first.
    snapshots(&dir, now).await?;
    let name = format!("{prefix}{now}-{}.db", db::new_id());
    let target = dir.join(&name);
    app.db.backup(&target).await?;
    let older: Vec<Snapshot> =
        list(app).await?.into_iter().filter(|s| taken(&s.name, prefix).is_some()).collect();
    for old in older.into_iter().skip(app.config.backup_keep) {
        if old.name != name
            && let Err(error) = fs::remove_file(dir.join(&old.name)).await
        {
            tracing::warn!(%error, file = %old.name, "could not remove an old backup");
        }
    }
    Ok(Snapshot { size: fs::metadata(&target).await?.len(), name, created_at: now })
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
        db::query_scalar("SELECT EXISTS(SELECT 1 FROM users)").fetch_one(&app.db.read).await?;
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
                    send(app, path, *at, now).await?;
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
    send(app, &target, now, now).await?;
    Ok(interval)
}

/// Puts an encrypted copy of a verified snapshot everywhere one is wanted. A place that can't
/// be reached does not keep the copy from the others.
async fn send(app: &App, snapshot: &Path, at: i64, now: i64) -> anyhow::Result<()> {
    let results = [
        copy(app, snapshot, at, now).await,
        to_bucket(app, snapshot, at, now).await,
        to_webdav(app, snapshot, at, now).await,
    ];
    let failed: Vec<String> =
        results.into_iter().filter_map(|r| r.err().map(|error| format!("{error:#}"))).collect();
    ensure!(failed.is_empty(), "{}", failed.join("; "));
    Ok(())
}

/// A place reached over the network.
enum Remote {
    Bucket(S3Storage),
    WebDav(WebDavStorage),
}

impl Remote {
    async fn names(&self) -> Result<Vec<String>, StorageError> {
        match self {
            Self::Bucket(to) => to.names().await,
            Self::WebDav(to) => to.names().await,
        }
    }

    async fn upload(&self, name: &str, file: &Path) -> Result<(), StorageError> {
        match self {
            Self::Bucket(to) => to.upload(name, file).await,
            Self::WebDav(to) => to.upload(name, file).await,
        }
    }

    async fn remove(&self, name: &str) -> Result<(), StorageError> {
        match self {
            Self::Bucket(to) => to.remove(name).await,
            Self::WebDav(to) => to.remove(name).await,
        }
    }
}

async fn to_bucket(app: &App, snapshot: &Path, at: i64, now: i64) -> anyhow::Result<()> {
    let Some(bucket) = app.config.backup_bucket()? else { return Ok(()) };
    let prune = app.config.backup_s3_prune;
    upload(app, &Remote::Bucket(bucket), "backup bucket", prune, snapshot, at, now).await?;
    app.backups.uploaded_ms.store(at, Ordering::Relaxed);
    Ok(())
}

async fn to_webdav(app: &App, snapshot: &Path, at: i64, now: i64) -> anyhow::Result<()> {
    let sent = async {
        let Some((folder, prune)) = destination::open(app).await? else { return anyhow::Ok(false) };
        upload(app, &Remote::WebDav(folder), "WebDAV folder", prune, snapshot, at, now).await?;
        Ok(true)
    }
    .await;
    let mut error = app.backups.webdav_error.lock().unwrap_or_else(PoisonError::into_inner);
    *error = sent.as_ref().err().map(|error| format!("{error:#}"));
    if sent? {
        app.backups.webdav_ms.store(at, Ordering::Relaxed);
    }
    Ok(())
}

/// Sends the snapshot, encrypted beside it first and removed after, unless it is there
/// already, then applies the folder's retention.
async fn upload(
    app: &App,
    to: &Remote,
    place: &str,
    prune: bool,
    snapshot: &Path,
    at: i64,
    now: i64,
) -> anyhow::Result<()> {
    let name = snapshot.file_name().and_then(|n| n.to_str()).context("a snapshot has no name")?;
    let target = format!("{name}.age");
    let mut names = to.names().await.with_context(|| format!("cannot list the {place}"))?;
    if !names.contains(&target) {
        let recipient = app.config.backup_recipient()?;
        let dir = app.config.data_dir.join("backups");
        let from = snapshot.to_owned();
        let sealed = tokio::task::spawn_blocking(move || encrypt(&from, &dir, recipient.as_ref())).await??;
        to.upload(&target, sealed.path())
            .await
            .with_context(|| format!("cannot upload the backup copy to the {place}"))?;
        tracing::info!(object = %target, taken = at, place, "encrypted backup copy uploaded");
        names.push(target.clone());
    }

    if !prune {
        return Ok(());
    }
    let mut copies: Vec<_> = names
        .into_iter()
        .filter_map(|n| Some((n.strip_suffix(".age").and_then(timestamp)?, n)))
        .filter(|(taken, _)| *taken <= now)
        .collect();
    copies.sort_unstable_by_key(|(taken, _)| std::cmp::Reverse(*taken));
    for (_, old) in copies.into_iter().skip(app.config.backup_keep) {
        if old != target
            && let Err(error) = to.remove(&old).await
        {
            app.backups.failures.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%error, object = %old, place, "could not remove old backup copy");
        }
    }
    Ok(())
}

/// Puts an encrypted copy of a verified snapshot in the other folder, unless it is there
/// already, then applies the same retention to the copies. A failure here is retried soon and
/// never touches the snapshots in the data folder.
async fn copy(app: &App, snapshot: &Path, at: i64, now: i64) -> anyhow::Result<()> {
    let Some(dir) = app.config.backup_copy_dir.as_deref().map(Path::new) else { return Ok(()) };
    // It is never created: a drive that isn't mounted must not be filled in for.
    ensure!(
        fs::metadata(dir).await.is_ok_and(|m| m.is_dir()),
        "the backup copy folder {} is not there",
        dir.display()
    );
    let name = snapshot.file_name().and_then(|n| n.to_str()).context("a snapshot has no name")?;
    let target = dir.join(format!("{name}.age"));
    if !fs::try_exists(&target).await? {
        let recipient = app.config.backup_recipient()?;
        let (from, dir) = (snapshot.to_owned(), dir.to_owned());
        let to = target.clone();
        // Renamed when complete, so a file with the final name is always a whole copy.
        tokio::task::spawn_blocking(move || {
            encrypt(&from, &dir, recipient.as_ref())?.persist(to)?;
            anyhow::Ok(())
        })
        .await?
        .with_context(|| format!("cannot write {}", target.display()))?;
        tracing::info!(file = %target.display(), "encrypted backup copy written");
    }
    app.backups.copied_ms.store(at, Ordering::Relaxed);

    let mut files = fs::read_dir(dir).await?;
    let mut copies = Vec::new();
    while let Some(entry) = files.next_entry().await? {
        let taken = entry.file_name().to_str().and_then(|n| n.strip_suffix(".age")).and_then(timestamp);
        if let Some(taken) = taken
            && taken <= now
            && entry.file_type().await?.is_file()
        {
            copies.push((taken, entry.path()));
        }
    }
    copies.sort_unstable_by_key(|(taken, _)| std::cmp::Reverse(*taken));
    for (_, old) in copies.into_iter().skip(app.config.backup_keep) {
        if old != target
            && let Err(error) = fs::remove_file(&old).await
        {
            app.backups.failures.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(%error, file = %old.display(), "could not remove old backup copy");
        }
    }
    Ok(())
}

/// An encrypted copy under a temporary name in `dir`, removed again unless it is kept.
fn encrypt(
    from: &Path,
    dir: &Path,
    recipient: &dyn age::Recipient,
) -> anyhow::Result<tempfile::NamedTempFile> {
    let mut incoming = tempfile::Builder::new().prefix(".incoming-").tempfile_in(dir)?;
    let encryptor = age::Encryptor::with_recipients(std::iter::once(recipient))?;
    let mut out = encryptor.wrap_output(incoming.as_file_mut())?;
    std::io::copy(&mut std::fs::File::open(from)?, &mut out)?;
    out.finish()?;
    incoming.as_file().sync_all()?;
    Ok(incoming)
}
