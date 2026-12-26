//! Looking up many books at once. A run is kept in the database, so it carries on after a
//! restart; one worker goes through it, and what it finds waits for a person unless they
//! asked for certain matches to be used. Only empty fields are ever filled without somebody
//! choosing otherwise, and fields edited by hand are never written at all.
//! See docs/decisions/0023-matching-many-books.md.

use crate::db;
use crate::db::QueryBuilder;
mod confidence;
mod worker;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::{Mutex, Notify};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::edit::{self, WorkPatch};
use crate::catalog::{self, Cover, WorkDetail};
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::metadata::{Match, Source};

pub use confidence::{Known, same_person, suggested_age, title_key};
pub use worker::work;

/// The most books one run takes. The sources ask not to be used for bulk copying.
pub const MOST_BOOKS: usize = 500;
const PAGE: i64 = 20;

#[derive(Default)]
pub struct Matching {
    wake: Notify,
    /// Held while details are written to books and while a run is stopped or replaced, so
    /// that nothing found is applied once stopping has been answered. Covers already
    /// accepted still arrive.
    applying: Mutex<()>,
}

impl Matching {
    pub fn wake(&self) {
        self.wake.notify_one();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum RunState {
    Looking,
    Done,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum ItemState {
    Waiting,
    Proposed,
    Unmatched,
    Applied,
    Skipped,
    Failed,
}

/// A part of a book's details that a match can supply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LookupField {
    Title,
    Subtitle,
    Authors,
    PublishedYear,
    Genres,
    Description,
    Cover,
}

impl LookupField {
    fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Subtitle => "subtitle",
            Self::Authors => "authors",
            Self::PublishedYear => "published_year",
            Self::Genres => "genres",
            Self::Description => "description",
            Self::Cover => "cover",
        }
    }
}

const EVERY_FIELD: [LookupField; 7] = [
    LookupField::Title,
    LookupField::Subtitle,
    LookupField::Authors,
    LookupField::PublishedYear,
    LookupField::Genres,
    LookupField::Description,
    LookupField::Cover,
];

#[derive(Serialize, Deserialize)]
struct Proposal {
    found: Match,
    description: Option<String>,
    /// How a plugin names the match whose cover it has. Open Library names covers by number,
    /// in `found`.
    #[serde(default)]
    cover_ref: Option<String>,
}

