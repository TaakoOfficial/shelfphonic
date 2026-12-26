use axum::extract::State;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::metadata::{SourceSetting, require_lookup, source_settings};
use super::works::require_editor;
use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::error::{AppError, ErrorBody, Result};
use crate::matching::{self, Books, LookupField, MatchItemPage, MatchRun, Show};
use crate::metadata::Source;

/// Give `work_ids` or `missing_in`, not both.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchStart {
    /// The books to look up, at most 500.
    work_ids: Option<Vec<String>>,
    /// A library whose books that lack details are looked up, at most 500 at a time.
    missing_in: Option<String>,
    /// Fill the empty fields of books whose match is certain, without asking.
    #[serde(default)]
    apply_confident: bool,
    /// Where to look: `openlibrary`, `dnb`, `loc` or a metadata plugin's id. Open Library if
    /// not said. A plugin's matches are never applied without a person looking.
    source: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MatchStatus {
    /// Whether your run's source is turned on, or without a run, any built-in source. A run
    /// that asks a plugin needs none.
    enabled: bool,
    /// The built-in sources, and which are on.
    sources: Vec<SourceSetting>,
    /// Your lookup of many books, if you have one.
    run: Option<MatchRun>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct MatchItems {
    #[serde(default)]
    #[param(inline)]
    show: Show,
    /// From 1.
    page: Option<i64>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchAccept {
    /// What to take. Fields edited by hand are left alone whatever is asked.
    fields: Vec<LookupField>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchAcceptMany {
    work_ids: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct MatchAccepted {
    accepted: u64,
}

/// Taking what was found needs the built-in source it came from to be on. A plugin's needs
/// only somebody who may edit.
async fn require_source(app: &Shared, viewer: &Viewer) -> Result<()> {
    require_editor(viewer)?;
    match Source::from_id(&matching::source_of(&app.db, viewer).await?) {
        Some(source) => require_lookup(app, viewer, source).await,
        None => Ok(()),
    }
}

async fn status_of(app: &Shared, viewer: &Viewer) -> Result<Private<MatchStatus>> {
    let sources = source_settings(app).await?;
    let run = matching::current(&app.db, viewer).await?;
    let enabled = sources.iter().any(|s| s.enabled && run.as_ref().is_none_or(|r| r.source == s.id.id()));
    Ok(Private(MatchStatus { enabled, sources, run }))
}

/// How your lookup of many books is going
#[utoipa::path(get, path = "/matching", tag = "matching",
    responses((status = 200, body = MatchStatus), (status = 403, body = ErrorBody)))]
pub async fn status(State(app): State<Shared>, viewer: Viewer) -> Result<Private<MatchStatus>> {
    require_editor(&viewer)?;
    status_of(&app, &viewer).await
}

/// Look up many books. Their titles and first authors are sent to the chosen source.
#[utoipa::path(post, path = "/matching", tag = "matching", request_body = MatchStart,
    responses((status = 200, body = MatchStatus), (status = 403, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<MatchStart>,
) -> Result<Private<MatchStatus>> {
    let chosen = body.source.unwrap_or_else(|| Source::default().id().to_owned());
    match Source::from_id(&chosen) {
        Some(source) => require_lookup(&app, &viewer, source).await?,
        None => {
            require_editor(&viewer)?;
            if body.apply_confident {
                return Err(AppError::invalid(
                    "review_required",
                    "What a plugin finds is looked at by a person before it is used.",
                ));
            }
            let sources = crate::plugins::metadata_providers(&app.plugins).await?;
            if !sources.iter().any(|s| s.id == chosen && s.many) {
                return Err(AppError::invalid("not_a_source", "That plugin can't look up many books."));
            }
        }
    }
    let books = match (body.work_ids, body.missing_in) {
        (Some(ids), None) => Books::These(ids),
        (None, Some(library)) => Books::Missing(library),
        _ => return Err(AppError::invalid("invalid_books", "Choose books or a library, not both.")),
    };
    matching::start(&app.db, &app.matching, &viewer, books, body.apply_confident, &chosen).await?;
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, "metadata.match_many", Some(&chosen), Some(&client)).await;
    status_of(&app, &viewer).await
}

/// Books of your lookup, with what was found for them
#[utoipa::path(get, path = "/matching/items", tag = "matching", params(MatchItems),
    responses((status = 200, body = MatchItemPage), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn items(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(query): Query<MatchItems>,
) -> Result<Private<MatchItemPage>> {
    require_editor(&viewer)?;
    matching::items(&app.db, &viewer, query.show, query.page.unwrap_or(1)).await.map(Private)
}

/// Take what you chose from one proposal
#[utoipa::path(post, path = "/matching/items/{work_id}/accept", tag = "matching",
    params(("work_id" = String, Path)), request_body = MatchAccept,
    responses((status = 200, body = MatchStatus), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn accept(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(work_id): Path<String>,
    Body(body): Body<MatchAccept>,
) -> Result<Private<MatchStatus>> {
    require_source(&app, &viewer).await?;
    matching::accept(&app.db, &app.matching, &viewer, &work_id, &body.fields).await?;
    status_of(&app, &viewer).await
}

/// Leave one book as it is
#[utoipa::path(post, path = "/matching/items/{work_id}/skip", tag = "matching",
    params(("work_id" = String, Path)),
    responses((status = 200, body = MatchStatus), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn skip(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(work_id): Path<String>,
) -> Result<Private<MatchStatus>> {
    require_editor(&viewer)?;
    matching::skip(&app.db, &viewer, &work_id).await?;
    status_of(&app, &viewer).await
}

/// Take several proposals, filling only what is empty
#[utoipa::path(post, path = "/matching/accept", tag = "matching", request_body = MatchAcceptMany,
    responses((status = 200, body = MatchAccepted), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn accept_many(
    State(app): State<Shared>,
    viewer: Viewer,
    Body(body): Body<MatchAcceptMany>,
) -> Result<Private<MatchAccepted>> {
    require_source(&app, &viewer).await?;
    let accepted = matching::accept_many(&app.db, &app.matching, &viewer, &body.work_ids).await?;
    Ok(Private(MatchAccepted { accepted }))
}

/// Stop looking. What was found stays to be reviewed.
#[utoipa::path(post, path = "/matching/cancel", tag = "matching",
    responses((status = 200, body = MatchStatus), (status = 404, body = ErrorBody)))]
pub async fn cancel(State(app): State<Shared>, viewer: Viewer) -> Result<Private<MatchStatus>> {
    require_editor(&viewer)?;
    matching::cancel(&app.db, &app.matching, &viewer).await?;
    status_of(&app, &viewer).await
}

/// Forget your lookup and what it proposed
#[utoipa::path(delete, path = "/matching", tag = "matching",
    responses((status = 200, body = MatchStatus), (status = 403, body = ErrorBody)))]
pub async fn discard(State(app): State<Shared>, viewer: Viewer) -> Result<Private<MatchStatus>> {
    require_editor(&viewer)?;
    matching::discard(&app.db, &app.matching, &viewer).await?;
    status_of(&app, &viewer).await
}
