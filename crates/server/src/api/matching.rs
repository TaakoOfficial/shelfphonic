use axum::extract::State;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::metadata::require_lookup;
use super::works::require_editor;
use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::error::{AppError, ErrorBody, Result};
use crate::matching::{self, Books, LookupField, MatchItemPage, MatchRun, Show};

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
}

#[derive(Serialize, ToSchema)]
pub struct MatchStatus {
    /// Whether looking up online is turned on.
    enabled: bool,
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

async fn status_of(app: &Shared, viewer: &Viewer) -> Result<Private<MatchStatus>> {
    Ok(Private(MatchStatus {
        enabled: crate::metadata::enabled(&app.db).await?,
        run: matching::current(&app.db, viewer).await?,
    }))
}

/// How your lookup of many books is going
#[utoipa::path(get, path = "/matching", tag = "matching",
    responses((status = 200, body = MatchStatus), (status = 403, body = ErrorBody)))]
pub async fn status(State(app): State<Shared>, viewer: Viewer) -> Result<Private<MatchStatus>> {
    require_editor(&viewer)?;
    status_of(&app, &viewer).await
}

/// Look up many books. Their titles and first authors are sent to Open Library.
#[utoipa::path(post, path = "/matching", tag = "matching", request_body = MatchStart,
    responses((status = 200, body = MatchStatus), (status = 403, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<MatchStart>,
) -> Result<Private<MatchStatus>> {
    require_lookup(&app, &viewer).await?;
    let books = match (body.work_ids, body.missing_in) {
        (Some(ids), None) => Books::These(ids),
        (None, Some(library)) => Books::Missing(library),
        _ => return Err(AppError::invalid("invalid_books", "Choose books or a library, not both.")),
    };
    matching::start(&app.db, &app.matching, &viewer, books, body.apply_confident).await?;
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, "metadata.match_many", Some("openlibrary"), Some(&client)).await;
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
    require_lookup(&app, &viewer).await?;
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
    require_lookup(&app, &viewer).await?;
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
