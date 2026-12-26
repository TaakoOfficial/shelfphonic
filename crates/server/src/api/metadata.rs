use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use shelfphonic_media::cover;
use shelfphonic_media::text::clean;
use utoipa::{IntoParams, ToSchema};

use super::works::require_editor;
use super::{Body, Path, Private, Query, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::catalog::{self, WorkDetail, edit};
use crate::error::{AppError, ErrorBody, Result};
use crate::matching::Known;
use crate::metadata::{self, Match, Pace, Source};
use crate::ratings;

#[derive(Serialize, ToSchema)]
pub struct LookupSettings {
    /// Whether any source is turned on.
    enabled: bool,
    sources: Vec<SourceSetting>,
}

#[derive(Serialize, ToSchema)]
pub struct SourceSetting {
    pub id: Source,
    pub name: String,
    /// Whether searches may be sent to it.
    pub enabled: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LookupChange {
    /// Which source. Open Library if not said.
    #[serde(default)]
    source: Source,
    enabled: bool,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct MatchQuery {
    /// Sent to the source.
    title: String,
    /// Sent to the source.
    author: Option<String>,
    /// Where to look. Open Library if not said.
    #[serde(default)]
    #[param(inline)]
    source: Source,
}

#[derive(Serialize, ToSchema)]
pub struct MatchDetail {
    description: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CoverChoice {
    /// A match's `cover_id`.
    cover_id: u64,
}

pub(super) async fn require_lookup(app: &Shared, viewer: &Viewer, source: Source) -> Result<()> {
    require_editor(viewer)?;
    if metadata::enabled(&app.db, source).await? {
        Ok(())
    } else {
        Err(AppError::conflict(
            "lookup_off",
            "Looking up details online is off. An administrator can turn it on in Settings, under Libraries.",
        ))
    }
}

pub(super) async fn source_settings(app: &Shared) -> Result<Vec<SourceSetting>> {
    let on = metadata::enabled_sources(&app.db).await?;
    Ok(Source::ALL
        .into_iter()
        .map(|id| SourceSetting { id, name: id.name().to_owned(), enabled: on.contains(&id) })
        .collect())
}

async fn lookup_settings(app: &Shared) -> Result<Private<LookupSettings>> {
    let sources = source_settings(app).await?;
    Ok(Private(LookupSettings { enabled: sources.iter().any(|s| s.enabled), sources }))
}

/// Runs a lookup in one of the person's places. It runs on its own task, so that giving up
/// on the request does not free the place while its turn in the queue is still taken.
async fn in_turn<T: Send + 'static>(
    app: &Shared,
    viewer: &Viewer,
    lookup: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let turn = app.lookup.turn(&viewer.user_id)?;
    tokio::spawn(async move {
        let _turn = turn;
        lookup.await
    })
    .await
    .map_err(AppError::internal)?
}

/// Whether details of books may be looked up online
#[utoipa::path(get, path = "/metadata", tag = "metadata",
    responses((status = 200, body = LookupSettings), (status = 403, body = ErrorBody)))]
pub async fn settings(State(app): State<Shared>, viewer: Viewer) -> Result<Private<LookupSettings>> {
    require_editor(&viewer)?;
    lookup_settings(&app).await
}

/// Turn a source of details on or off
#[utoipa::path(put, path = "/metadata", tag = "metadata", request_body = LookupChange,
    responses((status = 200, body = LookupSettings), (status = 403, body = ErrorBody)))]
pub async fn save_settings(
    State(app): State<Shared>,
    Admin(viewer): Admin,
    client: ClientInfo,
    Body(body): Body<LookupChange>,
) -> Result<Private<LookupSettings>> {
    metadata::set_enabled(&app.db, body.source, body.enabled).await?;
    app.matching.wake();
    let action = if body.enabled { "metadata.enable" } else { "metadata.disable" };
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, action, Some(body.source.id()), Some(&client)).await;
    lookup_settings(&app).await
}

