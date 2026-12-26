use crate::db::QueryBuilder;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use shelfphonic_media::cover::CoverSize;
use utoipa::{IntoParams, ToSchema};

use super::files::{ConvertQuery, SizeParam};
use super::{Body, Path, Private, Query, Shared};
use crate::abs::hls;
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::db::{Db, now_ms};
use crate::delivery::cover_image;
use crate::error::{AppError, ErrorBody, Result};
use crate::podcasts::apps;
use crate::podcasts::{
    self, EpisodeDetail, EpisodeReport, Heard, Imported, NewPodcast, Podcast, PodcastDetail, PodcastPatch,
};
use crate::progress::Progress;
use crate::transcode;

/// Subscribing makes the server fetch and keep things, so not everyone may.
fn manager(viewer: &Viewer) -> Result<()> {
    if viewer.can_manage_podcasts() { Ok(()) } else { Err(AppError::forbidden()) }
}

async fn record(app: &Shared, viewer: &Viewer, action: &str, target: Option<&str>, client: &ClientInfo) {
    let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
    audit::record(&app.db, actor, action, target, Some(client)).await;
}

/// All podcasts
#[utoipa::path(get, path = "/podcasts", tag = "podcasts", responses((status = 200, body = [Podcast])))]
pub async fn list(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Podcast>>> {
    podcasts::list(&app.db, &viewer).await.map(Private)
}

/// Subscribe to a feed
#[utoipa::path(post, path = "/podcasts", tag = "podcasts", request_body = NewPodcast,
    responses((status = 200, body = Podcast), (status = 403, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn add(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<NewPodcast>,
) -> Result<Private<Podcast>> {
    manager(&viewer)?;
    let added = podcasts::add(&app, &viewer, body).await?;
    record(&app, &viewer, "podcast.added", Some(&added.id), &client).await;
    Ok(Private(added))
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    /// From 0.
    page: Option<i64>,
}

/// A podcast and its episodes
#[utoipa::path(get, path = "/podcasts/{id}", tag = "podcasts", params(("id" = String, Path), PageQuery),
    responses((status = 200, body = PodcastDetail), (status = 404, body = ErrorBody)))]
pub async fn get(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Private<PodcastDetail>> {
    podcasts::detail(&app.db, &viewer, &id, query.page.unwrap_or(0)).await.map(Private)
}

/// Change how a podcast is downloaded
#[utoipa::path(patch, path = "/podcasts/{id}", tag = "podcasts", params(("id" = String, Path)),
    request_body = PodcastPatch,
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<PodcastPatch>,
) -> Result<StatusCode> {
    manager(&viewer)?;
    podcasts::update(&app, &id, body).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Unsubscribe. Downloads and everyone's places in its episodes are removed.
#[utoipa::path(delete, path = "/podcasts/{id}", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn remove(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    manager(&viewer)?;
    podcasts::remove(&app, &id).await?;
    record(&app, &viewer, "podcast.removed", Some(&id), &client).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Read the feed again now
#[utoipa::path(post, path = "/podcasts/{id}/refresh", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn refresh(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    manager(&viewer)?;
    podcasts::refresh(&app, &id).await?.map_err(|why| AppError::invalid("feed_unreadable", why))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, IntoParams)]
pub struct ArtworkQuery {
    #[param(inline)]
    size: Option<SizeParam>,
    /// The cover's `version`. With it, the response can be cached for good.
    v: Option<String>,
}

/// A podcast's artwork
#[utoipa::path(get, path = "/podcasts/{id}/cover", tag = "podcasts", params(("id" = String, Path), ArtworkQuery),
    responses((status = 200, content_type = "image/jpeg"), (status = 404, body = ErrorBody)))]
pub async fn cover(
    State(app): State<Shared>,
    _: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ArtworkQuery>,
) -> Result<Response> {
    let hash = podcasts::cover_hash(&app.db, &id).await?;
    let size = match query.size.unwrap_or_default() {
        SizeParam::Small => CoverSize::Small,
        SizeParam::Large => CoverSize::Large,
    };
    let cache = if query.v.as_deref() == Some(hash.as_str()) {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    cover_image(&app, &hash, size, cache, &HeaderMap::new()).await
}

/// The subscriptions as an OPML file. It holds feed addresses, which may be private.
#[utoipa::path(get, path = "/podcasts/opml", tag = "podcasts",
    responses((status = 200, content_type = "text/x-opml"), (status = 403, body = ErrorBody)))]
