//! Notices changes in library folders and queues the ordinary scan for them.
//!
//! An event only says that something happened. The scanner decides what, so a watcher that
//! misses or invents changes can do no harm beyond a scan too few or too many.

use crate::db;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use notify::event::ModifyKind;
use notify::{Config, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::App;

/// How often the list of folders is compared with what is being watched.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How long to wait before trying again to watch a folder that is there but refused.
const RETRY_AFTER: Duration = Duration::from_secs(300);
/// A folder that never goes quiet is scanned after this many delays anyway.
const AT_MOST: u32 = 10;

/// A library and one of its folders.
type Folder = (String, String);

/// Which directory a path leads to. A watch stays with the directory it began on, even when
/// another is swapped in or a drive is mounted over it.
#[cfg(unix)]
type Identity = (u64, u64);

#[cfg(unix)]
fn identity(path: &Path) -> Option<Identity> {
    use std::os::unix::fs::MetadataExt;
    let found = std::fs::metadata(path).ok()?;
    found.is_dir().then(|| (found.dev(), found.ino()))
}

// Windows gives a new directory the creation time of one just renamed away, so only an open
// handle tells them apart.
#[cfg(windows)]
type Identity = same_file::Handle;

#[cfg(windows)]
fn identity(path: &Path) -> Option<Identity> {
    path.is_dir().then(|| same_file::Handle::from_path(path).ok()).flatten()
}

/// When each library with unscanned changes first and last changed.
#[derive(Clone, Default)]
struct Changes(Arc<Mutex<HashMap<String, (Instant, Instant)>>>);

impl Changes {
    fn note(&self, library: &str) {
        let now = Instant::now();
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.entry(library.to_owned()).and_modify(|(_, last)| *last = now).or_insert((now, now));
    }

    /// The libraries whose folders have settled.
    fn due(&self, delay: Duration) -> Vec<String> {
        let now = Instant::now();
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter()
            .filter(|(_, (first, last))| now - *last >= delay || now - *first >= delay * AT_MOST)
            .map(|(library, _)| library.clone())
            .collect()
    }

    fn take(&self, library: &str) -> Option<(Instant, Instant)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(library)
    }

    /// Returns what was taken and could not be scanned yet.
    fn put_back(&self, library: &str, (first, last): (Instant, Instant)) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let span = all.entry(library.to_owned()).or_insert((first, last));
        *span = (span.0.min(first), span.1.max(last));
    }
}

struct Watched {
    /// Stops watching when dropped.
    _watcher: RecommendedWatcher,
    identity: Identity,
    /// Set when the directory itself is removed or renamed.
    gone: Arc<AtomicBool>,
}

struct Lost {
    retry: Instant,
    warned: bool,
}

#[derive(Default)]
struct Watching {
    folders: HashMap<Folder, Watched>,
    /// Folders that can't be watched now.
    lost: HashMap<Folder, Lost>,
    started: bool,
}

impl Watching {
    /// Watches exactly the wanted folders. Reads the file system, so it may block.
    fn follow(&mut self, wanted: Vec<Folder>, changes: &Changes, ignored: &Path) {
        self.folders.retain(|folder, _| wanted.contains(folder));
        self.lost.retain(|folder, _| wanted.contains(folder));
        for folder in wanted {
            let (library, path) = &folder;
            let now = Instant::now();
            let found = identity(Path::new(path));
            if let Some(watched) = self.folders.get(&folder) {
                if !watched.gone.load(Ordering::Relaxed) && found.as_ref() == Some(&watched.identity) {
                    continue;
                }
                self.folders.remove(&folder);
                self.lost.insert(folder.clone(), Lost { retry: now, warned: false });
            }
            let Some(identity) = found else {
                self.lost.entry(folder).or_insert(Lost { retry: now, warned: false });
                continue;
            };
            if self.lost.get(&folder).is_some_and(|lost| now < lost.retry) {
                continue;
            }
            match watch(library, Path::new(path), changes, ignored) {
                Ok((watcher, gone)) => {
                    // Whatever happened while nobody watched has to be looked for. Not at
                    // startup, which would scan everything after every restart.
                    if self.started {
                        changes.note(library);
                    }
                    self.lost.remove(&folder);
                    self.folders.insert(folder, Watched { _watcher: watcher, identity, gone });
                }
                Err(error) => {
                    if !self.lost.get(&folder).is_some_and(|lost| lost.warned) {
                        warn(path, &error);
                    }
                    self.lost.insert(folder, Lost { retry: now + RETRY_AFTER, warned: true });
                }
            }
        }
        self.started = true;
    }
}

