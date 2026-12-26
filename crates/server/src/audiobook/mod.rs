//! Tools for people who may edit: chapters, track order, a report of what looks wrong, and
//! new files made from a book. Originals are only ever read.
//! See docs/decisions/0042-audiobook-tools.md.

use crate::db;
use crate::db::{Conn, QueryBuilder};
pub mod jobs;
pub mod made;
mod produce;
mod report;

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

pub use report::Issue;

use crate::App;
use crate::auth::Viewer;
use crate::catalog::{EditionKind, EditionStatus, parse_locks, push_scope};
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::moves;

/// Marks of an edition whose chapters or track order a person chose.
pub const CHAPTERS: &str = "chapters";
pub const TRACK_ORDER: &str = "track_order";
const MAX_CHAPTERS: usize = 5000;
const MAX_TITLE: usize = 500;

#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct AudioFile {
    pub id: String,
    pub name: String,
    pub format: String,
    pub size: i64,
    pub duration_ms: Option<i64>,
    /// Why the file could not be read, if it could not.
    pub error: Option<String>,
    #[serde(skip)]
    pub path: String,
    #[serde(skip)]
    pub modified_ms: i64,
    #[serde(skip)]
    pub fingerprint: String,
    #[serde(skip)]
    pub channels: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, FromRow, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChapterMark {
    pub title: String,
    /// From the start of the book.
    pub start_ms: i64,
    pub end_ms: i64,
}