pub async fn export(State(app): State<Shared>, viewer: Viewer) -> Result<Response> {
    manager(&viewer)?;
    let headers = [
        (header::CONTENT_TYPE, "text/x-opml; charset=utf-8"),
        (header::CONTENT_DISPOSITION, "attachment; filename=\"podcasts.opml\""),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, podcasts::export_opml(&app.db).await?).into_response())
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OpmlFile {
    /// The file's text, at most 1 MB.
    opml: String,
}

/// Subscribe to the feeds in an OPML file
#[utoipa::path(post, path = "/podcasts/opml", tag = "podcasts", request_body = OpmlFile,
    responses((status = 200, body = Imported), (status = 403, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn import(
    State(app): State<Shared>,
    viewer: Viewer,
    client: ClientInfo,
    Body(body): Body<OpmlFile>,
) -> Result<Private<Imported>> {
    manager(&viewer)?;
    let done = podcasts::import_opml(&app, &body.opml).await?;
    record(&app, &viewer, "podcast.imported", None, &client).await;
    Ok(Private(done))
}

/// Episodes you have begun and not finished
#[utoipa::path(get, path = "/podcasts/continue", tag = "podcasts",
    responses((status = 200, body = [EpisodeDetail])))]
pub async fn started(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<EpisodeDetail>>> {
    podcasts::started(&app.db, &viewer).await.map(Private)
}

/// An episode with its show notes
#[utoipa::path(get, path = "/episodes/{id}", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 200, body = EpisodeDetail), (status = 404, body = ErrorBody)))]
pub async fn episode(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<EpisodeDetail>> {
    podcasts::episode(&app.db, &viewer, &id).await.map(Private)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StreamQuery {
    /// To keep a copy on the device rather than play it. Asks for the download permission, and
    /// doesn't count towards how much plays at once.
    #[serde(default)]
    keep: bool,
}

/// Play an episode, from the server's copy or passed on from the podcast's server.
#[utoipa::path(get, path = "/episodes/{id}/stream", tag = "podcasts", params(("id" = String, Path), StreamQuery),
    responses((status = 200, content_type = "audio/*"), (status = 206, content_type = "audio/*"),
              (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody), (status = 416), (status = 502, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn stream(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<StreamQuery>,
    request: HeaderMap,
) -> Result<Response> {
    if query.keep && !viewer.can_download() {
        return Err(AppError::forbidden());
    }
    // The episode is found first, so that one which isn't there takes no place.
    let response = podcasts::stream(&app, &viewer, &id, &request).await?;
    if query.keep {
        return Ok(response);
    }
    Ok(app.streams.claim(&viewer, &id)?.over(response))
}

/// Play an episode as MP3, converted as it is sent, for a player that can't play it.
///
/// There are no byte ranges: to seek, ask again from another point. Without a copy on the
/// server, the episode is read from the podcast's server, which has to be able to send
/// parts of it.
#[utoipa::path(get, path = "/episodes/{id}/converted", tag = "podcasts",
    params(("id" = String, Path), ConvertQuery),
    responses((status = 200, content_type = "audio/mpeg"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 502, body = ErrorBody),
              (status = 503, body = ErrorBody)))]
pub async fn converted(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Query(query): Query<ConvertQuery>,
) -> Result<Response> {
    apps::episode(&app.db, &viewer, &id).await?;
    transcode::check_on(&app)?;
    let held = app.streams.claim(&viewer, &id)?;
    let what = podcasts::playable(&app, &id).await?;
    Ok(held.over(transcode::serve(&app, what, query.start_ms.unwrap_or(0)).await?))
}

/// Play an episode as HLS, converted a few seconds at a time, for a player that can't play
/// it.
///
/// Ask for `output.m3u8`. Without a copy on the server, the episode is read from the
/// podcast's server, which has to be able to send parts of it.
#[utoipa::path(get, path = "/episodes/{id}/hls/{name}", tag = "podcasts",
    params(("id" = String, Path), ("name" = String, Path)),
    responses((status = 200, content_type = "application/vnd.apple.mpegurl"), (status = 404, body = ErrorBody),
              (status = 422, body = ErrorBody), (status = 503, body = ErrorBody)))]
pub async fn converted_hls(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response> {
    apps::episode(&app.db, &viewer, &id).await?;
    // Asked here too, so that the playlist already says why nothing would play.
    transcode::check_on(&app)?;
    let held = app.streams.claim(&viewer, &id)?;
    let what = podcasts::playable(&app, &id).await?;
    hls::single(&app, &viewer.user_id, held, what, None, &name).await
}

/// Keep a copy of an episode on the server
#[utoipa::path(post, path = "/episodes/{id}/download", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 202), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody),
              (status = 409, body = ErrorBody)))]
