//! Stores what was read. One transaction per book, so a scan can stop anywhere.

use crate::db;
use crate::db::Conn;
use std::collections::{HashMap, HashSet};

use shelfphonic_media::cover::StoredCover;
use shelfphonic_media::{BookTags, text};

use super::Known;
use super::group::{self, FoundBook, FoundEdition};
use super::read::{ReadBook, ReadEdition, ReadFile, build_chapters};
use crate::catalog::{EditionKind, parse_locks, write};
use crate::db::{Db, new_id, now_ms};
use crate::moves;

#[derive(Default)]
pub struct Outcome {
    pub added: bool,
    /// The books this made.
    pub created: Vec<String>,
    pub moved: bool,
    pub updated: bool,
}

#[allow(clippy::too_many_arguments)]
pub async fn store_book(
    db: &Db,
    library_id: &str,
    location_id: &str,
    book: &FoundBook,
    read: ReadBook,
    by_root: &HashMap<(&str, &str), &Known>,
    known: &[Known],
    vanished: &mut HashSet<&str>,
) -> sqlx::Result<Outcome> {
    let mut outcome = Outcome::default();
    let mut tx = db.write.begin().await?;

    let ReadBook { editions, cover, cover_is_page, record, sidecar } = read;

    // Match what was read to existing records: same place first, then same content.
    let mut matched: Vec<(ReadEdition, Option<&Known>)> = Vec::new();
    for edition in editions {
        let found = &book.editions[edition.index];
        let existing = match by_root.get(&(location_id, found.root.as_str())) {
            Some(known) => Some(*known),
            None => {
                // Known editions borrow from `known`, which outlives `vanished`.
                let moved = known
                    .iter()
                    .find(|k| k.fingerprint == edition.fingerprint && vanished.contains(k.id.as_str()));
                if let Some(moved) = moved {
                    vanished.remove(moved.id.as_str());
                    outcome.moved = true;
                }
                moved
            }
        };
        matched.push((edition, existing));
    }

    // New editions join the work their folder already belongs to, unless a person
    // decided otherwise for the edition they would follow.
    let sibling = book
        .editions
        .iter()
        .filter_map(|e| by_root.get(&(location_id, e.root.as_str())).copied())
        .chain(matched.iter().filter_map(|(_, k)| *k))
        .find(|k| !k.pinned)
        .map(|k| k.work_id.clone());
    let mut shared_work = match sibling {
        Some(id) => current_work(&mut tx, &id).await?,
        None => None,
    };

    let mut touched = Vec::new();
    let mut stored = Vec::new();
    for (edition, existing) in &matched {
        let found = &book.editions[edition.index];
        let existing_work = match existing {
            Some(k) => edition_work(&mut tx, &k.id).await?,
            None => None,
        };
        // A Calibre record describes the book; the files describe only themselves.
        let described = record.as_ref().map(|record| {
            let subtitle = record.subtitle.clone().or_else(|| edition.tags.subtitle.clone());
            let age_rating = record.age_rating.max(edition.tags.age_rating);
            BookTags { subtitle, age_rating, ..record.clone() }
        });
        let described = described.as_ref().unwrap_or(&edition.tags);
        let (work_id, created) = match existing_work.or_else(|| shared_work.clone()) {
            Some(id) => (id, false),
            None => {
                let id = create_work(&mut tx, library_id, described, &book.name_path).await?;
                shared_work = Some(id.clone());
                outcome.created.push(id.clone());
                (id, true)
            }
        };
        outcome.added |= created;
        outcome.updated |= !created;
        let (id, locks) =
            store_edition(&mut tx, location_id, &work_id, &found.root, found.kind, edition, *existing)
                .await?;
        db::query("UPDATE editions SET sidecar = ? WHERE id = ?")
            .bind(&sidecar)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        stored.push(id.clone());
        store_files(&mut tx, location_id, &id, edition, &locks).await?;
        // A record decides the book's details unless another one also describes the work.
        let others =
            if record.is_some() { Others::Records(&stored, &book.editions) } else { Others::Editions(&id) };
        let only = decides(&mut tx, &work_id, location_id, others).await?;
        update_work(&mut tx, library_id, &work_id, only, described).await?;
        if !touched.contains(&work_id) {
            touched.push(work_id);
        }
    }
    for work_id in &touched {
        if let Some(cover) = &cover {
            set_cover(&mut tx, work_id, cover, record.is_some(), cover_is_page).await?;
        }
        write::reindex(&mut tx, work_id).await?;
    }
    tx.commit().await?;
    if outcome.moved {
        outcome.updated = false;
    }
    Ok(outcome)
}

