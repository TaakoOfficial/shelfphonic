//! What the tools have made and is still on disk. A folder counts only if it holds the
//! marker of the job that published it, so nothing else in the output folder is ever
//! counted against the limit or removed.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use utoipa::ToSchema;

use super::jobs::{MARKER, OutputFile};
use crate::App;
use crate::auth::Viewer;
use crate::db;
use crate::error::{AppError, Result};

/// A folder a job published.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MadeFolder {
    /// Below the output folder, such as `Author/Title [id]`.
    pub folder: String,
    pub size: u64,
    pub files: Vec<OutputFile>,
    #[serde(skip)]
    job: String,
    #[serde(skip)]
    at: PathBuf,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MadeFiles {
    pub output_folder: String,
    pub size: u64,
    /// The most they may take, if the server has a limit.
    pub limit: Option<u64>,
    pub folders: Vec<MadeFolder>,
}

/// Subfolders, not following links and leaving out hidden ones such as the staging folder.
fn subfolders(of: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(of) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect()
}

fn scan(output: &Path) -> Vec<MadeFolder> {
    let mut made = Vec::new();
    for (author, author_at) in subfolders(output) {
        for (title, at) in subfolders(&author_at) {
            let Ok(job) = std::fs::read_to_string(at.join(MARKER)) else { continue };
            let mut files: Vec<OutputFile> = std::fs::read_dir(&at)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    let size = entry.metadata().map_or(0, |m| m.len());
                    (name != MARKER).then_some(OutputFile { name, size, path: String::new() })
                })
                .collect();
            files.sort_by(|a, b| a.name.cmp(&b.name));
            let size = files.iter().map(|f| f.size).fold(0, u64::saturating_add);
            made.push(MadeFolder { folder: format!("{author}/{title}"), size, files, job, at });
        }
    }
    made.sort_by(|a, b| a.folder.cmp(&b.folder));
    made
}

/// Removes the named files of a made folder. The folder, and its author's, go once nothing
/// but the marker is left, so a file somebody else put there is kept.
fn remove(folder: &MadeFolder, names: &[&str]) -> io::Result<()> {
    for file in folder.files.iter().filter(|f| names.contains(&f.name.as_str())) {
        match std::fs::remove_file(folder.at.join(&file.name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    let others = std::fs::read_dir(&folder.at)?.flatten().any(|entry| entry.file_name() != MARKER);
    if !others {
        std::fs::remove_file(folder.at.join(MARKER))?;
        std::fs::remove_dir(&folder.at)?;
        // Fails, as it should, while the author has other books.
        if let Some(author) = folder.at.parent() {
            let _ = std::fs::remove_dir(author);
        }
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(AppError::internal)
}

async fn folders(app: &App) -> Result<Vec<MadeFolder>> {
    let output = app.config.output_root();
    blocking(move || match std::fs::read_dir(&output) {
        // An unreadable folder is not an empty one.
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(scan(&output)),
    })
    .await?
    .map_err(|error| {
        tracing::warn!(%error, "cannot read the folder of made files");
        AppError::conflict("output_unreadable", format!("The made files can't be read: {}.", error.kind()))
    })
}

/// Bytes the made files take now.
pub(super) async fn used(app: &App) -> Result<u64> {
    Ok(folders(app).await?.iter().map(|f| f.size).fold(0, u64::saturating_add))
}

/// Whether `bytes` more of made files stay within the server's limit.
pub(super) async fn fits(app: &App, bytes: u64) -> Result<bool> {
    let limit = app.config.output_max_bytes;
    if limit == 0 {
        return Ok(true);
    }
    let room = limit.saturating_sub(used(app).await?);
    Ok(room > 0 && bytes <= room)
}

fn cannot_delete(error: io::Error) -> AppError {
    tracing::warn!(%error, "cannot delete made files");
    AppError::conflict("delete_failed", format!("The files could not be deleted: {}.", error.kind()))
}

async fn forget(app: &App, job: &str) -> Result<()> {
    db::query("UPDATE audio_jobs SET outputs = '[]' WHERE id = ? AND state = 'completed'")
        .bind(job)
        .execute(&app.db.write)
        .await?;
    Ok(())
}

/// Removes what one job made, wherever its marker now is.
pub(super) async fn delete_of_job(app: &App, job: &str, names: Vec<String>) -> Result<()> {
    let found = folders(app).await?;
    let id = job.to_owned();
    blocking(move || {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        found.iter().filter(|f| f.job == id).try_for_each(|folder| remove(folder, &names))
    })
    .await?
    .map_err(cannot_delete)?;
    forget(app, job).await
}

/// Everything made that is still there, including what no book lists any more.
pub async fn list(app: &App, viewer: &Viewer) -> Result<MadeFiles> {
    require_admin(viewer)?;
    let folders = folders(app).await?;
    Ok(MadeFiles {
        output_folder: app.config.output_root().display().to_string(),
        size: folders.iter().map(|f| f.size).fold(0, u64::saturating_add),
        limit: Some(app.config.output_max_bytes).filter(|&limit| limit > 0),
        folders,
    })
}

/// Removes a made folder and what is in it, as listed. Only a folder that was listed can be
/// named, so there is no path to get wrong.
pub async fn delete_folder(app: &App, viewer: &Viewer, name: &str) -> Result<()> {
    require_admin(viewer)?;
    let found = folders(app).await?.into_iter().find(|f| f.folder == name);
    let folder =
        found.ok_or_else(|| AppError::not_found("folder_not_found", "Those files are not there."))?;
    let job = folder.job.clone();
    blocking(move || {
        let names: Vec<&str> = folder.files.iter().map(|f| f.name.as_str()).collect();
        remove(&folder, &names)
    })
    .await?
    .map_err(cannot_delete)?;
    forget(app, &job).await
}

fn require_admin(viewer: &Viewer) -> Result<()> {
    if viewer.is_admin() { Ok(()) } else { Err(AppError::forbidden()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marked_folders_are_seen_and_other_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let put = |path: &str, text: &str| {
            let at = dir.path().join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        put("Ann/Made/book.m4b", "12345");
        put(&format!("Ann/Made/{MARKER}"), "job-1");
        put("Ann/Made/notes.txt", "mine");
        put("Ann/Mine/book.m4b", "1");
        put(&format!(".shelfphonic-staging/job-2/{MARKER}"), "job-2");
        let found = scan(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].folder.as_str(), found[0].size), ("Ann/Made", 9));
        remove(&found[0], &["book.m4b"]).unwrap();
        assert!(!dir.path().join("Ann/Made/book.m4b").exists());
        assert!(dir.path().join("Ann/Made/notes.txt").exists() && dir.path().join("Ann/Mine").exists());
        remove(&scan(dir.path())[0], &["notes.txt"]).unwrap();
        assert!(!dir.path().join("Ann/Made").exists() && dir.path().join("Ann/Mine").exists());
    }
}