pub async fn download(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    manager(&viewer)?;
    podcasts::queue(&app, &id).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Remove the server's copy of an episode, or stop downloading it
#[utoipa::path(delete, path = "/episodes/{id}/download", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 204), (status = 403, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn discard(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    manager(&viewer)?;
    podcasts::discard(&app, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Your position in an episode, or null if you have not started it
#[utoipa::path(get, path = "/episodes/{id}/progress", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 200, body = Option<Progress>), (status = 404, body = ErrorBody)))]
pub async fn progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Result<Private<Option<Progress>>> {
    podcasts::progress(&app.db, &viewer, &id).await.map(Private)
}

/// Save your position. The answer is a newer position if the server already has one.
#[utoipa::path(put, path = "/episodes/{id}/progress", tag = "podcasts", params(("id" = String, Path)),
    request_body = EpisodeReport,
    responses((status = 200, body = Progress), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn report(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Body(body): Body<EpisodeReport>,
) -> Result<Private<Progress>> {
    let saved = podcasts::report(&app.db, &viewer, &id, body).await?;
    app.episode_changed(&viewer, &id, None);
    Ok(Private(saved))
}

/// Forget your position, so the episode counts as not played
#[utoipa::path(delete, path = "/episodes/{id}/progress", tag = "podcasts", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody)))]
pub async fn forget(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Result<StatusCode> {
    podcasts::forget(&app.db, &viewer, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EpisodeListening {
    episode_id: String,
    /// The listener's calendar day, `YYYY-MM-DD`.
    day: String,
    start_ms: i64,
    position_ms: i64,
    /// Time spent listening in the whole stretch so far.
    listened_ms: i64,
    /// How long ago it began and was last heard.
    began_age_ms: i64,
    age_ms: i64,
}

/// Report a stretch of listening to an episode, for your history.
#[utoipa::path(put, path = "/podcast-listening/{id}", tag = "podcasts", params(("id" = String, Path)),
    request_body = EpisodeListening,
    responses((status = 204), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn heard(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    headers: HeaderMap,
    Body(body): Body<EpisodeListening>,
) -> Result<StatusCode> {
    let device = super::listening::reporter(&headers);
    let now = now_ms();
    let ago = |age: i64| now.saturating_sub(age.max(0));
    let heard = Heard {
        id: &id,
        episode_id: &body.episode_id,
        device: &device,
        day: &body.day,
        start_ms: body.start_ms,
        position_ms: body.position_ms,
        listened_ms: body.listened_ms,
        started_at: ago(body.began_age_ms),
        updated_at: ago(body.age_ms),
    };
    podcasts::keep(&app.db, &viewer, &heard).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The episodes named in one page of the listening history.
pub(super) async fn history_episodes(db: &Db, ids: &[&str]) -> Result<Vec<HistoryEpisode>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut query = QueryBuilder::new(
        "SELECT e.id, e.podcast_id, e.title, p.title AS podcast_title, p.cover_hash AS cover_version
         FROM episodes e JOIN podcasts p ON p.id = e.podcast_id WHERE e.id IN (",
    );
    let mut list = query.separated(", ");
    for id in ids {
        list.push_bind((*id).to_owned());
    }
    query.push(")");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

/// The episode behind an entry of the listening history.
#[derive(Serialize, ToSchema, sqlx::FromRow, Clone)]
pub struct HistoryEpisode {
    pub id: String,
    pub podcast_id: String,
    pub title: String,
    pub podcast_title: String,
    /// The artwork's version, if the podcast has any.
    pub cover_version: Option<String>,
}
