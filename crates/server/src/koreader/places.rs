//! Places as KOReader reports them, and how they relate to the web reader's.
//!
//! PDF and comic places are page numbers on both sides. An EPUB place in KOReader is a
//! position in its own document tree, of which only the chapter means anything here; see
//! docs/decisions/0021-koreader-sync.md.

use crate::db;
use crate::db::QueryBuilder;
use std::sync::Arc;

use sqlx::FromRow;

use crate::App;
use crate::auth::Viewer;
use crate::catalog;
use crate::db::{Db, now_ms};
use crate::error::Result;
use crate::reading;

/// Kept per account, so that reporting made-up documents can't fill the disk.
const PER_USER: i64 = 5000;
/// Copies of the same file that one report is applied to.
const COPIES: i64 = 20;
/// People brought up to date when a book is first identified.
const WAITING: i64 = 100;

#[derive(Debug, Clone, FromRow)]
pub struct Stored {
    pub device_id: String,
    pub device: String,
    pub progress: String,
    pub percentage: f64,
    pub updated_at: i64,
}

/// An ebook here that a document identifier stands for.
#[derive(Debug, FromRow)]
struct Target {
    edition_id: String,
    format: String,
}

/// The books the viewer may see that this identifier means. Identical files are all meant;
/// a file name only counts when it names a single book.
async fn targets(db: &Db, viewer: &Viewer, document: &str) -> Result<Vec<Target>> {
    for (column, most) in [("k.content = ", COPIES), ("k.name = ", 2)] {
        // Only the file the web reader opens, and only while it is as it was identified.
        let mut query = QueryBuilder::new(
            "SELECT f.edition_id, f.format FROM koreader_files k
             JOIN media_files f ON f.id = k.file_id AND f.size = k.size AND f.modified_ms = k.modified_ms
             JOIN editions e ON e.id = f.edition_id AND e.kind = 'ebook'
             JOIN works w ON w.id = e.work_id
             WHERE f.id = (SELECT x.id FROM media_files x WHERE x.edition_id = f.edition_id
                           ORDER BY x.position LIMIT 1) AND ",
        );
        query.push(column).push_bind(document.to_owned());
        catalog::push_scope(&mut query, viewer);
        query.push(" ORDER BY f.edition_id LIMIT ").push_bind(most);
        let found: Vec<Target> = query.build_query_as().fetch_all(&db.read).await?;
        if column.starts_with("k.name") && found.len() > 1 {
            return Ok(Vec::new());
        }
        if !found.is_empty() {
            return Ok(found);
        }
    }
    Ok(Vec::new())
}

/// The chapter, from 0, in a position such as `/body/DocFragment[3]/body/p[2]/text().4`.
fn chapter_of(progress: &str) -> Option<u32> {
    let rest = progress.strip_prefix("/body/DocFragment")?;
    let Some(rest) = rest.strip_prefix('[') else {
        // Without a number it is the only one.
        return (rest.is_empty() || rest.starts_with(['/', '.'])).then_some(0);
    };
    rest.split_once(']')?.0.parse::<u32>().ok()?.checked_sub(1)
}

/// The web reader's way of writing a place KOReader reported, if there is one. In an EPUB,
/// `~` marks an estimate: the reader works out the page from how far through the book it is.
fn web_location(format: &str, progress: &str, percentage: f64) -> Option<String> {
    match format {
        "pdf" | "cbz" | "cbr" | "cb7" => {
            progress.parse::<u32>().ok().filter(|page| *page > 0).map(|p| p.to_string())
        }
        "epub" | "kepub" => Some(match chapter_of(progress) {
            Some(chapter) => format!("{chapter}:~{percentage:.4}"),
            None => format!("~{percentage:.4}"),
        }),
        // KOReader's way of naming a place in these says nothing about our chapters.
        "fb2" | "fbz" | "mobi" | "azw3" => Some(format!("~{percentage:.4}")),
        _ => None,
    }
}

/// Brings the web reader up to this report, unless it holds something newer.
async fn apply(app: &App, viewer: &Viewer, document: &str, place: &Stored) -> Result<()> {
    for target in targets(&app.db, viewer, document).await? {
        let Some(location) = web_location(&target.format, &place.progress, place.percentage) else {
            continue;
        };
        reading::record(&app.db, viewer, &target.edition_id, &location, place.percentage, place.updated_at)
            .await?;
        app.reading_changed(viewer, &target.edition_id);
    }
    Ok(())
}

pub struct Report {
    pub document: String,
    pub progress: String,
    pub percentage: f64,
    pub device: String,
    pub device_id: String,
}

