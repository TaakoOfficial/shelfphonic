//! How much of each limit is in use. Everything is counted from the database or the disk.

use crate::db;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use utoipa::ToSchema;

use crate::App;
use crate::error::{AppError, Result};

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Usage {
    pub users: u64,
    pub libraries: u64,
    pub books: u64,
    /// The sum of the four below, which the storage limit is compared with.
    pub storage_bytes: u64,
    /// Files of books in the libraries, wherever they are kept. A file in two libraries is
    /// counted once.
    pub library_bytes: u64,
    pub podcast_bytes: u64,
    pub font_bytes: u64,
    /// What the audiobook tools made, and books the server added, that no library holds.
    pub made_bytes: u64,
    /// Sent this calendar month (UTC).
    pub transfer_bytes: u64,
    pub month: String,
}

async fn count(app: &App, query: &'static str) -> Result<u64> {
    let found: i64 = db::query_scalar(query).fetch_one(&app.db.write).await?;
    Ok(u64::try_from(found).unwrap_or(0))
}

struct Stored {
    library: u64,
    podcasts: u64,
    fonts: u64,
    made: u64,
}

impl Stored {
    fn total(&self) -> u64 {
        [self.library, self.podcasts, self.fonts, self.made].into_iter().fold(0, u64::saturating_add)
    }
}

async fn stored(app: &App) -> Result<Stored> {
    let library = count(
        app,
        "SELECT CAST(COALESCE(SUM(size), 0) AS BIGINT) FROM (
           SELECT DISTINCT l.provider, l.path AS root, f.path, f.size
           FROM media_files f
           JOIN editions e ON e.id = f.edition_id
           JOIN storage_locations l ON l.id = f.location_id
           WHERE e.status = 'present')",
    )
    .await?;
    let podcasts = count(
        app,
        "SELECT CAST(COALESCE(SUM(file_size), 0) AS BIGINT) FROM episodes WHERE download = 'done'",
    )
    .await?;
    let fonts = count(app, "SELECT CAST(COALESCE(SUM(size), 0) AS BIGINT) FROM fonts").await?;
    let libraries: Vec<String> =
        db::query_scalar("SELECT path FROM storage_locations WHERE provider = 'local'")
            .fetch_all(&app.db.write)
            .await?;
    let added: Vec<String> =
        db::query_scalar("SELECT path FROM added_folders").fetch_all(&app.db.write).await?;
    let mut written = vec![app.config.output_root()];
    written.extend(added.into_iter().map(PathBuf::from));
    let made = tokio::task::spawn_blocking(move || outside_libraries(&written, &libraries))
        .await
        .map_err(AppError::internal)?;
    Ok(Stored { library, podcasts, fonts, made })
}

/// What is in the folders the server wrote to and in no library, which counts it already.
/// Links are not followed.
fn outside_libraries(written: &[PathBuf], libraries: &[String]) -> u64 {
    let real = |path: &Path| dunce::canonicalize(path).ok();
    let libraries: Vec<PathBuf> = libraries.iter().filter_map(|path| real(Path::new(path))).collect();
    let mut folders: Vec<PathBuf> = written.iter().filter_map(|path| real(path)).collect();
    // One folder may be inside another.
    let mut seen = HashSet::new();
    let mut total = 0u64;
    while let Some(folder) = folders.pop() {
        if !seen.insert(folder.clone()) || libraries.iter().any(|library| folder.starts_with(library)) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                total = total.saturating_add(entry.metadata().map_or(0, |m| m.len()));
            }
        }
    }
    total
}

/// Bytes stored now.
pub async fn stored_bytes(app: &App) -> Result<u64> {
    Ok(stored(app).await?.total())
}

/// How many more bytes may be stored, or `None` when there is no limit.
pub async fn room(app: &App) -> Result<Option<u64>> {
    let Some(limit) = app.instance.settings().limits.max_storage_bytes else { return Ok(None) };
    Ok(Some(limit.saturating_sub(stored_bytes(app).await?)))
}

/// Refuses to add `bytes` more if they don't fit, or anything at all once full.
pub async fn check_room(app: &App, bytes: u64) -> Result<()> {
    match room(app).await? {
        Some(room) if bytes > room || room == 0 => Err(AppError::storage_limit()),
        _ => Ok(()),
    }
}

pub async fn usage(app: &App) -> Result<Usage> {
    let month = app.instance.flush().await?;
    let stored = stored(app).await?;
    Ok(Usage {
        users: count(app, "SELECT COUNT(*) FROM users").await?,
        libraries: count(app, "SELECT COUNT(*) FROM libraries").await?,
        books: count(app, "SELECT COUNT(*) FROM works").await?,
        storage_bytes: stored.total(),
        library_bytes: stored.library,
        podcast_bytes: stored.podcasts,
        font_bytes: stored.fonts,
        made_bytes: stored.made,
        transfer_bytes: app.instance.transferred(),
        month,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_no_library_holds_is_counted_once() {
        let dir = tempfile::tempdir().unwrap();
        for (path, bytes) in [("out/a", 3), ("out/book/b", 5), ("kept/c", 7)] {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0; bytes]).unwrap();
        }
        let at = |path: &str| dir.path().join(path);
        let written = [at("out"), at("out/book"), at("kept")];
        assert_eq!(outside_libraries(&written, &[]), 15);
        let kept = at("kept").to_str().unwrap().to_owned();
        assert_eq!(outside_libraries(&written, &[kept]), 8);
    }
}
