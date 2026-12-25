//! Works out how KOReader would identify each ebook here, so that what it reports can be
//! matched to a book. Only while somebody has a KOReader password.

use crate::db;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use futures::StreamExt;
use md5::{Digest, Md5};
use shelfphonic_storage::{ByteRange, ObjectKey, StorageProvider};
use sqlx::FromRow;

use super::places;
use crate::App;
use crate::error::{AppError, Result};

/// How much KOReader reads at each sample.
const SAMPLE: u64 = 1024;
const BATCH: i64 = 100;
const PER_FILE: Duration = Duration::from_secs(30);
/// Picks up books added since, without being told.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// However often it is asked, a pass does not start more often than this.
const BETWEEN: Duration = Duration::from_secs(2);
/// A file that can't be read is left alone this long, twice as long after each failure.
const FIRST_REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(24 * 60 * 60);

/// Files that could not be read, by id and version, with when to try again and how often
/// they have failed. Reading from a bucket can cost money, and anyone's device can ask
/// for another look.
type Resting = HashMap<(String, i64, i64), (Instant, u32)>;

fn rest(failures: u32) -> Duration {
    FIRST_REST.saturating_mul(1 << failures.saturating_sub(1).min(16)).min(LONGEST_REST)
}

/// Where KOReader samples a file: see `util.partialMD5` in its source. The first offset is
/// `1024 << -2` in 32-bit arithmetic, which is 0.
fn offsets(size: u64) -> impl Iterator<Item = u64> {
    std::iter::once(0).chain((0..=10).map(|i| SAMPLE << (2 * i))).take_while(move |at| *at < size)
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn md5_hex(data: &[u8]) -> String {
    hex(&Md5::digest(data))
}

async fn partial_md5(storage: &dyn StorageProvider, key: &ObjectKey, size: u64) -> Option<String> {
    let mut hasher = Md5::new();
    for start in offsets(size) {
        let end = size.min(start + SAMPLE);
        let mut stream = storage.read(key, Some(ByteRange { start, end })).await.ok()?;
        let mut left = usize::try_from(end - start).ok()?;
        while left > 0 {
            // A file shorter than recorded has changed; the next scan will say so.
            let piece = stream.next().await?.ok()?;
            let take = piece.len().min(left);
            hasher.update(&piece[..take]);
            left -= take;
        }
    }
    Some(hex(&hasher.finalize()))
}

#[derive(FromRow)]
struct Wanting {
    id: String,
    size: i64,
    modified_ms: i64,
    path: String,
    location_id: String,
    provider: String,
    root: String,
}

async fn read(app: &App, file: &Wanting) -> Option<String> {
    let storage = app.storage.open(&app.db.read, &file.location_id, &file.provider, &file.root).await.ok()?;
    let key = ObjectKey::new(file.path.clone()).ok()?;
    partial_md5(storage.as_ref(), &key, u64::try_from(file.size).ok()?).await
}

/// One look through every ebook whose identifiers are missing or out of date. A file that
/// can't be read now is tried again later.
async fn pass(app: &Arc<App>, resting: &mut Resting) -> Result<()> {
    let wanted: bool =
        db::query_scalar("SELECT EXISTS (SELECT 1 FROM app_passwords WHERE purpose = 'koreader')")
            .fetch_one(&app.db.read)
            .await?;
    if !wanted {
        return Ok(());
    }
    let mut after = String::new();
    // Storage that hangs is left for the rest of the pass, so that it holds up no other.
    let mut stalled = HashSet::new();
    loop {
        let batch: Vec<Wanting> = db::query_as(
            "SELECT f.id, f.size, f.modified_ms, f.path, l.id AS location_id, l.provider, l.path AS root
             FROM media_files f
             JOIN editions e ON e.id = f.edition_id
             JOIN storage_locations l ON l.id = f.location_id
             LEFT JOIN koreader_files k ON k.file_id = f.id
             WHERE f.id > ?1 AND e.kind = 'ebook' AND e.status = 'present'
               AND (k.file_id IS NULL OR k.size <> f.size OR k.modified_ms <> f.modified_ms)
             ORDER BY f.id LIMIT ?2",
        )
        .bind(&after)
        .bind(BATCH)
        .fetch_all(&app.db.read)
        .await?;
        let Some(last) = batch.last() else { return Ok(()) };
        after.clone_from(&last.id);
        for file in batch {
            let version = (file.id.clone(), file.size, file.modified_ms);
            let early = resting.get(&version).is_some_and(|(until, _)| Instant::now() < *until);
            if early || stalled.contains(&file.location_id) {
                continue;
            }
            let answer = tokio::time::timeout(PER_FILE, read(app, &file)).await;
            if answer.is_err() {
                stalled.insert(file.location_id.clone());
            }
            let Ok(Some(content)) = answer else {
                tracing::debug!(file = %file.id, "cannot identify an ebook for KOReader yet");
                let failures = resting.get(&version).map_or(1, |(_, n)| n.saturating_add(1));
                resting.insert(version, (Instant::now() + rest(failures), failures));
                continue;
            };
            resting.remove(&version);
            let name = md5_hex(file.path.rsplit('/').next().unwrap_or_default().as_bytes());
            // The file may have been removed meanwhile.
            db::query(
                "INSERT INTO koreader_files (file_id, size, modified_ms, content, name)
                 SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM media_files WHERE id = ?1)
                 ON CONFLICT (file_id) DO UPDATE SET size = excluded.size,
                   modified_ms = excluded.modified_ms, content = excluded.content, name = excluded.name",
            )
            .bind(&file.id)
            .bind(file.size)
            .bind(file.modified_ms)
            .bind(&content)
            .bind(&name)
            .execute(&app.db.write)
            .await
            .map_err(AppError::from)?;
            // Someone may have read it in KOReader before it was known here.
            places::catch_up(app, &content, &name).await?;
        }
    }
}

pub async fn work(app: Weak<App>) {
    let mut resting = Resting::new();
    loop {
        let Some(running) = app.upgrade() else { return };
        if let Err(error) = pass(&running, &mut resting).await {
            tracing::warn!(%error, "cannot identify ebooks for KOReader");
        }
        let waiting = running.koreader.waiting.clone();
        drop(running);
        tokio::time::sleep(BETWEEN).await;
        let _ = tokio::time::timeout(LOOK_AGAIN, waiting.notified()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_keeps_failing_is_tried_less_often() {
        assert_eq!(rest(1), FIRST_REST);
        assert_eq!(rest(3), FIRST_REST * 4);
        assert_eq!(rest(u32::MAX), LONGEST_REST);
    }

    #[test]
    fn samples_where_koreader_does() {
        assert_eq!(offsets(0).count(), 0);
        assert_eq!(offsets(1024).collect::<Vec<_>>(), [0]);
        assert_eq!(offsets(1025).collect::<Vec<_>>(), [0, 1024]);
        assert_eq!(offsets(20_000).collect::<Vec<_>>(), [0, 1024, 4096, 16_384]);
        assert_eq!(offsets(u64::MAX).count(), 12);
        assert_eq!(offsets(u64::MAX).last(), Some(1 << 30));
    }
}