async fn current_work(conn: &mut Conn, id: &str) -> sqlx::Result<Option<String>> {
    db::query_scalar("SELECT id FROM works WHERE id = ?").bind(id).fetch_optional(conn).await
}

/// Asks the database rather than trusting the snapshot taken when the scan began:
/// someone may have merged or split books since.
async fn edition_work(conn: &mut Conn, edition_id: &str) -> sqlx::Result<Option<String>> {
    db::query_scalar("SELECT work_id FROM editions WHERE id = ?").bind(edition_id).fetch_optional(conn).await
}

async fn create_work(
    conn: &mut Conn,
    library_id: &str,
    tags: &BookTags,
    name_path: &str,
) -> sqlx::Result<String> {
    let id = new_id();
    let title = tags.title.as_deref().unwrap_or(name_path);
    db::query(
        "INSERT INTO works (id, library_id, title, sort_title, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
    )
    .bind(&id)
    .bind(library_id)
    .bind(title)
    .bind(text::sort_title(title))
    .bind(now_ms())
    .execute(conn)
    .await?;
    Ok(id)
}

async fn store_edition(
    conn: &mut Conn,
    location_id: &str,
    work_id: &str,
    root: &str,
    kind: EditionKind,
    read: &ReadEdition,
    existing: Option<&Known>,
) -> sqlx::Result<(String, Vec<String>)> {
    let now = now_ms();
    let size: i64 = read.files.iter().map(|f| f.meta.size as i64).sum();
    let duration: i64 = read.files.iter().filter_map(|f| f.audio.as_ref()).map(|a| a.duration_ms).sum();
    let id = existing.map_or_else(new_id, |k| k.id.clone());
    let locks: String = db::query_scalar(
        "INSERT INTO editions (id, work_id, location_id, root_path, kind, duration_ms, size,
                               fingerprint, created_at, updated_at, page_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET
           location_id = excluded.location_id, root_path = excluded.root_path,
           duration_ms = excluded.duration_ms, size = excluded.size,
           fingerprint = excluded.fingerprint, status = 'present', missing_since = NULL,
           updated_at = excluded.updated_at, page_count = excluded.page_count
         RETURNING locked_fields",
    )
    .bind(&id)
    .bind(work_id)
    .bind(location_id)
    .bind(root)
    .bind(kind)
    .bind((duration > 0).then_some(duration))
    .bind(size)
    .bind(&read.fingerprint)
    .bind(now)
    .bind(read.page_count)
    .fetch_one(&mut *conn)
    .await?;
    let locks = parse_locks(&locks);
    let locked = |field: &str| locks.iter().any(|l| l == field);
    let tags = &read.tags;
    db::query(
        "UPDATE editions SET
           publisher      = CASE WHEN ?2 THEN publisher ELSE ?3 END,
           published_year = CASE WHEN ?4 THEN published_year ELSE ?5 END,
           language       = CASE WHEN ?6 THEN language ELSE ?7 END,
           isbn           = CASE WHEN ?8 THEN isbn ELSE ?9 END,
           asin           = CASE WHEN ?10 THEN asin ELSE ?11 END
         WHERE id = ?1",
    )
    .bind(&id)
    .bind(locked("publisher"))
    .bind(&tags.publisher)
    .bind(locked("published_year"))
    .bind(tags.published_year)
    .bind(locked("language"))
    .bind(&tags.language)
    .bind(locked("isbn"))
    .bind(&tags.isbn)
    .bind(locked("asin"))
    .bind(&tags.asin)
    .execute(&mut *conn)
    .await?;
    if !locked("narrators") && kind == EditionKind::Audiobook {
        write::set_narrators(conn, &id, &tags.narrators).await?;
    }
    Ok((id, locks))
}