/// One chapter as a person saves it.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChapterInput {
    pub title: String,
    pub start_ms: i64,
    /// Left out, it is where the next chapter starts, or the end of the book.
    pub end_ms: Option<i64>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChaptersInput {
    pub chapters: Vec<ChapterInput>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackOrder {
    /// Every file of the edition, once, in the order to play them.
    pub file_ids: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AudiobookView {
    pub edition_id: String,
    pub work_id: String,
    pub title: String,
    pub present: bool,
    pub duration_ms: i64,
    /// Whether the chapters were edited by hand, which scans then leave alone.
    pub chapters_locked: bool,
    pub track_order_locked: bool,
    pub files: Vec<AudioFile>,
    pub chapters: Vec<ChapterMark>,
    /// What looks wrong. Empty when nothing does.
    pub issues: Vec<Issue>,
    /// Newest first.
    pub jobs: Vec<jobs::AudioJob>,
    /// Where new files go on the server. Only shown to administrators.
    pub output_folder: Option<String>,
}

/// An edition as the tools need it.
pub(crate) struct Loaded {
    pub edition_id: String,
    pub work_id: String,
    pub title: String,
    pub status: EditionStatus,
    pub locks: Vec<String>,
    pub files: Vec<AudioFile>,
    pub chapters: Vec<ChapterMark>,
    pub location_id: String,
    pub provider: String,
    pub root: String,
}

impl Loaded {
    pub fn duration_ms(&self) -> i64 {
        self.files.iter().filter_map(|f| f.duration_ms).sum()
    }

    pub fn locked(&self, field: &str) -> bool {
        self.locks.iter().any(|l| l == field)
    }

    /// Where each file begins in the book.
    pub fn offsets(&self) -> Vec<i64> {
        offsets(self.files.iter().map(|f| f.duration_ms.unwrap_or(0)))
    }
}

pub(crate) fn offsets(lengths: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut at = 0;
    lengths
        .into_iter()
        .map(|length| {
            let start = at;
            at += length;
            start
        })
        .collect()
}

fn missing() -> AppError {
    AppError::not_found("edition_not_found", "That edition does not exist.")
}

pub(crate) fn require_editor(viewer: &Viewer) -> Result<()> {
    if viewer.can_edit() { Ok(()) } else { Err(AppError::forbidden()) }
}

/// An audiobook the viewer can see. Books they can't are reported as absent.
pub(crate) async fn load(conn: &mut Conn, viewer: Option<&Viewer>, id: &str) -> Result<Loaded> {
    let mut query = QueryBuilder::new(
        "SELECT e.id, e.work_id, w.title, e.kind, e.status, e.locked_fields,
                l.id AS location_id, l.provider, l.path AS root
         FROM editions e JOIN works w ON w.id = e.work_id
         JOIN storage_locations l ON l.id = e.location_id WHERE e.id = ",
    );
    query.push_bind(id.to_owned());
    if let Some(viewer) = viewer {
        push_scope(&mut query, viewer);
    }
    type Row = (String, String, String, EditionKind, EditionStatus, String, String, String, String);
    let row: Row = query.build_query_as().fetch_optional(&mut *conn).await?.ok_or_else(missing)?;
    let (edition_id, work_id, title, kind, status, locks, location_id, provider, root) = row;
    if kind != EditionKind::Audiobook {
        return Err(AppError::invalid("not_audiobook", "These tools are for audiobooks."));
    }
    let mut files: Vec<AudioFile> = db::query_as(
        "SELECT id, path AS name, format, size, duration_ms, error, path, modified_ms, fingerprint, channels
         FROM media_files WHERE edition_id = ? ORDER BY position",
    )
    .bind(&edition_id)
    .fetch_all(&mut *conn)
    .await?;
    for file in &mut files {
        file.name = file.path.rsplit('/').next().unwrap_or(&file.path).to_owned();
    }
    let chapters =
        db::query_as("SELECT title, start_ms, end_ms FROM chapters WHERE edition_id = ? ORDER BY position")
            .bind(&edition_id)
            .fetch_all(&mut *conn)
            .await?;
    Ok(Loaded {
        edition_id,
        work_id,
        title,
        status,
        locks: parse_locks(&locks),
        files,
        chapters,
        location_id,
        provider,
        root,
    })
}

pub async fn view(app: &App, viewer: &Viewer, edition_id: &str) -> Result<AudiobookView> {
    require_editor(viewer)?;
    let mut conn = app.db.read.acquire().await?;
    let book = load(&mut conn, Some(viewer), edition_id).await?;
    let issues = report::report(&mut conn, viewer, &book).await?;
    drop(conn);
    let jobs = app.jobs.audio.of_edition(edition_id).await?;
    Ok(AudiobookView {
        duration_ms: book.duration_ms(),
        present: book.status == EditionStatus::Present,
        chapters_locked: book.locked(CHAPTERS),
        track_order_locked: book.locked(TRACK_ORDER),
        output_folder: viewer.is_admin().then(|| app.config.output_root().display().to_string()),
        edition_id: book.edition_id,
        work_id: book.work_id,
        title: book.title,
        files: book.files,
        chapters: book.chapters,
        issues,
        jobs,
    })
}

/// Checks what a person saved and fills in where each chapter ends.
fn check_chapters(input: Vec<ChapterInput>, duration_ms: i64) -> Result<Vec<ChapterMark>> {
    let invalid = |message: String| AppError::invalid("invalid_chapters", message);
    if input.len() > MAX_CHAPTERS {
        return Err(invalid(format!("A book can have at most {MAX_CHAPTERS} chapters.")));
    }
    let mut chapters = Vec::with_capacity(input.len());
    let mut rest = input.into_iter().peekable();
    let mut number = 0;
    let mut previous_end = 0;
    while let Some(chapter) = rest.next() {
        number += 1;
        let title = shelfphonic_media::text::clean(&chapter.title)
            .ok_or_else(|| invalid(format!("Chapter {number} needs a name.")))?;
        if title.len() > MAX_TITLE {
            return Err(invalid(format!("The name of chapter {number} is too long.")));
        }
        let start_ms = chapter.start_ms;
        let end_ms = chapter.end_ms.unwrap_or_else(|| rest.peek().map_or(duration_ms, |c| c.start_ms));
        if start_ms < 0 || start_ms >= duration_ms {
            return Err(invalid(format!("Chapter {number} starts outside the book.")));
        }
        if start_ms < previous_end {
            return Err(invalid(format!("Chapter {number} starts before the one above it ends.")));
        }
        if end_ms <= start_ms || end_ms > duration_ms {
            return Err(invalid(format!("Chapter {number} must end after it starts, within the book.")));
        }
        previous_end = end_ms;
        chapters.push(ChapterMark { title, start_ms, end_ms });
    }
    Ok(chapters)
}

pub(crate) async fn write_chapters(
    conn: &mut Conn,
    edition_id: &str,
    chapters: &[ChapterMark],
) -> sqlx::Result<()> {
    db::query("DELETE FROM chapters WHERE edition_id = ?").bind(edition_id).execute(&mut *conn).await?;
    for (position, chapter) in chapters.iter().enumerate() {
        db::query(
            "INSERT INTO chapters (edition_id, position, start_ms, end_ms, title) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(edition_id)
        .bind(position as i64)
        .bind(chapter.start_ms)
        .bind(chapter.end_ms)
        .bind(&chapter.title)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Adds and removes marks that keep scans away, and notes that the edition changed.
pub(crate) async fn set_locks(
    conn: &mut Conn,
    edition_id: &str,
    add: &[&str],
    remove: &[&str],
) -> sqlx::Result<()> {
    let current: String = db::query_scalar("SELECT locked_fields FROM editions WHERE id = ?")
        .bind(edition_id)
        .fetch_one(&mut *conn)
        .await?;
    let mut locks: BTreeSet<String> = parse_locks(&current).into_iter().collect();
    locks.retain(|field| !remove.contains(&field.as_str()));
    locks.extend(add.iter().map(|f| (*f).to_owned()));
    db::query("UPDATE editions SET locked_fields = ?, updated_at = ? WHERE id = ?")
        .bind(serde_json::to_string(&locks).unwrap_or_else(|_| "[]".to_owned()))
        .bind(now_ms())
        .bind(edition_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn save_chapters(app: &App, viewer: &Viewer, edition_id: &str, input: ChaptersInput) -> Result<()> {
    require_editor(viewer)?;
    let mut tx = app.db.write.begin().await?;
    let book = load(&mut tx, Some(viewer), edition_id).await?;
    let chapters = check_chapters(input.chapters, book.duration_ms())?;
    write_chapters(&mut tx, edition_id, &chapters).await?;
    set_locks(&mut tx, edition_id, &[CHAPTERS], &[]).await?;
    tx.commit().await?;
    Ok(())
}

/// Moves chapters along with the files they are in. `files` are `(id, length)` in the old
/// order, `order` the ids in the new one.
pub(crate) fn follow_files(
    chapters: &[ChapterMark],
    files: &[(&str, i64)],
    order: &[&str],
) -> Vec<ChapterMark> {
    let old = offsets(files.iter().map(|f| f.1));
    let lengths: HashMap<&str, i64> = files.iter().copied().collect();
    let new: HashMap<&str, i64> = order
        .iter()
        .copied()
        .zip(offsets(order.iter().map(|id| lengths.get(id).copied().unwrap_or(0))))
        .collect();
    let mut moved: Vec<ChapterMark> = chapters
        .iter()
        .map(|chapter| {
            // The last file starting at or before it that has any length.
            let index = files
                .iter()
                .zip(&old)
                .rposition(|((_, length), start)| *length > 0 && *start <= chapter.start_ms);
            let Some(index) = index else { return chapter.clone() };
            let (id, length) = files[index];
            let within = chapter.start_ms - old[index];
            let Some(&to) = new.get(id).filter(|_| within < length) else { return chapter.clone() };
            // A chapter that ran on into the next file stops where its own file does.
            let end = (chapter.end_ms - old[index]).min(length);
            ChapterMark { title: chapter.title.clone(), start_ms: to + within, end_ms: to + end }
        })
        .collect();
    moved.sort_by_key(|c| c.start_ms);
    moved
}

pub(crate) async fn write_order(conn: &mut Conn, edition_id: &str, order: &[&str]) -> sqlx::Result<()> {
    for (position, id) in order.iter().enumerate() {
        db::query("UPDATE media_files SET position = ? WHERE id = ? AND edition_id = ?")
            .bind(position as i64)
            .bind(id)
            .bind(edition_id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn save_order(app: &App, viewer: &Viewer, edition_id: &str, input: TrackOrder) -> Result<()> {
    require_editor(viewer)?;
    let mut tx = app.db.write.begin().await?;
    let book = load(&mut tx, Some(viewer), edition_id).await?;
    let have: BTreeSet<&str> = book.files.iter().map(|f| f.id.as_str()).collect();
    let order: Vec<&str> = input.file_ids.iter().map(String::as_str).collect();
    if order.len() != have.len() || order.iter().copied().collect::<BTreeSet<_>>() != have {
        return Err(AppError::conflict(
            "tracks_changed",
            "Name every file of this book once. If a scan has changed the files, reload the page.",
        ));
    }
    let files: Vec<(&str, i64)> =
        book.files.iter().map(|f| (f.id.as_str(), f.duration_ms.unwrap_or(0))).collect();
    let chapters = follow_files(&book.chapters, &files, &order);
    let old = moves::layout(&mut tx, edition_id).await?;
    write_order(&mut tx, edition_id, &order).await?;
    moves::apply(&mut tx, edition_id, &old).await?;
    write_chapters(&mut tx, edition_id, &chapters).await?;
    set_locks(&mut tx, edition_id, &[TRACK_ORDER], &[]).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(chapters: &[(&str, i64, Option<i64>)]) -> Vec<ChapterInput> {
        chapters
            .iter()
            .map(|&(title, start_ms, end_ms)| ChapterInput { title: title.into(), start_ms, end_ms })
            .collect()
    }

    fn mark(title: &str, start_ms: i64, end_ms: i64) -> ChapterMark {
        ChapterMark { title: title.into(), start_ms, end_ms }
    }

    #[test]
    fn chapters_end_where_the_next_begins() {
        let saved = check_chapters(input(&[("One", 0, None), (" Two ", 40, Some(90))]), 100).unwrap();
        assert_eq!(saved, [mark("One", 0, 40), mark("Two", 40, 90)]);
    }

    #[test]
    fn chapters_that_make_no_sense_are_refused() {
        for bad in [
            &[("", 0, None)][..],
            &[("a", -1, None)],
            &[("a", 100, None)],
            &[("a", 0, Some(101))],
            &[("a", 5, Some(5))],
            &[("a", 0, Some(60)), ("b", 50, None)],
            &[("a", 50, None), ("b", 0, None)],
        ] {
            assert!(check_chapters(input(bad), 100).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn chapters_move_with_their_files() {
        let chapters = [mark("a", 0, 10), mark("b", 10, 30), mark("c", 30, 60)];
        let files = [("x", 30), ("y", 30)];
        let moved = follow_files(&chapters, &files, &["y", "x"]);
        assert_eq!(moved, [mark("c", 0, 30), mark("a", 30, 40), mark("b", 40, 60)]);
    }
}