impl Proposal {
    fn has_cover(&self) -> bool {
        self.found.cover_id.is_some() || self.cover_ref.is_some()
    }
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct MatchCounts {
    pub total: i64,
    pub waiting: i64,
    /// Found, and waiting for somebody to look.
    pub proposed: i64,
    pub unmatched: i64,
    pub applied: i64,
    pub skipped: i64,
    pub failed: i64,
    /// Covers accepted and not fetched yet.
    pub covers_waiting: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MatchRun {
    /// Where this run looks books up: a built-in source's id, or a metadata plugin's.
    pub source: String,
    /// What the source is called. Absent for a plugin that has been removed.
    pub source_name: Option<String>,
    /// Whether the source is a plugin.
    pub plugin: bool,
    pub state: RunState,
    pub apply_confident: bool,
    /// Why nothing is being asked for the moment.
    pub note: Option<String>,
    pub created_at: i64,
    pub counts: MatchCounts,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MatchChange {
    pub field: LookupField,
    /// What the book says now. Absent when it says nothing.
    pub current: Option<String>,
    /// What the source says. Empty for a cover.
    pub found: String,
    /// Edited by hand, so never changed from here.
    pub edited: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MatchItem {
    pub work_id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub cover: Option<Cover>,
    pub state: ItemState,
    /// Met the strict rule: same title and authors, and no other result that also fits.
    pub confident: bool,
    pub note: Option<String>,
    /// The match's title and authors, to tell whether it is the same book.
    pub match_title: Option<String>,
    pub match_authors: Vec<String>,
    pub match_year: Option<i64>,
    /// The youngest age the source gives for the book. An administrator decides about it
    /// apart from the rest.
    pub match_age_rating: Option<i64>,
    /// Ask `/metadata/covers/{match_cover_id}` to see it.
    pub match_cover_id: Option<u64>,
    /// Where to see a cover a plugin has.
    pub match_cover_url: Option<String>,
    /// What differs, for a proposal.
    pub changes: Vec<MatchChange>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MatchItemPage {
    pub items: Vec<MatchItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

/// Which books of a run to list.
#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Show {
    /// Proposals that wait for a decision.
    #[default]
    Review,
    Applied,
    /// Nothing found, nothing to add, failed or skipped.
    Rest,
    Waiting,
}

impl Show {
    fn states(self) -> &'static str {
        match self {
            Self::Review => "('proposed')",
            Self::Applied => "('applied')",
            Self::Rest => "('unmatched', 'skipped', 'failed')",
            Self::Waiting => "('waiting')",
        }
    }
}

fn no_run() -> AppError {
    AppError::not_found("run_not_found", "There is no lookup of many books to act on.")
}

fn not_waiting() -> AppError {
    AppError::conflict("not_proposed", "That book is no longer waiting for a decision. Reload the page.")
}

/// The books of `library` that lack something a match could give, those never looked up
/// first. Fields edited by hand don't count, since nothing would be written to them.
async fn missing(db: &Db, viewer: &Viewer, library: &str) -> Result<Vec<String>> {
    let mut query = QueryBuilder::new(
        r#"SELECT w.id FROM works w LEFT JOIN match_tried t ON t.work_id = w.id
           WHERE EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.status = 'present')
             AND ((w.description IS NULL AND instr(w.locked_fields, '"description"') = 0)
               OR (w.cover_hash IS NULL AND instr(w.locked_fields, '"cover"') = 0)
               OR (w.published_year IS NULL AND instr(w.locked_fields, '"published_year"') = 0)
               OR (instr(w.locked_fields, '"genres"') = 0
                   AND NOT EXISTS (SELECT 1 FROM work_genres g WHERE g.work_id = w.id))
               OR (instr(w.locked_fields, '"authors"') = 0
                   AND NOT EXISTS (SELECT 1 FROM work_authors a WHERE a.work_id = w.id)))
             AND w.library_id = "#,
    );
    query.push_bind(library.to_owned());
    catalog::push_scope(&mut query, viewer);
    query.push(" ORDER BY t.at IS NOT NULL, t.at, w.sort_title, w.id LIMIT ").push_bind(MOST_BOOKS as i64);
    Ok(query.build_query_scalar().fetch_all(&db.read).await?)
}

/// Those of `ids` that the viewer may see, in the order given.
async fn visible(db: &Db, viewer: &Viewer, ids: &[String]) -> Result<Vec<String>> {
    let mut query = QueryBuilder::new("SELECT w.id FROM json_each(");
    query.push_bind(serde_json::to_string(ids).map_err(AppError::internal)?);
    query.push(") j JOIN works w ON w.id = j.value WHERE 1 = 1");
    catalog::push_scope(&mut query, viewer);
    query.push(" GROUP BY w.id ORDER BY MIN(j.key)");
    Ok(query.build_query_scalar().fetch_all(&db.read).await?)
}

pub enum Books {
    These(Vec<String>),
    /// A library's books that lack details.
    Missing(String),
}

/// Starts a run in place of the person's last one, which must have nothing left to do.
pub async fn start(
    db: &Db,
    matching: &Matching,
    viewer: &Viewer,
    books: Books,
    apply_confident: bool,
    source: &str,
) -> Result<()> {
    let books = match books {
        Books::These(ids) => {
            if ids.is_empty() || ids.len() > MOST_BOOKS {
                return Err(AppError::invalid("invalid_books", "Choose between 1 and 500 books."));
            }
            visible(db, viewer, &ids).await?
        }
        Books::Missing(library) => missing(db, viewer, &library).await?,
    };
    if books.is_empty() {
        return Err(AppError::invalid("no_books", "There are no books there to look up."));
    }
    let _applying = matching.applying.lock().await;
    let mut tx = db.write.begin().await?;
    let unfinished: bool = db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM match_runs r WHERE r.user_id = ? AND (r.state = 'looking'
           OR EXISTS (SELECT 1 FROM match_items i WHERE i.run_id = r.id
                      AND (i.state = 'proposed' OR i.cover_id IS NOT NULL))))",
    )
    .bind(&viewer.user_id)
    .fetch_one(&mut *tx)
    .await?;
    if unfinished {
        return Err(AppError::conflict(
            "run_unfinished",
            "Your last lookup still has books to go through. Finish or discard it first.",
        ));
    }
    db::query("DELETE FROM match_runs WHERE user_id = ?").bind(&viewer.user_id).execute(&mut *tx).await?;
    let run = new_id();
    db::query(
        "INSERT INTO match_runs (id, user_id, state, apply_confident, created_at, source)
         VALUES (?, ?, 'looking', ?, ?, ?)",
    )
    .bind(&run)
    .bind(&viewer.user_id)
    .bind(apply_confident)
    .bind(now_ms())
    .bind(source)
    .execute(&mut *tx)
    .await?;
    db::query(
        "INSERT INTO match_items (run_id, work_id, position)
         SELECT ?1, j.value, j.key FROM json_each(?2) j WHERE j.value IN (SELECT id FROM works)",
    )
    .bind(&run)
    .bind(serde_json::to_string(&books).map_err(AppError::internal)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    matching.wake();
    Ok(())
}

/// Where the person's run looks, or Open Library when they have none.
pub async fn source_of(db: &Db, viewer: &Viewer) -> Result<String> {
    let source: Option<String> = db::query_scalar("SELECT source FROM match_runs WHERE user_id = ?")
        .bind(&viewer.user_id)
        .fetch_optional(&db.read)
        .await?;
    Ok(source.unwrap_or_else(|| Source::default().id().to_owned()))
}

/// The person's run, if they have one.
pub async fn current(db: &Db, viewer: &Viewer) -> Result<Option<MatchRun>> {
    #[derive(FromRow)]
    struct Row {
        id: String,
        source: String,
        state: RunState,
        apply_confident: bool,
        note: Option<String>,
        created_at: i64,
        plugin_manifest: Option<String>,
    }
    let row: Option<Row> = db::query_as(
        "SELECT r.id, r.state, r.apply_confident, r.note, r.created_at, r.source,
                p.manifest AS plugin_manifest
         FROM match_runs r LEFT JOIN plugins p ON p.id = r.source WHERE r.user_id = ?",
    )
    .bind(&viewer.user_id)
    .fetch_optional(&db.read)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let tally: Vec<(ItemState, i64, i64)> = db::query_as(
        "SELECT state, COUNT(*), COUNT(cover_id) FROM match_items WHERE run_id = ? GROUP BY state",
    )
    .bind(&row.id)
    .fetch_all(&db.read)
    .await?;
    let mut counts = MatchCounts::default();
    for (state, number, covers) in tally {
        counts.total += number;
        counts.covers_waiting += covers;
        *match state {
            ItemState::Waiting => &mut counts.waiting,
            ItemState::Proposed => &mut counts.proposed,
            ItemState::Unmatched => &mut counts.unmatched,
            ItemState::Applied => &mut counts.applied,
            ItemState::Skipped => &mut counts.skipped,
            ItemState::Failed => &mut counts.failed,
        } += number;
    }
    let built_in = Source::from_id(&row.source);
    let source_name = match built_in {
        Some(source) => Some(source.name().to_owned()),
        // The plugin's name is inside its description.
        None => row.plugin_manifest.and_then(|manifest| {
            let manifest: serde_json::Value = serde_json::from_str(&manifest).ok()?;
            manifest.get("name")?.as_str().map(str::to_owned)
        }),
    };
    Ok(Some(MatchRun {
        plugin: built_in.is_none(),
        source_name,
        source: row.source,
        state: row.state,
        apply_confident: row.apply_confident,
        note: row.note,
        created_at: row.created_at,
        counts,
    }))
}

fn joined<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join("; ")
}

/// How a proposal differs from the book as it is now.
fn changes(work: &WorkDetail, proposal: &Proposal) -> Vec<MatchChange> {
    let found = &proposal.found;
    let summary = &work.summary;
    EVERY_FIELD
        .into_iter()
        .filter_map(|field| {
            let (current, found) = match field {
                LookupField::Title => (Some(summary.title.clone()), Some(found.title.clone())),
                LookupField::Subtitle => (summary.subtitle.clone(), found.subtitle.clone()),
                LookupField::Authors => (
                    Some(joined(summary.authors.iter().map(|a| a.name.as_str()))),
                    Some(joined(found.authors.iter().map(String::as_str))),
                ),
                LookupField::PublishedYear => (
                    summary.published_year.map(|y| y.to_string()),
                    found.published_year.map(|y| y.to_string()),
                ),
                LookupField::Genres => (
                    Some(joined(work.genres.iter().map(|g| g.name.as_str()))),
                    Some(joined(found.genres.iter().map(String::as_str))),
                ),
                LookupField::Description => (work.description.clone(), proposal.description.clone()),
                LookupField::Cover => (
                    summary.cover.as_ref().map(|_| "A cover".to_owned()),
                    proposal.has_cover().then(String::new),
                ),
            };
            let current = current.filter(|c| !c.is_empty());
            let found = found.filter(|f| field == LookupField::Cover || !f.is_empty())?;
            let same =
                current.as_deref().is_some_and(|c| c.trim().to_lowercase() == found.trim().to_lowercase());
            let edited = work.locked_fields.iter().any(|l| l == field.name());
            (!same).then_some(MatchChange { field, current, found, edited })
        })
        .collect()
}

/// What can be filled in without replacing anything. `source` is the run's.
fn gaps(work: &WorkDetail, proposal: &Proposal, source: &str) -> Vec<LookupField> {
    // A library catalogue's year is that of an edition, not of the first one.
    let first = !matches!(Source::from_id(source), Some(Source::Dnb | Source::Loc));
    changes(work, proposal)
        .iter()
        .filter(|c| c.current.is_none() && !c.edited && (first || c.field != LookupField::PublishedYear))
        .map(|c| c.field)
        .collect()
}

fn patch(proposal: &Proposal, fields: &[LookupField]) -> WorkPatch {
    let found = &proposal.found;
    let wanted = |field| fields.contains(&field);
    let filled = |list: &Vec<String>| (!list.is_empty()).then(|| list.clone());
    WorkPatch {
        title: wanted(LookupField::Title).then(|| found.title.clone()),
        subtitle: found.subtitle.clone().filter(|_| wanted(LookupField::Subtitle)).map(Some),
        description: proposal.description.clone().filter(|_| wanted(LookupField::Description)).map(Some),
        published_year: found.published_year.filter(|_| wanted(LookupField::PublishedYear)).map(Some),
        authors: wanted(LookupField::Authors).then(|| filled(&found.authors)).flatten(),
        genres: wanted(LookupField::Genres).then(|| filled(&found.genres)).flatten(),
        ..WorkPatch::default()
    }
}

/// Writes the chosen fields to a book and queues its cover. The caller holds `applying`.
async fn apply(
    db: &Db,
    viewer: &Viewer,
    run: &str,
    work_id: &str,
    proposal: &Proposal,
    fields: &[LookupField],
    only_gaps: bool,
) -> Result<()> {
    edit::fill_work(db, viewer, work_id, patch(proposal, fields), only_gaps).await?;
    let wanted = fields.contains(&LookupField::Cover);
    let cover_ref = proposal.cover_ref.as_deref().filter(|_| wanted);
    // A cover waits while cover_id is set; for a plugin's it is 0 and cover_ref names it.
    let cover = proposal
        .found
        .cover_id
        .filter(|_| wanted)
        .and_then(|id| i64::try_from(id).ok())
        .or(cover_ref.map(|_| 0));
    db::query(
        "UPDATE match_items SET state = 'applied', note = NULL, cover_id = ?, cover_replace = ?,
                cover_ref = ?
         WHERE run_id = ? AND work_id = ?",
    )
    .bind(cover)
    .bind(!only_gaps)
    .bind(cover_ref)
    .bind(run)
    .bind(work_id)
    .execute(&db.write)
    .await?;
    Ok(())
}

async fn run_of(db: &Db, viewer: &Viewer) -> Result<String> {
    db::query_scalar("SELECT id FROM match_runs WHERE user_id = ?")
        .bind(&viewer.user_id)
        .fetch_optional(&db.read)
        .await?
        .ok_or_else(no_run)
}

async fn proposal_of(db: &Db, run: &str, work_id: &str) -> Result<Proposal> {
    let stored: Option<String> = db::query_scalar(
        "SELECT proposal FROM match_items WHERE run_id = ? AND work_id = ? AND state = 'proposed'",
    )
    .bind(run)
    .bind(work_id)
    .fetch_optional(&db.write)
    .await?;
    serde_json::from_str(&stored.ok_or_else(not_waiting)?).map_err(AppError::internal)
}

/// Takes the chosen fields of one proposal, replacing what is there if the person chose to.
pub async fn accept(
    db: &Db,
    matching: &Matching,
    viewer: &Viewer,
    work_id: &str,
    fields: &[LookupField],
) -> Result<()> {
    let _applying = matching.applying.lock().await;
    let run = run_of(db, viewer).await?;
    let proposal = proposal_of(db, &run, work_id).await?;
    apply(db, viewer, &run, work_id, &proposal, fields, false).await?;
    matching.wake();
    Ok(())
}

/// Takes several proposals at once, filling only what is empty. Returns how many were taken.
pub async fn accept_many(db: &Db, matching: &Matching, viewer: &Viewer, work_ids: &[String]) -> Result<u64> {
    if work_ids.is_empty() || work_ids.len() > MOST_BOOKS {
        return Err(AppError::invalid("invalid_books", "Choose between 1 and 500 books."));
    }
    let _applying = matching.applying.lock().await;
    let run = run_of(db, viewer).await?;
    let source = source_of(db, viewer).await?;
    let mut taken = 0;
    for work_id in visible(db, viewer, work_ids).await? {
        // One decided elsewhere in the meantime is left as it is.
        let Ok(proposal) = proposal_of(db, &run, &work_id).await else { continue };
        // Deleted or moved out of sight since the list was made.
        let Ok(work) = catalog::get_work(&db.read, viewer, &work_id).await else { continue };
        let fields = gaps(&work, &proposal, &source);
        apply(db, viewer, &run, &work_id, &proposal, &fields, true).await?;
        taken += 1;
    }
    matching.wake();
    Ok(taken)
}

pub async fn skip(db: &Db, viewer: &Viewer, work_id: &str) -> Result<()> {
    let run = run_of(db, viewer).await?;
    let done = db::query(
        "UPDATE match_items SET state = 'skipped' WHERE run_id = ? AND work_id = ? AND state = 'proposed'",
    )
    .bind(run)
    .bind(work_id)
    .execute(&db.write)
    .await?;
    if done.rows_affected() == 0 {
        return Err(not_waiting());
    }
    Ok(())
}

/// Stops looking. What was already found can still be reviewed.
pub async fn cancel(db: &Db, matching: &Matching, viewer: &Viewer) -> Result<()> {
    let _applying = matching.applying.lock().await;
    let run = run_of(db, viewer).await?;
    db::query("UPDATE match_runs SET state = 'cancelled', note = NULL WHERE id = ? AND state = 'looking'")
        .bind(run)
        .execute(&db.write)
        .await?;
    Ok(())
}

/// Forgets the run and everything it proposed. Books keep what was applied.
pub async fn discard(db: &Db, matching: &Matching, viewer: &Viewer) -> Result<()> {
    let _applying = matching.applying.lock().await;
    db::query("DELETE FROM match_runs WHERE user_id = ?").bind(&viewer.user_id).execute(&db.write).await?;
    Ok(())
}

pub async fn items(db: &Db, viewer: &Viewer, show: Show, page: i64) -> Result<MatchItemPage> {
    #[derive(FromRow)]
    struct Row {
        work_id: String,
        state: ItemState,
        confident: bool,
        note: Option<String>,
        proposal: Option<String>,
    }
    let run = run_of(db, viewer).await?;
    let source = source_of(db, viewer).await?;
    let page = page.clamp(1, 10_000);
    let filter = |query: &mut QueryBuilder| {
        query.push(" FROM match_items i JOIN works w ON w.id = i.work_id WHERE i.run_id = ");
        query.push_bind(run.clone()).push(" AND i.state IN ").push(show.states());
        catalog::push_scope(query, viewer);
    };
    let mut query = QueryBuilder::new("SELECT COUNT(*)");
    filter(&mut query);
    let total: i64 = query.build_query_scalar().fetch_one(&db.read).await?;
    let mut query = QueryBuilder::new("SELECT i.work_id, i.state, i.confident, i.note, i.proposal");
    filter(&mut query);
    query.push(" ORDER BY i.position LIMIT ").push_bind(PAGE).push(" OFFSET ").push_bind((page - 1) * PAGE);
    let rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        // Deleted or moved out of sight since the list was read.
        let Ok(work) = catalog::get_work(&db.read, viewer, &row.work_id).await else { continue };
        let proposal = row.proposal.as_deref().and_then(|p| serde_json::from_str::<Proposal>(p).ok());
        let changes = match &proposal {
            Some(proposal) if row.state == ItemState::Proposed => changes(&work, proposal),
            _ => vec![],
        };
        let match_cover_url = proposal.as_ref().and_then(|p| p.cover_ref.as_deref()).map(|id| {
            let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
            format!("/api/v1/metadata/plugins/{source}/cover?match_id={id}")
        });
        let found = proposal.map(|p| p.found);
        items.push(MatchItem {
            match_cover_url,
            work_id: row.work_id,
            state: row.state,
            confident: row.confident,
            note: row.note,
            changes,
            match_title: found.as_ref().map(|f| f.title.clone()),
            match_authors: found.as_ref().map(|f| f.authors.clone()).unwrap_or_default(),
            match_year: found.as_ref().and_then(|f| f.published_year),
            match_age_rating: found.as_ref().and_then(|f| f.age_rating),
            match_cover_id: found.as_ref().and_then(|f| f.cover_id),
            authors: work.summary.authors.into_iter().map(|a| a.name).collect(),
            title: work.summary.title,
            cover: work.summary.cover,
        });
    }
    Ok(MatchItemPage { items, total, page, page_size: PAGE })
}
