//! A whole book as one ZIP, made while it is sent. Nothing is kept on disk, and only a little
//! in memory. The files are stored as they are, since audio doesn't shrink.

use std::collections::HashSet;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures::{StreamExt, stream};
use shelfphonic_storage::{ObjectKey, ObjectMeta, StorageProvider};
use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, ZipWriter};

use crate::App;
use crate::catalog::FileLocation;
use crate::delivery::{disposition, storage_error};
use crate::error::{AppError, Result};

/// Archives being sent at once. Each holds a thread for as long as it takes to fetch.
pub const AT_ONCE: usize = 4;
const CHUNK: usize = 64 * 1024;
/// A download nobody reads for this long is given up, so that others can have the place.
const UNREAD: Duration = Duration::from_secs(10 * 60);

/// The end of the archive being written, which hands it on in pieces.
struct Pipe {
    send: mpsc::Sender<io::Result<Bytes>>,
    held: Vec<u8>,
    /// Set once anything has gone wrong. The ZIP library completes an archive it is dropped
    /// with, and what is half there must never arrive looking whole.
    broken: Arc<AtomicBool>,
    runtime: Handle,
}

impl Pipe {
    fn open(&self) -> io::Result<()> {
        if self.broken.load(Ordering::Relaxed) {
            return Err(io::Error::other("the download has already failed"));
        }
        Ok(())
    }

    fn pass_on(&mut self) -> io::Result<()> {
        self.open()?;
        if self.held.is_empty() {
            return Ok(());
        }
        let piece = Bytes::from(std::mem::take(&mut self.held));
        let sent = self.runtime.block_on(self.send.send_timeout(Ok(piece), UNREAD));
        sent.map_err(|_| {
            self.broken.store(true, Ordering::Relaxed);
            io::Error::other("nobody is reading")
        })
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.open()?;
        self.held.extend_from_slice(bytes);
        if self.held.len() >= CHUNK {
            self.pass_on()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.pass_on()
    }
}

struct Part {
    storage: Arc<dyn StorageProvider>,
    meta: ObjectMeta,
    name: String,
}

/// What each file is called in the archive: its path below the folder they all share, so that
/// discs kept in folders of their own stay apart.
fn names(paths: &[&str]) -> Vec<String> {
    let folders = |path: &str| {
        let mut parts: Vec<String> = path.split('/').map(str::to_owned).collect();
        parts.pop();
        parts
    };
    let mut shared = paths.first().map(|p| folders(p)).unwrap_or_default();
    for path in paths {
        let same = folders(path).iter().zip(&shared).take_while(|(a, b)| a == b).count();
        shared.truncate(same);
    }
    let mut taken = HashSet::new();
    paths
        .iter()
        .map(|path| {
            let below: Vec<&str> = path.split('/').skip(shared.len()).collect();
            // Scanned paths have neither, but nothing that unpacks outside its folder is sent.
            let safe: Vec<String> = below
                .into_iter()
                .filter(|part| !matches!(*part, "" | "." | ".."))
                .map(|part| part.replace('\\', "_"))
                .collect();
            let mut name = safe.join("/");
            // Two places can hold files of one name, and an archive can't.
            let mut n = 1;
            while !taken.insert(name.to_lowercase()) {
                n += 1;
                name = format!("{n} {}", safe.join("/"));
            }
            name
        })
        .collect()
}

fn add(zip: &mut ZipWriter<StreamWriter<Pipe>>, part: &Part, runtime: &Handle) -> io::Result<()> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(part.meta.size >= u64::from(u32::MAX));
    zip.start_file(part.name.as_str(), options)?;
    let mut content = runtime.block_on(part.storage.read(&part.meta.key, None)).map_err(io::Error::other)?;
    let mut length = 0;
    while let Some(piece) = runtime.block_on(content.next()) {
        let piece = piece?;
        length += piece.len() as u64;
        if length > part.meta.size {
            break;
        }
        zip.write_all(&piece)?;
    }
    // A file that changed or arrived short must not pass for the whole one.
    if length != part.meta.size {
        return Err(io::Error::other("a file arrived incomplete"));
    }
    Ok(())
}

/// Writes the archive into the channel. After an error the response is ended early, which the
/// browser reports as a failed download.
fn write(parts: &[Part], send: mpsc::Sender<io::Result<Bytes>>, runtime: &Handle) {
    let broken = Arc::new(AtomicBool::new(false));
    let pipe =
        Pipe { send: send.clone(), held: Vec::new(), broken: broken.clone(), runtime: runtime.clone() };
    let mut zip = ZipWriter::new_stream(pipe);
    let done = parts.iter().try_for_each(|part| add(&mut zip, part, runtime));
    let done = done.and_then(|()| zip.finish().map_err(io::Error::other)?.flush());
    if let Err(error) = done {
        // Before the writer is dropped, which would otherwise complete the archive.
        broken.store(true, Ordering::Relaxed);
        tracing::warn!(%error, "a book could not be sent as one archive");
        let _ = runtime.block_on(send.send_timeout(Err(error), UNREAD));
    }
}

/// Sends these files as one ZIP called after the book. Whoever calls this has already decided
/// that the recipient may have them.
pub async fn serve(app: &App, title: &str, files: Vec<FileLocation>) -> Result<Response> {
    let permit: OwnedSemaphorePermit =
        Arc::clone(&app.archiving).try_acquire_owned().map_err(|_| AppError::busy())?;
    let names = names(&files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>());
    // Every file is looked for first, so that one that is gone is said plainly.
    let mut parts = Vec::with_capacity(files.len());
    for (file, name) in files.into_iter().zip(names) {
        let storage = app
            .storage
            .open(&app.db.read, &file.location_id, &file.provider, &file.root)
            .await
            .map_err(storage_error)?;
        let key = ObjectKey::new(file.path).map_err(AppError::internal)?;
        let meta = storage.stat(&key).await.map_err(storage_error)?;
        parts.push(Part { storage, meta, name });
    }

    let (send, receive) = mpsc::channel(4);
    let runtime = Handle::current();
    tokio::task::spawn_blocking(move || {
        let _held = permit;
        write(&parts, send, &runtime);
    });
    let body = stream::unfold(receive, async |mut receive| {
        let piece = receive.recv().await?;
        Some((piece, receive))
    });
    let file = format!("{}.zip", title.replace(['/', '\\'], "-"));
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_owned()),
        (header::CONTENT_DISPOSITION, disposition("attachment", &file)),
        (header::CACHE_CONTROL, "private, no-store".to_owned()),
    ];
    Ok((headers, Body::from_stream(body)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_the_folders_below_the_shared_one() {
        assert_eq!(names(&["A/Book/01.mp3", "A/Book/02.mp3"]), ["01.mp3", "02.mp3"]);
        assert_eq!(names(&["A/Book/CD1/01.mp3", "A/Book/CD2/01.mp3"]), ["CD1/01.mp3", "CD2/01.mp3"]);
        assert_eq!(names(&["Alone.m4b"]), ["Alone.m4b"]);
        assert_eq!(names(&["A/x.mp3", "B/x.mp3"]), ["A/x.mp3", "B/x.mp3"]);
        assert_eq!(names(&["a/1.mp3", "a/1.mp3", "a/1.MP3"]), ["1.mp3", "2 1.mp3", "3 1.MP3"]);
        assert_eq!(names(&["x/../..\\up.mp3"]), [".._up.mp3"]);
    }
}