/// Takes a report and returns when it counts from. A device saying again what it said last
/// is not a new action, so it replaces nothing: KOReader sends the place when a book is
/// closed, and again after being offline, whether or not anyone read further.
pub async fn report(app: &Arc<App>, viewer: &Viewer, report: Report) -> Result<i64> {
    let now = now_ms();
    let mut tx = app.db.write.begin().await?;
    let before: Option<(String, f64, i64)> = db::query_as(
        "SELECT progress, percentage, updated_at FROM koreader_places
         WHERE user_id = ? AND document = ? AND device_id = ?",
    )
    .bind(&viewer.user_id)
    .bind(&report.document)
    .bind(&report.device_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((progress, percentage, at)) = &before
        && *progress == report.progress
        && (*percentage - report.percentage).abs() < 1e-9
    {
        return Ok(*at);
    }
    db::query(
        "INSERT INTO koreader_places
           (user_id, document, device_id, device, progress, percentage, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (user_id, document, device_id) DO UPDATE SET device = excluded.device,
           progress = excluded.progress, percentage = excluded.percentage,
           updated_at = excluded.updated_at, forgotten = FALSE",
    )
    .bind(&viewer.user_id)
    .bind(&report.document)
    .bind(&report.device_id)
    .bind(&report.device)
    .bind(&report.progress)
    .bind(report.percentage)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if before.is_none() {
        db::query(
            "DELETE FROM koreader_places WHERE user_id = ?1 AND (document, device_id) IN
               (SELECT document, device_id FROM koreader_places WHERE user_id = ?1
                ORDER BY updated_at DESC LIMIT 9223372036854775807 OFFSET ?2)",
        )
        .bind(&viewer.user_id)
        .bind(PER_USER)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let stored = Stored {
        device_id: report.device_id,
        device: report.device,
        progress: report.progress,
        percentage: report.percentage,
        updated_at: now,
    };
    if targets(&app.db, viewer, &report.document).await?.is_empty() {
        // Perhaps a book that has not been identified yet.
        app.koreader.waiting.notify_one();
    } else {
        apply(app, viewer, &report.document, &stored).await?;
    }
    Ok(now)
}

/// The newest place from a device, the web reader or an app, in terms KOReader understands.
pub async fn latest(db: &Db, viewer: &Viewer, document: &str) -> Result<Option<Stored>> {
    let reported: Option<Stored> = db::query_as(
        "SELECT device_id, device, progress, percentage, updated_at FROM koreader_places
         WHERE user_id = ? AND document = ? AND NOT forgotten ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(&viewer.user_id)
    .bind(document)
    .fetch_optional(&db.read)
    .await?;
    let mut newest = reported;
    for target in targets(db, viewer, document).await? {
        let here: Option<(String, f64, bool, i64)> = db::query_as(
            "SELECT location, fraction, app_location IS NOT NULL, updated_at FROM reading
             WHERE user_id = ? AND edition_id = ? AND (fraction > 0 OR finished OR app_location IS NOT NULL)",
        )
        .bind(&viewer.user_id)
        .bind(&target.edition_id)
        .fetch_optional(&db.read)
        .await?;
        let Some((location, fraction, from_app, updated_at)) = here else { continue };
        // A live app update may have replaced a device report in the same millisecond.
        if newest
            .as_ref()
            .is_some_and(|n| n.updated_at > updated_at || (n.updated_at == updated_at && !from_app))
        {
            continue;
        }
        // A page means the same to both. For an EPUB, an empty position makes KOReader go
        // by how far through the book it is.
        let progress = match target.format.as_str() {
            "pdf" | "cbz" | "cbr" | "cb7" => location,
            _ => String::new(),
        };
        newest = Some(Stored {
            device_id: "shelfphonic".to_owned(),
            device: if from_app { "Shelfphonic app" } else { "Shelfphonic web" }.to_owned(),
            progress,
            percentage: fraction,
            updated_at,
        });
    }
    Ok(newest)
}

/// Applies what was already reported about a book that has just been identified.
pub(super) async fn catch_up(app: &Arc<App>, content: &str, name: &str) -> Result<()> {
    let waiting: Vec<(String, String)> = db::query_as(
        "SELECT DISTINCT user_id, document FROM koreader_places
         WHERE document IN (?, ?) AND NOT forgotten LIMIT ?",
    )
    .bind(content)
    .bind(name)
    .bind(WAITING)
    .fetch_all(&app.db.read)
    .await?;
    for (user_id, document) in waiting {
        let Some(viewer) = app.auth.viewer(&user_id).await? else { continue };
        let newest: Option<Stored> = db::query_as(
            "SELECT device_id, device, progress, percentage, updated_at FROM koreader_places
             WHERE user_id = ? AND document = ? AND NOT forgotten ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(&user_id)
        .bind(&document)
        .fetch_optional(&app.db.read)
        .await?;
        if let Some(place) = newest {
            apply(app, &viewer, &document, &place).await?;
        }
    }
    Ok(())
}

/// The person forgot their place in a book: devices are no longer told of it.
pub async fn forget(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<()> {
    db::query(
        "UPDATE koreader_places SET forgotten = TRUE WHERE user_id = ?1 AND document IN
           (SELECT k.content FROM koreader_files k JOIN media_files f ON f.id = k.file_id
            WHERE f.edition_id = ?2
            UNION SELECT k.name FROM koreader_files k JOIN media_files f ON f.id = k.file_id
            WHERE f.edition_id = ?2)",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .execute(&db.write)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_koreader_place_means_here() {
        assert_eq!(chapter_of("/body/DocFragment[20]/body/p[22]/img.0"), Some(19));
        assert_eq!(chapter_of("/body/DocFragment/body/p[1]/text().0"), Some(0));
        for not in ["/body/DocFragment[0]/body", "/body/DocFragment[x]", "/body/DocFragments", "12", ""] {
            assert_eq!(chapter_of(not), None, "{not}");
        }
        assert_eq!(web_location("epub", "/body/DocFragment[2]/body", 0.5), Some("1:~0.5000".into()));
        assert_eq!(web_location("kepub", "elsewhere", 0.25), Some("~0.2500".into()));
        assert_eq!(web_location("fb2", "/body/body/section[2]/p", 0.5), Some("~0.5000".into()));
        assert_eq!(web_location("pdf", "12", 0.5), Some("12".into()));
        for not in [("cbz", "0"), ("pdf", "/body/DocFragment[2]"), ("doc", "3")] {
            assert_eq!(web_location(not.0, not.1, 0.5), None);
        }
    }
}
