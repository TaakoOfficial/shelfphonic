//! What looks wrong with an audiobook. Quick: it only reads what scans and checks stored.

use serde::Serialize;
use sqlx::{QueryBuilder, SqliteConnection};
use utoipa::ToSchema;

use super::Loaded;
use crate::auth::Viewer;
use crate::catalog::push_scope;
use crate::error::Result;
use crate::format::clock;

/// Smaller differences come from rounding.
const SLACK_MS: i64 = 500;
/// The most of one kind that is listed.
const MOST: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    NoChapters,
    /// Part of the book belongs to no chapter.
    Gap,
    /// Two chapters claim the same stretch.
    Overlap,
    /// A chapter ends before it starts, or runs past the end.
    OutOfRange,
    /// A file can't be read, or is damaged.
    Corrupt,
    /// The same recording twice, in this book or another.
    Duplicate,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Issue {
    pub code: IssueCode,
    pub message: String,
}

fn issue(code: IssueCode, message: String) -> Issue {
    Issue { code, message }
}

fn chapter_issues(book: &Loaded) -> Vec<Issue> {
    let duration = book.duration_ms();
    if book.chapters.is_empty() {
        return vec![issue(IssueCode::NoChapters, "This book has no chapters.".into())];
    }
    let mut found = Vec::new();
    // How far the chapters so far reach, and which of them reaches there.
    let mut reached = 0;
    let mut by = "";
    let gap = |from: i64, to: i64| {
        issue(IssueCode::Gap, format!("No chapter covers {} to {}.", clock(from), clock(to)))
    };
    for chapter in &book.chapters {
        let title = &chapter.title;
        if chapter.end_ms <= chapter.start_ms || chapter.end_ms > duration + SLACK_MS {
            found.push(issue(IssueCode::OutOfRange, format!("“{title}” has times that don't fit the book.")));
        }
        if chapter.start_ms > reached + SLACK_MS {
            found.push(gap(reached, chapter.start_ms));
        } else if chapter.start_ms < reached - SLACK_MS {
            found.push(issue(IssueCode::Overlap, format!("“{title}” starts before “{by}” ends.")));
        }
        if chapter.end_ms > reached {
            reached = chapter.end_ms;
            by = title;
        }
    }
    if duration > reached + SLACK_MS {
        found.push(gap(reached, duration));
    }
    found.truncate(MOST);
    found
}

pub(super) async fn report(
    conn: &mut SqliteConnection,
    viewer: &Viewer,
    book: &Loaded,
) -> Result<Vec<Issue>> {
    let mut found = chapter_issues(book);
    for file in &book.files {
        if let Some(error) = &file.error {
            let message = format!("{} can't be read: {error}", file.name);
            found.push(issue(IssueCode::Corrupt, message));
        }
    }

    // What a full read found, for the files as they still are.
    let damaged: Vec<(String, String)> = sqlx::query_as(
        "SELECT f.id, c.error FROM audio_checks c JOIN media_files f ON f.id = c.file_id
           AND f.fingerprint = c.fingerprint
         WHERE f.edition_id = ? AND c.error IS NOT NULL",
    )
    .bind(&book.edition_id)
    .fetch_all(&mut *conn)
    .await?;
    for (id, error) in damaged {
        if let Some(file) = book.files.iter().find(|f| f.id == id && f.error.is_none()) {
            let message = format!("{} is damaged: {error}", file.name);
            found.push(issue(IssueCode::Corrupt, message));
        }
    }

    // Elsewhere means only among books the viewer can see.
    let mut query = QueryBuilder::new(
        "WITH mine AS (
           SELECT f.id, f.fingerprint, c.hash FROM media_files f
           LEFT JOIN audio_checks c ON c.file_id = f.id AND c.fingerprint = f.fingerprint
           WHERE f.edition_id = ",
    );
    query.push_bind(book.edition_id.clone());
    query.push(
        ")
         SELECT m.id, o.path, o.edition_id, w.title,
                COALESCE(m.hash = k.hash, 0) AS certain
         FROM mine m
         JOIN media_files o ON o.fingerprint = m.fingerprint AND o.id <> m.id AND m.fingerprint <> ''
         LEFT JOIN audio_checks k ON k.file_id = o.id AND k.fingerprint = o.fingerprint
         JOIN editions e ON e.id = o.edition_id JOIN works w ON w.id = e.work_id
         WHERE (m.hash IS NULL OR k.hash IS NULL OR m.hash = k.hash)",
    );
    push_scope(&mut query, viewer);
    query.push(" ORDER BY m.id, o.id LIMIT 200");
    let same: Vec<(String, String, String, String, bool)> = query.build_query_as().fetch_all(conn).await?;
    let mut listed = 0;
    for (index, file) in book.files.iter().enumerate() {
        for (_, path, edition, title, certain) in same.iter().filter(|s| s.0 == file.id) {
            let other = path.rsplit('/').next().unwrap_or(path);
            let here = *edition == book.edition_id;
            // Two files of this book name each other; once is enough.
            if here && book.files[..index].iter().any(|f| &f.path == path) {
                continue;
            }
            let place = if here { String::new() } else { format!(" in “{title}”") };
            let how = if *certain { "the same as" } else { "very likely the same as" };
            let message = format!("{} is {how} {other}{place}.", file.name);
            if listed < MOST {
                found.push(issue(IssueCode::Duplicate, message));
                listed += 1;
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audiobook::{AudioFile, ChapterMark};
    use crate::catalog::EditionStatus;

    fn book(chapters: &[(i64, i64)]) -> Loaded {
        Loaded {
            edition_id: String::new(),
            work_id: String::new(),
            title: String::new(),
            status: EditionStatus::Present,
            locks: Vec::new(),
            files: vec![AudioFile {
                id: String::new(),
                name: String::new(),
                format: String::new(),
                size: 0,
                duration_ms: Some(10_000),
                error: None,
                path: String::new(),
                modified_ms: 0,
                fingerprint: String::new(),
                channels: None,
            }],
            chapters: chapters
                .iter()
                .map(|&(start_ms, end_ms)| ChapterMark { title: "c".into(), start_ms, end_ms })
                .collect(),
            location_id: String::new(),
            provider: String::new(),
            root: String::new(),
        }
    }

    fn codes(chapters: &[(i64, i64)]) -> Vec<IssueCode> {
        chapter_issues(&book(chapters)).into_iter().map(|i| i.code).collect()
    }

    #[test]
    fn finds_missing_and_overlapping_chapters() {
        use IssueCode::*;
        assert_eq!(codes(&[(0, 5000), (5200, 10_000)]), []);
        assert_eq!(codes(&[]), [NoChapters]);
        assert_eq!(codes(&[(2000, 10_000)]), [Gap]);
        assert_eq!(codes(&[(0, 4000)]), [Gap]);
        assert_eq!(codes(&[(0, 8000), (2000, 3000), (8000, 10_000)]), [Overlap]);
        assert_eq!(codes(&[(0, 12_000)]), [OutOfRange]);
    }
}
