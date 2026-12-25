//! Highlights, notes and bookmarks in ebooks and comics. Private to whoever made them, and
//! out of reach once they lose access to the library. See docs/decisions/0034-annotations.md.

use crate::db;
use crate::db::QueryBuilder;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

/// Lengths in characters. A quote is what is highlighted, so it bounds a highlight.
const MAX_QUOTE: usize = 2000;
const MAX_CONTEXT: usize = 64;
const MAX_NOTE: usize = 10_000;
const MAX_PATH: usize = 1000;
const MAX_HEADING: usize = 200;
/// For one person in one book.
const MAX_EACH: i64 = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum AnnotationKind {
    Highlight,
    Bookmark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Colour {
    Yellow,
    Green,
    Blue,
    Pink,
}

/// A place in running text (EPUB, FB2, MOBI, AZW3).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    #[schema(minimum = 0)]
    pub chapter: i64,
    /// The chapter's `path`, which outlasts a change in the order of chapters.
    pub chapter_path: String,
    /// Characters from the start of the chapter, as UTF-16 units. A bookmark may be empty.
    #[schema(minimum = 0)]
    pub start: i64,
    #[schema(minimum = 0)]
    pub end: i64,
    /// The words at the place.
    pub quote: String,
    /// What comes just before and after them, to tell repeats apart.
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    /// The name of the part of the book, for lists.
    #[serde(default)]
    pub heading: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Annotation {
    pub id: String,
    pub edition_id: String,
    pub kind: AnnotationKind,
    /// The page, in a PDF or comic.
    pub page: Option<i64>,
    /// The place, in running text.
    pub anchor: Option<Anchor>,
    /// Highlights only.
    pub colour: Option<Colour>,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewAnnotation {
    pub kind: AnnotationKind,
    pub page: Option<i64>,
    pub anchor: Option<Anchor>,
    pub colour: Option<Colour>,
    #[serde(default)]
    pub note: String,
}

/// What can be changed. Leave out what should stay as it is.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AnnotationChange {
    pub colour: Option<Colour>,
    pub note: Option<String>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    edition_id: String,
    kind: AnnotationKind,
    page: Option<i64>,
    chapter: Option<i64>,
    chapter_path: Option<String>,
    start_offset: Option<i64>,
    end_offset: Option<i64>,
    quote: Option<String>,
    prefix: Option<String>,
    suffix: Option<String>,
    heading: Option<String>,
    colour: Option<Colour>,
    note: String,
    created_at: i64,
    updated_at: i64,
}

impl From<Row> for Annotation {
    fn from(r: Row) -> Self {
        let anchor = r.chapter.map(|chapter| Anchor {
            chapter,
            chapter_path: r.chapter_path.unwrap_or_default(),
            start: r.start_offset.unwrap_or_default(),
            end: r.end_offset.unwrap_or_default(),
            quote: r.quote.unwrap_or_default(),
            prefix: r.prefix.unwrap_or_default(),
            suffix: r.suffix.unwrap_or_default(),
            heading: r.heading.unwrap_or_default(),
        });
        Self {
            id: r.id,
            edition_id: r.edition_id,
            kind: r.kind,
            page: r.page,
            anchor,
            colour: r.colour,
            note: r.note,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

/// The viewer's annotations in an edition they may still see.
fn query(viewer: &Viewer, edition_id: &str) -> QueryBuilder {
    let mut query = QueryBuilder::new(
        "SELECT a.id, a.edition_id, a.kind, a.page, a.chapter, a.chapter_path, a.start_offset, a.end_offset,
                a.quote, a.prefix, a.suffix, a.heading, a.colour, a.note, a.created_at, a.updated_at
         FROM annotations a JOIN editions e ON e.id = a.edition_id JOIN works w ON w.id = e.work_id
         WHERE a.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    query.push(" AND a.edition_id = ").push_bind(edition_id.to_owned());
    catalog::push_scope(&mut query, viewer);
    query
}

/// In the order of the book. The caller has checked that the viewer may see the edition.
pub async fn list(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<Vec<Annotation>> {
    let mut query = query(viewer, edition_id);
    query.push(
        " ORDER BY COALESCE(a.page, a.chapter) NULLS FIRST, a.start_offset NULLS FIRST, a.created_at, a.id",
    );
    let rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(rows.into_iter().map(Annotation::from).collect())
}

async fn one(db: &Db, viewer: &Viewer, edition_id: &str, id: &str) -> Result<Annotation> {
    let mut query = query(viewer, edition_id);
    query.push(" AND a.id = ").push_bind(id.to_owned());
    let row: Option<Row> = query.build_query_as().fetch_optional(&db.read).await?;
    row.map(Annotation::from)
        .ok_or_else(|| AppError::not_found("annotation_not_found", "There is no such note."))
}

fn invalid(message: &str) -> AppError {
    AppError::invalid("invalid_annotation", message)
}

fn note_of(note: &str) -> Result<String> {
    let note = note.trim();
    if note.chars().count() > MAX_NOTE {
        return Err(invalid("A note can be 10,000 characters at most."));
    }
    Ok(note.to_owned())
}

fn check_anchor(anchor: &Anchor, kind: AnnotationKind) -> Result<()> {
    let long = |text: &str, most: usize| text.chars().count() > most;
    let empty = anchor.end == anchor.start;
    if anchor.chapter < 0
        || anchor.start < 0
        || anchor.end < anchor.start
        || (kind == AnnotationKind::Highlight && (empty || anchor.quote.trim().is_empty()))
    {
        return Err(invalid("That is not a place in the book."));
    }
    if long(&anchor.quote, MAX_QUOTE) {
        return Err(invalid("That is too much text for one highlight."));
    }
    if long(&anchor.prefix, MAX_CONTEXT)
        || long(&anchor.suffix, MAX_CONTEXT)
        || long(&anchor.chapter_path, MAX_PATH)
        || long(&anchor.heading, MAX_HEADING)
    {
        return Err(invalid("That is not a place in the book."));
    }
    Ok(())
}

/// Keeps a new annotation. `paged` says whether the book is a PDF or comic, where only pages
/// can be marked. Bookmarking a page a second time gives back the bookmark already there.
pub async fn add(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    paged: bool,
    new: NewAnnotation,
) -> Result<Annotation> {
    let note = note_of(&new.note)?;
    if (new.kind == AnnotationKind::Highlight) != new.colour.is_some() {
        return Err(invalid("A highlight has a colour, and a bookmark has none."));
    }
    match (paged, new.page, &new.anchor) {
        (true, Some(page), None) if page >= 1 && new.kind == AnnotationKind::Bookmark => {}
        (false, None, Some(anchor)) => check_anchor(anchor, new.kind)?,
        _ => return Err(invalid("That kind of mark can't be made in this book.")),
    }

    let id = new_id();
    let now = now_ms();
    let mut tx = db.write.begin().await?;
    if let Some(page) = new.page {
        let there: Option<String> =
            db::query_scalar("SELECT id FROM annotations WHERE user_id = ? AND edition_id = ? AND page = ?")
                .bind(&viewer.user_id)
                .bind(edition_id)
                .bind(page)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(there) = there {
            tx.rollback().await?;
            return one(db, viewer, edition_id, &there).await;
        }
    }
    let count: i64 =
        db::query_scalar("SELECT COUNT(*) FROM annotations WHERE user_id = ? AND edition_id = ?")
            .bind(&viewer.user_id)
            .bind(edition_id)
            .fetch_one(&mut *tx)
            .await?;
    if count >= MAX_EACH {
        return Err(invalid("This book has as many notes and highlights as it can hold."));
    }
    let anchor = new.anchor.as_ref();
    db::query(
        "INSERT INTO annotations (id, user_id, edition_id, kind, page, chapter, chapter_path, start_offset,
             end_offset, quote, prefix, suffix, heading, colour, note, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(new.kind)
    .bind(new.page)
    .bind(anchor.map(|a| a.chapter))
    .bind(anchor.map(|a| a.chapter_path.as_str()))
    .bind(anchor.map(|a| a.start))
    .bind(anchor.map(|a| a.end))
    .bind(anchor.map(|a| a.quote.as_str()))
    .bind(anchor.map(|a| a.prefix.as_str()))
    .bind(anchor.map(|a| a.suffix.as_str()))
    .bind(anchor.map(|a| a.heading.as_str()))
    .bind(new.colour)
    .bind(note)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    one(db, viewer, edition_id, &id).await
}

pub async fn change(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    id: &str,
    change: AnnotationChange,
) -> Result<Annotation> {
    let current = one(db, viewer, edition_id, id).await?;
    if change.colour.is_some() && current.kind != AnnotationKind::Highlight {
        return Err(invalid("A highlight has a colour, and a bookmark has none."));
    }
    let note = change.note.as_deref().map(note_of).transpose()?;
    db::query(
        "UPDATE annotations SET colour = COALESCE(?, colour), note = COALESCE(?, note), updated_at = ?
         WHERE id = ? AND user_id = ?",
    )
    .bind(change.colour)
    .bind(note)
    .bind(now_ms())
    .bind(id)
    .bind(&viewer.user_id)
    .execute(&db.write)
    .await?;
    one(db, viewer, edition_id, id).await
}

pub async fn remove(db: &Db, viewer: &Viewer, edition_id: &str, id: &str) -> Result<()> {
    one(db, viewer, edition_id, id).await?;
    db::query("DELETE FROM annotations WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&viewer.user_id)
        .execute(&db.write)
        .await?;
    Ok(())
}

/// Words from a book or its file names, made to stay words: a hostile book must not be able
/// to put a picture, a link or markup into the exported file.
fn literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for (i, c) in flat.chars().enumerate() {
        if "\\`*_[]<>#|~&!(){}:@.".contains(c) || (i == 0 && "-+=".contains(c)) {
            // A backslash before any ASCII punctuation means the character itself. It also
            // stops addresses and e-mail addresses from being turned into links.
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The list as a Markdown document. Notes are the person's own writing and are left as typed.
pub fn markdown(title: &str, annotations: &[Annotation]) -> String {
    let mut out = format!("# {}\n", literal(title));
    for a in annotations {
        let what = match a.kind {
            AnnotationKind::Highlight => "Highlight",
            AnnotationKind::Bookmark => "Bookmark",
        };
        let place = match (&a.page, &a.anchor) {
            (Some(page), _) => format!("page {page}"),
            (None, Some(anchor)) if !anchor.heading.is_empty() => literal(&anchor.heading),
            (None, Some(anchor)) => format!("section {}", anchor.chapter + 1),
            (None, None) => String::new(),
        };
        let _ = write!(out, "\n## {what}, {place}\n");
        if let Some(anchor) = a.anchor.as_ref().filter(|anchor| !anchor.quote.trim().is_empty()) {
            let _ = write!(out, "\n> {}\n", literal(&anchor.quote));
        }
        if !a.note.is_empty() {
            let _ = write!(out, "\n{}\n", a.note);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::literal;

    #[test]
    fn words_from_a_book_stay_words() {
        assert_eq!(literal("![x](http://a.invalid/p)"), "\\!\\[x\\]\\(http\\://a\\.invalid/p\\)");
        assert_eq!(literal("<img src=x>\n# no"), "\\<img src=x\\> \\# no");
        assert_eq!(literal("- not a list"), "\\- not a list");
    }
}
