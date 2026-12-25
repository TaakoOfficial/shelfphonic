//! Books people ask for that the server doesn't have. A person sees and withdraws their own;
//! administrators see all of them and answer. See docs/decisions/0022-book-requests.md.
//!
//! Every signed-in person may ask, because a request only stores a few lines of text. What
//! one person can store is bounded: the number open at once, and the length of each field.
//! Answered ones accumulate no faster than administrators answer.

use crate::db;
use crate::db::QueryBuilder;
use serde::{Deserialize, Serialize};
use shelfphonic_media::text::clean;
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, EditionKind, WorkQuery};
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

/// Requests one person can have waiting for an answer.
pub const MAX_OPEN: i64 = 20;
/// Characters in a title or an author.
const MAX_NAME: usize = 200;
const MAX_NOTE: usize = 1000;
const MAX_REASON: usize = 500;
const PAGE: i64 = 50;
/// Books offered at once to link to a request.
const SUGGESTIONS: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum RequestState {
    Open,
    Declined,
    Fulfilled,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RequestedBook {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BookRequest {
    pub id: String,
    pub title: String,
    pub author: String,
    pub kind: EditionKind,
    pub note: Option<String>,
    pub state: RequestState,
    /// Why it was declined.
    pub reason: Option<String>,
    /// The book that answered it, if one was linked and you can see it.
    pub book: Option<RequestedBook>,
    /// Whether you asked for it.
    pub mine: bool,
    /// Your own request has an answer you haven't been shown yet.
    pub unread: bool,
    /// Who asked. Only administrators are told.
    pub requested_by: Option<String>,
    pub created_at: i64,
    pub closed_at: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RequestPage {
    pub items: Vec<BookRequest>,
    pub has_more: bool,
}

/// A book that could answer a request.
#[derive(Debug, Serialize, ToSchema)]
pub struct RequestCandidate {
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
}

pub struct NewRequest {
    pub title: String,
    pub author: String,
    pub kind: EditionKind,
    pub note: Option<String>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    user_id: String,
    username: String,
    title: String,
    author: String,
    kind: EditionKind,
    note: Option<String>,
    state: RequestState,
    reason: Option<String>,
    work_id: Option<String>,
    work_title: Option<String>,
    seen_at: Option<i64>,
    created_at: i64,
    closed_at: Option<i64>,
}

fn not_found() -> AppError {
    AppError::not_found("request_not_found", "That request does not exist.")
}

fn already_answered() -> AppError {
    AppError::conflict("request_closed", "That request has already been answered. Reload the page.")
}

fn name(raw: &str, what: &str) -> Result<String> {
    clean(raw).filter(|text| text.chars().count() <= MAX_NAME).ok_or_else(|| {
        AppError::invalid("invalid_request_text", format!("Give the {what}, in up to {MAX_NAME} characters."))
    })
}

/// Text that may run over several lines. None when there is nothing in it.
fn passage(raw: &str, max: usize, what: &str) -> Result<Option<String>> {
    let text: String = raw.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    let text = text.trim();
    if text.chars().count() > max {
        return Err(AppError::invalid(
            "invalid_request_text",
            format!("Keep the {what} to {max} characters."),
        ));
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// The requests the viewer may see: their own, or everyone's for an administrator.
/// Those waiting come oldest first, those answered newest first.
async fn select(
    db: &Db,
    viewer: &Viewer,
    open: Option<bool>,
    id: Option<&str>,
    page: u32,
) -> Result<RequestPage> {
    // A linked book outside the viewer's libraries is not named.
    let mut query = QueryBuilder::new(
        "SELECT r.id, r.user_id, u.username, r.title, r.author, r.kind, r.note, r.state, r.reason,
                w.id AS work_id, w.title AS work_title, r.seen_at, r.created_at, r.closed_at
         FROM book_requests r JOIN users u ON u.id = r.user_id
         LEFT JOIN works w ON w.id = r.work_id",
    );
    catalog::push_scope(&mut query, viewer);
    query.push(" WHERE 1 = 1");
    if !viewer.is_admin() {
        query.push(" AND r.user_id = ").push_bind(viewer.user_id.clone());
    }
    if let Some(id) = id {
        query.push(" AND r.id = ").push_bind(id.to_owned());
    }
    match open {
        Some(true) => drop(query.push(" AND r.state = 'open' ORDER BY r.created_at, r.id")),
        Some(false) => drop(query.push(" AND r.state <> 'open' ORDER BY r.closed_at DESC, r.id")),
        None => {}
    }
    query.push(" LIMIT ").push_bind(PAGE + 1).push(" OFFSET ").push_bind(i64::from(page) * PAGE);
    let mut rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;
    let has_more = rows.len() as i64 > PAGE;
    rows.truncate(PAGE as usize);
    let items = rows
        .into_iter()
        .map(|row| BookRequest {
            mine: row.user_id == viewer.user_id,
            unread: row.user_id == viewer.user_id && row.state != RequestState::Open && row.seen_at.is_none(),
            requested_by: viewer.is_admin().then_some(row.username),
            book: row.work_id.zip(row.work_title).map(|(id, title)| RequestedBook { id, title }),
            id: row.id,
            title: row.title,
            author: row.author,
            kind: row.kind,
            note: row.note,
            state: row.state,
            reason: row.reason,
            created_at: row.created_at,
            closed_at: row.closed_at,
        })
        .collect();
    Ok(RequestPage { items, has_more })
}

pub async fn list(db: &Db, viewer: &Viewer, open: bool, page: u32) -> Result<RequestPage> {
    select(db, viewer, Some(open), None, page).await
}

async fn get(db: &Db, viewer: &Viewer, id: &str) -> Result<BookRequest> {
    select(db, viewer, None, Some(id), 0).await?.items.pop().ok_or_else(not_found)
}

/// How many requests are waiting for an answer.
pub async fn waiting(db: &Db) -> Result<i64> {
    Ok(db::query_scalar("SELECT COUNT(*) FROM book_requests WHERE state = 'open'")
        .fetch_one(&db.read)
        .await?)
}

/// How many of the viewer's own requests have an answer they haven't been shown.
pub async fn unread(db: &Db, viewer: &Viewer) -> Result<i64> {
    Ok(db::query_scalar(
        "SELECT COUNT(*) FROM book_requests WHERE user_id = ? AND state <> 'open' AND seen_at IS NULL",
    )
    .bind(&viewer.user_id)
    .fetch_one(&db.read)
    .await?)
}

/// Records that the viewer was shown these answers. Only those named, so that one that arrived
/// meanwhile stays news. Anyone else's are left as they are.
pub async fn seen(db: &Db, viewer: &Viewer, ids: &[String]) -> Result<()> {
    if ids.len() > PAGE as usize {
        return Err(AppError::invalid("too_many_requests_named", format!("Name up to {PAGE} requests.")));
    }
    if ids.is_empty() {
        return Ok(());
    }
    let mut query = QueryBuilder::new("UPDATE book_requests SET seen_at = ");
    query.push_bind(now_ms()).push(" WHERE state <> 'open' AND seen_at IS NULL AND user_id = ");
    query.push_bind(viewer.user_id.clone()).push(" AND id IN (");
    let mut list = query.separated(", ");
    for id in ids {
        list.push_bind(id.clone());
    }
    query.push(")");
    query.build().execute(&db.write).await?;
    Ok(())
}

pub async fn create(db: &Db, viewer: &Viewer, new: NewRequest) -> Result<BookRequest> {
    let title = name(&new.title, "title")?;
    let author = name(&new.author, "author")?;
    let note = passage(new.note.as_deref().unwrap_or_default(), MAX_NOTE, "note")?;
    let id = new_id();
    // Counted and inserted in one statement, so that requests sent at once cannot pass the bound.
    let added = db::query(
        "INSERT INTO book_requests (id, user_id, title, author, kind, note, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
         WHERE (SELECT COUNT(*) FROM book_requests WHERE user_id = ?2 AND state = 'open') < ?8",
    )
    .bind(&id)
    .bind(&viewer.user_id)
    .bind(title)
    .bind(author)
    .bind(new.kind)
    .bind(note)
    .bind(now_ms())
    .bind(MAX_OPEN)
    .execute(&db.write)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            AppError::conflict("already_requested", "You have already asked for that book.")
        }
        _ => error.into(),
    })?;
    if added.rows_affected() == 0 {
        return Err(AppError::conflict(
            "too_many_requests_open",
            format!("You have {MAX_OPEN} requests waiting. Withdraw one, or wait for an answer."),
        ));
    }
    get(db, viewer, &id).await
}

/// Withdraws one of the viewer's own requests, or clears an answered one. Nobody else's.
pub async fn remove(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    let gone = db::query("DELETE FROM book_requests WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&viewer.user_id)
        .execute(&db.write)
        .await?;
    if gone.rows_affected() == 0 { Err(not_found()) } else { Ok(()) }
}

/// Records an answer to a request that is still waiting.
async fn close(
    db: &Db,
    viewer: &Viewer,
    id: &str,
    state: RequestState,
    reason: Option<&str>,
    work_id: Option<&str>,
) -> Result<BookRequest> {
    let done = db::query(
        // Who answers their own request has seen the answer.
        "UPDATE book_requests SET state = ?2, reason = ?3, work_id = ?4, closed_at = ?5,
                seen_at = CASE WHEN user_id = ?6 THEN ?5 END
         WHERE id = ?1 AND state = 'open'",
    )
    .bind(id)
    .bind(state)
    .bind(reason)
    .bind(work_id)
    .bind(now_ms())
    .bind(&viewer.user_id)
    .execute(&db.write)
    .await?;
    if done.rows_affected() == 0 {
        // Either it was answered or it isn't there.
        get(db, viewer, id).await?;
        return Err(already_answered());
    }
    get(db, viewer, id).await
}

/// `viewer` is an administrator.
pub async fn decline(db: &Db, viewer: &Viewer, id: &str, reason: &str) -> Result<BookRequest> {
    let reason = passage(reason, MAX_REASON, "reason")?.ok_or_else(|| {
        AppError::invalid("invalid_request_text", "Say why, so that the person knows what to do.")
    })?;
    close(db, viewer, id, RequestState::Declined, Some(&reason), None).await
}

/// Who asked, and for which format.
async fn asked(db: &Db, id: &str) -> Result<(String, EditionKind)> {
    db::query_as("SELECT user_id, kind FROM book_requests WHERE id = ?")
        .bind(id)
        .fetch_optional(&db.read)
        .await?
        .ok_or_else(not_found)
}

/// Books that could answer a request: in the format asked for, and in a library the person
/// who asked can see. `requester` is that person, as they are now.
pub async fn candidates(
    db: &Db,
    requester: &Viewer,
    kind: EditionKind,
    words: &str,
) -> Result<Vec<RequestCandidate>> {
    if words.chars().count() > MAX_NAME {
        return Err(AppError::invalid("invalid_request_text", "Search for something shorter."));
    }
    let filter = WorkQuery {
        q: Some(words.to_owned()),
        kind: Some(kind),
        page_size: Some(SUGGESTIONS),
        ..WorkQuery::default()
    };
    // Only what names the book: the rest of a summary holds the requester's own places.
    Ok(catalog::list_works(&db.read, requester, &filter)
        .await?
        .items
        .into_iter()
        .map(|work| RequestCandidate {
            id: work.id,
            title: work.title,
            authors: work.authors.into_iter().map(|a| a.name).collect(),
        })
        .collect())
}

/// The person behind a request, and the format they asked for.
pub async fn requester(auth: &crate::auth::Auth, db: &Db, id: &str) -> Result<(Viewer, EditionKind)> {
    let (user_id, kind) = asked(db, id).await?;
    let person = auth.account(&user_id).await?.ok_or_else(not_found)?;
    Ok((person, kind))
}

/// Marks a request fulfilled, linking a book only if the person who asked can see it.
/// `viewer` is an administrator.
pub async fn fulfil(
    auth: &crate::auth::Auth,
    db: &Db,
    viewer: &Viewer,
    id: &str,
    work_id: Option<&str>,
) -> Result<BookRequest> {
    if let Some(work) = work_id {
        let (person, kind) = requester(auth, db, id).await?;
        let mut query =
            QueryBuilder::new("SELECT EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.kind = ");
        query.push_bind(kind).push(") FROM works w WHERE w.id = ").push_bind(work.to_owned());
        catalog::push_scope(&mut query, &person);
        let fits: Option<bool> = query.build_query_scalar().fetch_optional(&db.read).await?;
        match fits {
            None => {
                return Err(AppError::invalid(
                    "book_not_visible",
                    "The person who asked can't see that book. Choose one from a library they have.",
                ));
            }
            Some(false) => {
                return Err(AppError::invalid(
                    "wrong_format",
                    "That book has no edition in the format they asked for.",
                ));
            }
            Some(true) => {}
        }
    }
    close(db, viewer, id, RequestState::Fulfilled, None, work_id).await
}
