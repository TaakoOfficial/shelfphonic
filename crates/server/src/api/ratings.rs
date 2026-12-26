use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::extract::{Admin, ClientInfo};
use crate::error::{AppError, ErrorBody, Result};
use crate::metadata::Source;
use crate::ratings::{self, RatingSuggestionPage};

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct SuggestionQuery {
    /// Only those of one book.
    work_id: Option<String>,
    /// From 1.
    page: Option<i64>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestionAccept {
    /// The suggested age that was shown.
    age: i64,
    /// Needed to lower the age a book already has.
    #[serde(default)]
    allow_lower: bool,
}

fn source_of(id: &str) -> Result<Source> {
    Source::from_id(id)
        .ok_or_else(|| AppError::not_found("suggestion_not_found", "That suggestion is no longer there."))
}

/// Age ratings that online sources suggest, waiting for an administrator
#[utoipa::path(get, path = "/rating-suggestions", tag = "metadata", params(SuggestionQuery),
    responses((status = 200, body = RatingSuggestionPage), (status = 403, body = ErrorBody)))]
pub async fn list(
    State(app): State<Shared>,
    _admin: Admin,
    Query(query): Query<SuggestionQuery>,
) -> Result<Private<RatingSuggestionPage>> {
    ratings::list(&app.db, query.work_id.as_deref(), query.page.unwrap_or(1)).await.map(Private)
}

/// Give a book the age a source suggests. Scans then leave it alone.
#[utoipa::path(post, path = "/rating-suggestions/{work_id}/{source}/accept", tag = "metadata",
    params(("work_id" = String, Path), ("source" = String, Path)), request_body = SuggestionAccept,
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn accept(
    State(app): State<Shared>,
    Admin(viewer): Admin,
    client: ClientInfo,
    Path((work_id, source)): Path<(String, String)>,
    Body(body): Body<SuggestionAccept>,
) -> Result<StatusCode> {
    let source = source_of(&source)?;
    ratings::accept(&app.db, &viewer, &work_id, source, body.age, body.allow_lower).await?;
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, "metadata.rating_accept", Some(&work_id), Some(&client)).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Turn down a suggested age. It comes back only if the source says another one.
#[utoipa::path(delete, path = "/rating-suggestions/{work_id}/{source}", tag = "metadata",
    params(("work_id" = String, Path), ("source" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn dismiss(
    State(app): State<Shared>,
    _admin: Admin,
    Path((work_id, source)): Path<(String, String)>,
) -> Result<StatusCode> {
    ratings::dismiss(&app.db, &work_id, source_of(&source)?).await?;
    Ok(StatusCode::NO_CONTENT)
}