async fn store_files(
    conn: &mut Conn,
    location_id: &str,
    edition_id: &str,
    read: &ReadEdition,
    locks: &[String],
) -> sqlx::Result<()> {
    let locked = |field: &str| locks.iter().any(|l| l == field);
    // Files keep their ids across renames, so links to them keep working.
    let before = moves::layout(conn, edition_id).await?;
    let old: Vec<(String, String, String, i64, i64)> = db::query_as(
        "SELECT id, path, fingerprint, created_at, position FROM media_files WHERE edition_id = ?",
    )
    .bind(edition_id)
    .fetch_all(&mut *conn)
    .await?;
    // Which record each file had. The same content at the same path first, then the same
    // content elsewhere, so that two files that swapped names keep their places, and last
    // whatever was at the path.
    let mut had: Vec<Option<usize>> = vec![None; read.files.len()];
    let mut free: Vec<bool> = vec![true; old.len()];
    for pass in 0..3 {
        for (file, had) in read.files.iter().zip(&mut had).filter(|(_, had)| had.is_none()) {
            *had = (0..old.len()).find(|&i| {
                let path = old[i].1 == file.meta.key.as_str();
                let content = !old[i].2.is_empty() && old[i].2 == file.fingerprint;
                free[i] && [path && content, content, path][pass]
            });
            if let Some(i) = *had {
                free[i] = false;
            }
        }
    }
    let mut files: Vec<(&ReadFile, Option<usize>)> = read.files.iter().zip(had).collect();
    // An order chosen by hand stays. Files that are new to it go to the end.
    let reordered = locked("track_order");
    if reordered {
        files.sort_by_key(|(_, had)| had.map_or(i64::MAX, |i| old[i].4));
    }
    db::query("DELETE FROM media_files WHERE edition_id = ?").bind(edition_id).execute(&mut *conn).await?;

    for (position, (file, reuse)) in files.iter().enumerate() {
        let path = file.meta.key.as_str();
        release_path(conn, location_id, path).await?;
        let (id, created_at) = match reuse {
            Some(index) => (old[*index].0.clone(), old[*index].3),
            None => (new_id(), now_ms()),
        };
        let audio = file.audio.as_ref();
        db::query(
            "INSERT INTO media_files (id, edition_id, location_id, path, position, format, size,
               modified_ms, fingerprint, duration_ms, bitrate, codec, channels, sample_rate, error, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(edition_id)
        .bind(location_id)
        .bind(path)
        .bind(position as i64)
        .bind(group::format_of(&file.meta.key).unwrap_or_default())
        .bind(file.meta.size as i64)
        .bind(file.modified_ms)
        .bind(&file.fingerprint)
        .bind(audio.map(|a| a.duration_ms))
        .bind(audio.and_then(|a| a.bitrate))
        .bind(audio.map(|a| a.codec.as_str()))
        .bind(audio.and_then(|a| a.channels))
        .bind(audio.and_then(|a| a.sample_rate))
        .bind(&file.error)
        .bind(created_at)
        .execute(&mut *conn)
        .await?;
    }

    moves::apply(conn, edition_id, &before).await?;

    // Chapters edited by hand stay as they are.
    if locked("chapters") {
        return Ok(());
    }
    let rebuilt;
    let chapters = if reordered && !read.chapters.is_empty() {
        let ordered: Vec<&ReadFile> = files.iter().map(|(file, _)| *file).collect();
        rebuilt = build_chapters(&ordered);
        &rebuilt
    } else {
        &read.chapters
    };
    db::query("DELETE FROM chapters WHERE edition_id = ?").bind(edition_id).execute(&mut *conn).await?;
    for (position, (start, end, title)) in chapters.iter().enumerate() {
        db::query(
            "INSERT INTO chapters (edition_id, position, start_ms, end_ms, title) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(edition_id)
        .bind(position as i64)
        .bind(start)
        .bind(end)
        .bind(title)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Takes a path away from another edition, which happens when files are regrouped. An
/// edition left with no files at all was only ever the old grouping, so it goes too.
async fn release_path(conn: &mut Conn, location_id: &str, path: &str) -> sqlx::Result<()> {
    // Another edition losing a file changes where its listeners are.
    let from: Option<String> =
        db::query_scalar("SELECT edition_id FROM media_files WHERE location_id = ? AND path = ?")
            .bind(location_id)
            .bind(path)
            .fetch_optional(&mut *conn)
            .await?;
    let before = match &from {
        Some(edition) => moves::layout(conn, edition).await?,
        None => return Ok(()),
    };
    let row = db::query("DELETE FROM media_files WHERE location_id = ? AND path = ? RETURNING edition_id")
        .bind(location_id)
        .bind(path)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else { return Ok(()) };
    let edition: String = row.try_get(0)?;
    moves::apply(conn, &edition, &before).await?;
    let work: Option<String> = db::query_scalar(
        "DELETE FROM editions WHERE id = ?1
           AND NOT EXISTS (SELECT 1 FROM media_files WHERE edition_id = ?1) RETURNING work_id",
    )
    .bind(edition)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(work) = work {
        write::delete_if_empty(conn, &work).await?;
    }
    Ok(())
}

/// What would stop the source being read from deciding a work's details.
enum Others<'a> {
    /// Any edition but this one.
    Editions(&'a str),
    /// Another Calibre record: the ids stored so far, and every place this record covers.
    Records(&'a [String], &'a [FoundEdition]),
}

async fn decides(
    conn: &mut Conn,
    work_id: &str,
    location_id: &str,
    others: Others<'_>,
) -> sqlx::Result<bool> {
    let query = match others {
        Others::Editions(id) => {
            db::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM editions WHERE work_id = ?1 AND id <> ?2)")
                .bind(work_id)
                .bind(id)
        }
        Others::Records(ids, found) => {
            let roots: Vec<&str> = found.iter().map(|e| e.root.as_str()).collect();
            db::query_scalar(
                "SELECT NOT EXISTS (SELECT 1 FROM editions WHERE work_id = ?1 AND sidecar IS NOT NULL
                   AND id NOT IN (SELECT value FROM json_each(?2))
                   AND NOT (location_id = ?3 AND root_path IN (SELECT value FROM json_each(?4))))",
            )
            .bind(work_id)
            .bind(serde_json::to_string(ids).unwrap_or_default())
            .bind(location_id)
            .bind(serde_json::to_string(&roots).unwrap_or_default())
        }
    };
    query.fetch_one(conn).await
}

/// The only source of a work's details decides them. Further ones just fill gaps.
/// Locked fields are never touched.
async fn update_work(
    conn: &mut Conn,
    library_id: &str,
    work_id: &str,
    only: bool,
    tags: &BookTags,
) -> sqlx::Result<()> {
    let (locks, has_authors, has_series, has_genres): (String, bool, bool, bool) = db::query_as(
        "SELECT locked_fields,
               EXISTS (SELECT 1 FROM work_authors WHERE work_id = ?1),
               EXISTS (SELECT 1 FROM work_series WHERE work_id = ?1),
               EXISTS (SELECT 1 FROM work_genres WHERE work_id = ?1)
             FROM works WHERE id = ?1",
    )
    .bind(work_id)
    .fetch_one(&mut *conn)
    .await?;
    let locks = parse_locks(&locks);
    let open = |field: &str| !locks.iter().any(|l| l == field);

    if only
        && open("title")
        && let Some(title) = &tags.title
    {
        db::query("UPDATE works SET title = ?, sort_title = ? WHERE id = ?")
            .bind(title)
            .bind(text::sort_title(title))
            .bind(work_id)
            .execute(&mut *conn)
            .await?;
    }
    // For each field: may it change, and may it be replaced or only filled in?
    db::query(
        "UPDATE works SET updated_at = ?2,
           subtitle       = CASE WHEN ?4 AND ?3 THEN ?5 WHEN ?4 THEN COALESCE(subtitle, ?5) ELSE subtitle END,
           description    = CASE WHEN ?6 AND ?3 THEN ?7 WHEN ?6 THEN COALESCE(description, ?7) ELSE description END,
           published_year = CASE WHEN ?8 AND ?3 THEN ?9 WHEN ?8 THEN COALESCE(published_year, ?9) ELSE published_year END,
           -- A further source can only make a rating stricter. MAX is null if either side is.
           age_rating     = CASE WHEN ?10 AND ?3 THEN ?11
                                 WHEN ?10 THEN MAX(COALESCE(age_rating, ?11), COALESCE(?11, age_rating))
                                 ELSE age_rating END
         WHERE id = ?1",
    )
    .bind(work_id)
    .bind(now_ms())
    .bind(only)
    .bind(open("subtitle"))
    .bind(&tags.subtitle)
    .bind(open("description"))
    .bind(&tags.description)
    .bind(open("published_year"))
    .bind(tags.published_year)
    .bind(open("age_rating"))
    .bind(tags.age_rating.map(i64::from))
    .execute(&mut *conn)
    .await?;

    if open("authors") && (only || !has_authors) {
        write::set_authors(conn, work_id, &tags.authors).await?;
    }
    if open("series") && (only || !has_series) {
        let series: Vec<_> = tags.series.iter().map(|s| (s.name.clone(), s.sequence.clone())).collect();
        write::set_series(conn, library_id, work_id, &series).await?;
    }
    if open("genres") && (only || !has_genres) {
        write::set_genres(conn, work_id, &tags.genres).await?;
    }
    Ok(())
}

/// `replace`: the cover belongs to the book as a whole, not to one of its files. A drawn
/// `page` is the least of covers, and takes no other's place.
async fn set_cover(
    conn: &mut Conn,
    work_id: &str,
    cover: &StoredCover,
    replace: bool,
    page: bool,
) -> sqlx::Result<()> {
    db::query(
        "UPDATE works SET cover_hash = ?2, cover_width = ?3, cover_height = ?4
         WHERE id = ?1 AND instr(locked_fields, '\"cover\"') = 0 AND (cover_hash IS NULL
           OR (NOT ?6 AND (?5 OR (SELECT COUNT(*) FROM editions WHERE work_id = ?1) = 1)))",
    )
    .bind(work_id)
    .bind(&cover.hash)
    .bind(i64::from(cover.width))
    .bind(i64::from(cover.height))
    .bind(replace)
    .bind(page)
    .execute(conn)
    .await
    .map(drop)
}
