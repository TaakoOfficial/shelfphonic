//! Highlights, notes and bookmarks in ebooks and comics. Private to whoever made them, and
//! out of reach once they lose access to the library. See docs/decisions/0034-annotations.md.

use crate::db;
use crate::db::QueryBuilder;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::api::BookFormat;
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
/// A note joined from what two devices wrote may be longer than one typed, but not without end.
const MAX_JOINED: usize = 4 * MAX_NOTE;
/// Between the two, where both are kept.
const JOIN: &str = "\n\n---\n\n";
/// How long a removal is remembered, against a request that arrives late.
const REMEMBERED_MS: i64 = 400 * 24 * 60 * 60 * 1000;
/// How many are given at once in the list of everything.
const MOST_SHOWN: usize = 200;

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

/// A place in words: running text (EPUB, FB2, MOBI, AZW3), or the text of one page of a PDF,
/// where `chapter` is the page counted from zero and `chapter_path` is empty.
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
    /// Chosen by the client, so that sending it again makes no second one. 16 to 64 letters,
    /// digits and hyphens. Refused with `annotation_removed` if it was removed meanwhile.
    pub id: Option<String>,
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
    /// The note that `note` was written over, for a change made without a connection. If the
    /// note has been changed meanwhile, both are kept.
    pub base_note: Option<String>,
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
        // A highlight in a PDF has words and a page, and no chapter of its own.
        let chapter = r.chapter.or_else(|| r.quote.as_ref().and(r.page).map(|page| page - 1));
        let anchor = chapter.map(|chapter| Anchor {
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

fn not_found() -> AppError {
    AppError::not_found("annotation_not_found", "There is no such note.")
}

async fn one(db: &Db, viewer: &Viewer, edition_id: &str, id: &str) -> Result<Annotation> {
    let mut query = query(viewer, edition_id);
    query.push(" AND a.id = ").push_bind(id.to_owned());
    let row: Option<Row> = query.build_query_as().fetch_optional(&db.read).await?;
    row.map(Annotation::from).ok_or_else(not_found)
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

/// Keeps a new annotation. In a PDF a passage is highlighted or a page bookmarked, in a comic
/// only a page. Bookmarking a page a second time gives back the bookmark already there, and
/// sending a new annotation again, by its id, gives back the one made.
pub async fn add(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    format: BookFormat,
    new: NewAnnotation,
) -> Result<Annotation> {
    let note = note_of(&new.note)?;
    if (new.kind == AnnotationKind::Highlight) != new.colour.is_some() {
        return Err(invalid("A highlight has a colour, and a bookmark has none."));
    }
    let refused = || invalid("That kind of mark can't be made in this book.");
    match (format, new.page, &new.anchor) {
        (BookFormat::Pdf | BookFormat::Comic, Some(page), None)
            if page >= 1 && new.kind == AnnotationKind::Bookmark => {}
        (BookFormat::Pdf, Some(page), Some(anchor))
            if page >= 1
                && new.kind == AnnotationKind::Highlight
                && anchor.chapter == page - 1
                && anchor.chapter_path.is_empty() =>
        {
            check_anchor(anchor, new.kind)?
        }
        (BookFormat::Epub, None, Some(anchor)) => check_anchor(anchor, new.kind)?,
        _ => return Err(refused()),
    }
    let odd = |id: &String| {
        !(16..=64).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if new.id.as_ref().is_some_and(odd) {
        return Err(invalid("That is not an id for a mark."));
    }

    let given = new.id.is_some();
    let id = new.id.unwrap_or_else(new_id);
    let now = now_ms();
    let mut tx = db.write.begin().await?;
    if given {
        let removed: Option<i64> =
            db::query_scalar("SELECT removed_at FROM annotation_removals WHERE user_id = ? AND id = ?")
                .bind(&viewer.user_id)
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await?;
        if removed.is_some() {
            return Err(AppError::conflict("annotation_removed", "This was removed meanwhile."));
        }
        let there: Option<String> = db::query_scalar("SELECT user_id FROM annotations WHERE id = ?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some(owner) = there {
            tx.rollback().await?;
            if owner != viewer.user_id {
                return Err(invalid("That is not an id for a mark."));
            }
            return one(db, viewer, edition_id, &id).await;
        }
    }
    // The page of a bookmark is held once; a passage may share its page with others.
    if let (Some(page), AnnotationKind::Bookmark) = (new.page, new.kind) {
        let there: Option<(String, String)> = db::query_as(
            "SELECT id, note FROM annotations
             WHERE user_id = ? AND edition_id = ? AND page = ? AND kind = 'bookmark'",
        )
        .bind(&viewer.user_id)
        .bind(edition_id)
        .bind(page)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((there, kept)) = there {
            // A note written on another device for the same page is not thrown away.
            let both = join(&kept, &note)?;
            if given && both != kept {
                db::query("UPDATE annotations SET note = ?, updated_at = ? WHERE id = ?")
                    .bind(both)
                    .bind(now)
                    .bind(&there)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            } else {
                tx.rollback().await?;
            }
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
    // On a PDF page the page says where, and no chapter is kept.
    let chapter = anchor.filter(|_| new.page.is_none());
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
    .bind(chapter.map(|a| a.chapter))
    .bind(chapter.map(|a| a.chapter_path.as_str()))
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

/// Both notes, when two devices wrote different ones. Sending the same one again adds nothing.
fn join(kept: &str, other: &str) -> Result<String> {
    if other.is_empty() || kept.split(JOIN).any(|part| part == other) || kept == other {
        return Ok(kept.to_owned());
    }
    if kept.is_empty() {
        return Ok(other.to_owned());
    }
    let both = format!("{kept}{JOIN}{other}");
    if both.chars().count() > MAX_JOINED {
        return Err(AppError::conflict(
            "note_conflict",
            "This note was changed on another device too, and both together are too long to keep.",
        ));
    }
    Ok(both)
}

pub async fn change(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    id: &str,
    change: AnnotationChange,
) -> Result<Annotation> {
    let note = change.note.as_deref().map(note_of).transpose()?;
    let base = change.base_note.as_deref().map(str::trim);
    loop {
        let current = one(db, viewer, edition_id, id).await?;
        if change.colour.is_some() && current.kind != AnnotationKind::Highlight {
            return Err(invalid("A highlight has a colour, and a bookmark has none."));
        }
        let note = match (&note, base) {
            // Nothing was written here, so whatever is there now stays.
            (Some(note), Some(base)) if note == base => None,
            (Some(note), Some(base)) if current.note != base => Some(join(&current.note, note)?),
            _ => note.clone(),
        };
        // Only over what was just read, so that two changes at once can't lose one. The time
        // always moves on, so that it tells versions apart.
        let done = db::query(
            "UPDATE annotations SET colour = COALESCE(?, colour), note = COALESCE(?, note), updated_at = ?
             WHERE id = ? AND user_id = ? AND updated_at = ?",
        )
        .bind(change.colour)
        .bind(note)
        .bind(now_ms().max(current.updated_at + 1))
        .bind(id)
        .bind(&viewer.user_id)
        .bind(current.updated_at)
        .execute(&db.write)
        .await?;
        if done.rows_affected() == 1 {
            return one(db, viewer, edition_id, id).await;
        }
    }
}

/// Removes an annotation. With `seen`, only if it is still as it was then. The removal is
/// remembered, even of one that isn't there, so that a late request to make it does nothing.
/// The caller has checked that the viewer may see the edition.
pub async fn remove(db: &Db, viewer: &Viewer, edition_id: &str, id: &str, seen: Option<i64>) -> Result<()> {
    let current = match one(db, viewer, edition_id, id).await {
        Ok(current) => Some(current),
        Err(error) if error.code() == "annotation_not_found" => None,
        Err(error) => return Err(error),
    };
    let now = now_ms();
    let mut tx = db.write.begin().await?;
    let owner: Option<String> = db::query_scalar("SELECT user_id FROM annotations WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    // Another edition's, or another person's, is neither removed nor remembered.
    if current.is_none() && owner.is_some() {
        return Err(not_found());
    }
    db::query("DELETE FROM annotation_removals WHERE user_id = ? AND removed_at < ?")
        .bind(&viewer.user_id)
        .bind(now - REMEMBERED_MS)
        .execute(&mut *tx)
        .await?;
    if id.len() <= 64 {
        db::query(
            "INSERT INTO annotation_removals (user_id, id, removed_at) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(&viewer.user_id)
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    // The version is part of the deletion, so that a change can't slip in between.
    let done = db::query(
        "DELETE FROM annotations WHERE id = ? AND user_id = ? AND updated_at = COALESCE(?, updated_at)",
    )
    .bind(id)
    .bind(&viewer.user_id)
    .bind(seen)
    .execute(&mut *tx)
    .await?;
    if current.is_some() && seen.is_some() && done.rows_affected() == 0 {
        // Dropping the transaction forgets the removal too.
        return Err(AppError::conflict(
            "annotation_changed",
            "It was changed on another device, so it was not removed.",
        ));
    }
    tx.commit().await?;
    match current {
        Some(_) => Ok(()),
        None => Err(not_found()),
    }
}

/// What to look for in the list of everything.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    Highlights,
    /// Highlights and bookmarks with a note.
    Notes,
    Bookmarks,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FoundAnnotation {
    pub annotation: Annotation,
    pub work_id: String,
    pub title: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AnnotationPage {
    /// Newest first.
    pub items: Vec<FoundAnnotation>,
    /// How many match, on every page together.
    #[schema(minimum = 0)]
    pub total: usize,
}

#[derive(FromRow)]
struct FoundRow {
    work_id: String,
    title: String,
    #[sqlx(flatten)]
    row: Row,
}

/// The viewer's highlights, notes and bookmarks in every book they may still see. Words are
/// matched here rather than by the database, so that case is ignored the same way on both.
pub async fn everything(
    db: &Db,
    viewer: &Viewer,
    words: &str,
    show: Option<Show>,
    colour: Option<Colour>,
    offset: usize,
    limit: usize,
) -> Result<AnnotationPage> {
    let mut query = QueryBuilder::new(
        "SELECT w.id AS work_id, w.title, a.id, a.edition_id, a.kind, a.page, a.chapter, a.chapter_path,
                a.start_offset, a.end_offset, a.quote, a.prefix, a.suffix, a.heading, a.colour, a.note,
                a.created_at, a.updated_at
         FROM annotations a JOIN editions e ON e.id = a.edition_id JOIN works w ON w.id = e.work_id
         WHERE a.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    catalog::push_scope(&mut query, viewer);
    query.push(" ORDER BY a.created_at DESC, a.id");
    let rows: Vec<FoundRow> = query.build_query_as().fetch_all(&db.read).await?;

    let wanted: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let matches = |found: &FoundRow| {
        let row = &found.row;
        let shown = match show {
            Some(Show::Highlights) => row.kind == AnnotationKind::Highlight,
            Some(Show::Notes) => !row.note.is_empty(),
            Some(Show::Bookmarks) => row.kind == AnnotationKind::Bookmark,
            None => true,
        };
        if !shown || colour.is_some_and(|c| row.colour != Some(c)) {
            return false;
        }
        if wanted.is_empty() {
            return true;
        }
        let quote = row.quote.as_deref().unwrap_or_default();
        let text = format!("{}\n{}\n{}", found.title, quote, row.note).to_lowercase();
        wanted.iter().all(|word| text.contains(word))
    };
    let mut total = 0;
    let mut items = Vec::new();
    for found in rows.into_iter().filter(matches) {
        if total >= offset && items.len() < limit.min(MOST_SHOWN) {
            let FoundRow { work_id, title, row } = found;
            items.push(FoundAnnotation { annotation: row.into(), work_id, title });
        }
        total += 1;
    }
    Ok(AnnotationPage { items, total })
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