fn warn(folder: &str, error: &notify::Error) {
    tracing::warn!(folder, %error, "cannot watch a library folder; scheduled scans still cover it");
}

fn watch(
    library: &str,
    root: &Path,
    changes: &Changes,
    ignored: &Path,
) -> notify::Result<(RecommendedWatcher, Arc<AtomicBool>)> {
    let (library, changes) = (library.to_owned(), changes.clone());
    let (base, ignored) = (root.to_owned(), ignored.to_owned());
    let gone = Arc::new(AtomicBool::new(false));
    // Errors while the watch is being set up are about folders that were never watched, not
    // about changes.
    let ready = Arc::new(AtomicBool::new(false));
    let (lose, began) = (gone.clone(), ready.clone());
    let mut warned = false;
    let handler = move |event: notify::Result<Event>| match event {
        Ok(event) => {
            let moved = matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)));
            if moved && event.paths.contains(&base) {
                lose.store(true, Ordering::Relaxed);
            }
            if matters(&event, &base, &ignored) {
                changes.note(&library);
            }
        }
        Err(error) => {
            if !warned {
                warned = true;
                warn(&base.to_string_lossy(), &error);
            }
            // An error can mean that events were dropped.
            if began.load(Ordering::Relaxed) {
                changes.note(&library);
            }
        }
    };
    let config = Config::default().with_follow_symlinks(false).with_event_kinds(EventKindMask::CORE);
    let mut watcher = RecommendedWatcher::new(handler, config)?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    ready.store(true, Ordering::Relaxed);
    Ok((watcher, gone))
}

/// Whether a scan could see a difference. Hidden files are not scanned, and the server's own
/// data may lie inside a library.
fn matters(event: &Event, root: &Path, ignored: &Path) -> bool {
    if event.need_rescan() {
        return true;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    let skipped = |path: &PathBuf| {
        path.starts_with(ignored)
            || path.strip_prefix(root).is_ok_and(|below| {
                below.components().any(|c| c.as_os_str().as_encoded_bytes().starts_with(b"."))
            })
    };
    event.paths.is_empty() || !event.paths.iter().all(skipped)
}

/// Watches library folders until shutdown.
pub async fn run(app: Weak<App>) {
    let changes = Changes::default();
    let mut watching = Watching::default();
    let mut look_at = Instant::now();
    loop {
        let Some(app) = app.upgrade() else { return };
        if app.jobs.is_stopping() {
            return;
        }
        let delay = Duration::from_secs(app.config.watch_delay);
        if Instant::now() >= look_at {
            look_at = Instant::now() + delay.min(LOOK_EVERY);
            match folders(&app).await {
                Ok(wanted) => {
                    let changes = changes.clone();
                    let data = app.config.data_dir.clone();
                    // Its own thread: walking a large folder must not hold up shutting down,
                    // as a task on the runtime's blocking threads would.
                    let (done, looked) = oneshot::channel();
                    std::thread::spawn(move || {
                        let data = dunce::canonicalize(&data).unwrap_or(data);
                        watching.follow(wanted, &changes, &data);
                        let _ = done.send(watching);
                    });
                    watching = looked.await.unwrap_or_default();
                }
                Err(error) => tracing::error!(%error, "cannot read which folders to watch"),
            }
        }
        for library in changes.due(delay) {
            if let Err(error) = queue(&app, &changes, &library).await {
                tracing::error!(%error, "cannot queue a scan for a changed folder");
            }
        }
        drop(app);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn folders(app: &App) -> sqlx::Result<Vec<Folder>> {
    db::query_as("SELECT library_id, path FROM storage_locations WHERE provider = 'local'")
        .fetch_all(&app.db.read)
        .await
}

async fn queue(app: &App, changes: &Changes, library: &str) -> crate::error::Result<()> {
    // Taken first: what changes from here on needs another scan.
    let Some(span) = changes.take(library) else { return Ok(()) };
    // A running scan may be past the folder that changed, so wait for it to end.
    let queued = match app.jobs.is_unfinished(library).await {
        Ok(false) => app.jobs.enqueue_scan(library, false, false, None).await.map(|_| true),
        other => other.map(|_| false),
    };
    if !matches!(queued, Ok(true)) {
        changes.put_back(library, span);
    }
    queued.map(|_| ())
}