/// Search a source for a book, to copy details from
#[utoipa::path(get, path = "/works/{id}/matches", tag = "metadata", params(("id" = String, Path), MatchQuery),
    responses((status = 200, body = [Match]), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 502, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn matches(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<MatchQuery>,
) -> Result<Private<Vec<Match>>> {
    require_lookup(&app, &viewer, query.source).await?;
    let work = catalog::get_work(&app.db.read, &viewer, &id).await?;
    let fits = |value: &str, most: usize| clean(value).filter(|v| v.len() <= most);
    let title = fits(&query.title, 300)
        .ok_or_else(|| AppError::invalid("title_required", "Give a title of at most 300 characters."))?;
    let author = query.author.as_deref().and_then(|a| fits(a, 200));
    let server = app.clone();
    let source = query.source;
    let found = in_turn(&app, &viewer, async move {
        server.lookup.search(source, &title, author.as_deref(), Pace::Person).await
    })
    .await?;
    // Judged against what the book says, not what was typed into the search.
    let authors: Vec<String> = work.summary.authors.iter().map(|a| a.name.clone()).collect();
    let known = Known {
        title: &work.summary.title,
        subtitle: work.summary.subtitle.as_deref(),
        authors: &authors,
        published_year: work.summary.published_year,
    };
    ratings::suggest(&app.db, &id, source, &known, &found).await?;
    Ok(Private(found))
}

/// What a search leaves out about one match
#[utoipa::path(get, path = "/works/{id}/matches/{match_id}", tag = "metadata",
    params(("id" = String, Path), ("match_id" = String, Path)),
    responses((status = 200, body = MatchDetail), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 502, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn match_detail(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, match_id)): Path<(String, String)>,
) -> Result<Private<MatchDetail>> {
    require_lookup(&app, &viewer, Source::Openlibrary).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await?;
    if !metadata::is_match_id(&match_id) {
        return Err(AppError::not_found("match_not_found", "That is not a match."));
    }
    let server = app.clone();
    let description =
        in_turn(&app, &viewer, async move { server.lookup.description(&match_id, Pace::Person).await })
            .await?;
    Ok(Private(MatchDetail { description }))
}

/// A match's cover, to look at before choosing it. Fetched by the server, so that the
/// person's own device never contacts Open Library.
#[utoipa::path(get, path = "/metadata/covers/{cover_id}", tag = "metadata", params(("cover_id" = u64, Path)),
    responses((status = 200, content_type = "image/jpeg"), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 502, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn preview(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(cover_id): Path<u64>,
) -> Result<Response> {
    require_lookup(&app, &viewer, Source::Openlibrary).await?;
    let server = app.clone();
    let bytes =
        in_turn(&app, &viewer, async move { server.lookup.cover(cover_id, false, Pace::Person).await })
            .await?;
    let jpeg = tokio::task::spawn_blocking(move || cover::preview(&bytes))
        .await
        .map_err(AppError::internal)?
        .map_err(|_| unusable_cover())?;
    let headers = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=3600")];
    Ok((headers, jpeg).into_response())
}

fn unusable_cover() -> AppError {
    AppError::upstream("lookup_failed", "That cover isn't a picture that can be used.")
}

/// Give a book the cover of a match. Scans then leave the cover alone.
#[utoipa::path(put, path = "/works/{id}/cover", tag = "metadata", params(("id" = String, Path)),
    request_body = CoverChoice,
    responses((status = 200, body = WorkDetail), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 502, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn use_cover(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<CoverChoice>,
) -> Result<Private<WorkDetail>> {
    require_lookup(&app, &viewer, Source::Openlibrary).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await?;
    let server = app.clone();
    let bytes =
        in_turn(&app, &viewer, async move { server.lookup.cover(body.cover_id, true, Pace::Person).await })
            .await?;
    let dir = app.config.covers_dir();
    let stored = tokio::task::spawn_blocking(move || cover::store(&dir, &bytes))
        .await
        .map_err(AppError::internal)?
        .map_err(|error| match error {
            shelfphonic_media::MediaError::Io(error) => error.into(),
            _ => unusable_cover(),
        })?;
    edit::set_cover(&app.db, &viewer, &id, &stored).await?;
    catalog::get_work(&app.db.read, &viewer, &id).await.map(Private)
}
