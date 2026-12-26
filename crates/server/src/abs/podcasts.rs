//! Podcasts as apps expect them: one library that holds every podcast. They belong to no
//! library of files, so everyone signed in sees them, as in the browser.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::browse::Listing;
use super::play::{StartRequest, player};
use super::podcast_shape::{self as shape, LIBRARY};
use super::shape::{millis, seconds};
use super::{DONE, Reply, Shared, places};
use crate::auth::Viewer;
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::podcasts::apps::{self, Episode, Show};
use crate::podcasts::{self, EpisodeReport};
use crate::{listening, transcode};

const SHELF: i64 = 10;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/libraries/podcasts", get(library))
        .route("/api/libraries/podcasts/filterdata", get(filterdata))
        .route("/api/libraries/podcasts/items", get(items))
        .route("/api/libraries/podcasts/series", get(nothing))
        .route("/api/libraries/podcasts/collections", get(nothing))
        .route("/api/libraries/podcasts/playlists", get(nothing))
        .route("/api/libraries/podcasts/authors", get(authors))
        .route("/api/libraries/podcasts/narrators", get(narrators))
        .route("/api/libraries/podcasts/personalized", get(personalized))
        .route("/api/libraries/podcasts/recent-episodes", get(recent))
        .route("/api/libraries/podcasts/search", get(search))
        .route("/api/libraries/podcasts/stats", get(stats))
        .route("/api/items/{id}/play/{episode}", post(start))
}

fn no_library() -> AppError {
    AppError::not_found("library_not_found", "That library does not exist.")
}

/// The library is there once there is something in it.
async fn exists(app: &Shared) -> Result<()> {
    if apps::any(&app.db).await? { Ok(()) } else { Err(no_library()) }
}

async fn totals(app: &Shared) -> Result<Value> {
    let shows = apps::shows(&app.db, None).await?;
    Ok(json!({
        "totalItems": shows.len(),
        "totalSize": shows.iter().map(|s| s.size).sum::<i64>(),
        "totalDuration": 0,
        "numAudioFiles": shows.iter().map(|s| s.episode_count).sum::<i64>(),
    }))
}

/// The library as it stands in the list of libraries, if there are podcasts.
pub async fn entry(app: &Shared, order: usize, with_stats: bool) -> Result<Option<Value>> {
    if !apps::any(&app.db).await? {
        return Ok(None);
    }
    let shows = apps::shows(&app.db, None).await?;
    let first = shows.iter().map(|s| s.created_at).min().unwrap_or(0);
    let updated = shows.iter().filter_map(|s| s.checked_at).max().unwrap_or(first);
    let mut value = json!({
        "id": LIBRARY,
        "name": "Podcasts",
        "folders": [{ "id": "podcast-folder", "fullPath": "/Podcasts", "libraryId": LIBRARY, "addedAt": first }],
        "displayOrder": order + 1,
        "icon": "podcast",
        "mediaType": "podcast",
        "provider": "",
        "settings": {
            "coverAspectRatio": 1,
            "audiobooksOnly": false,
            "epubsAllowScriptedContent": false,
            "hideSingleBookSeries": false,
            "onlyShowLaterBooksInContinueSeries": false,
        },
        "lastScan": updated,
        "lastScanVersion": super::API_VERSION,
        "createdAt": first,
        "lastUpdate": updated,
    });
    if with_stats {
        value["stats"] = totals(app).await?;
    }
    Ok(Some(value))
}

fn filters(shows: usize) -> Value {
    json!({
        "authors": [], "series": [], "narrators": [], "genres": [], "languages": [], "tags": [],
        "publishers": [], "publishedDecades": [], "bookCount": 0, "authorCount": 0, "seriesCount": 0,
        "podcastCount": shows, "numIssues": 0,
    })
}

async fn library(State(app): State<Shared>, _viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    let value = entry(&app, 0, query.includes("stats")).await?.ok_or_else(no_library)?;
    if !query.includes("filterdata") {
        return Ok(Json(value));
    }
    let count = apps::shows(&app.db, None).await?.len();
    Ok(Json(json!({
        "library": value, "issues": 0, "numUserPlaylists": 0, "filterdata": filters(count),
    })))
}

async fn filterdata(State(app): State<Shared>, _viewer: Viewer) -> Reply {
    exists(&app).await?;
    Ok(Json(filters(apps::shows(&app.db, None).await?.len())))
}

async fn items(State(app): State<Shared>, _viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    exists(&app).await?;
    // No filter is offered for podcasts, and showing all of them instead would mislead.
    let filtered = query.filter.as_deref().is_some_and(|f| !f.is_empty() && f != "all");
    let mut shows = if filtered { vec![] } else { apps::shows(&app.db, None).await? };
    // They arrive by title.
    match query.sort.as_deref() {
        Some("media.metadata.author") => shows.sort_by_key(|s| s.author.to_lowercase()),
        Some("addedAt" | "birthtimeMs") => shows.sort_by_key(|s| s.created_at),
        Some("updatedAt" | "mtimeMs") => shows.sort_by_key(|s| s.latest_at),
        Some("media.numTracks" | "numEpisodes") => shows.sort_by_key(|s| s.episode_count),
        Some("size") => shows.sort_by_key(|s| s.size),
        _ => {}
    }
    if query.descending() {
        shows.reverse();
    }
    let page: Vec<Value> = query.page_of(&shows).iter().map(shape::listed).collect();
    let mut answer = query.answer(page, shows.len() as i64);
    answer["mediaType"] = json!("podcast");
    Ok(Json(answer))
}

/// Series, collections and playlists, none of which podcasts have.
async fn nothing(State(app): State<Shared>, _viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    exists(&app).await?;
    Ok(Json(query.answer(vec![], 0)))
}

async fn authors(State(app): State<Shared>, _viewer: Viewer) -> Reply {
    exists(&app).await?;
    Ok(Json(json!({ "authors": [] })))
}

async fn narrators(State(app): State<Shared>, _viewer: Viewer) -> Reply {
    exists(&app).await?;
    Ok(Json(json!({ "narrators": [] })))
}

/// Episodes, each set beside its podcast, in the order given.
async fn beside(app: &Shared, episodes: &[Episode]) -> Result<Vec<Value>> {
    let ids: Vec<&str> = episodes.iter().map(|e| e.podcast_id.as_str()).collect();
    let shows = apps::shows(&app.db, Some(&ids)).await?;
    Ok(episodes
        .iter()
        .filter_map(|e| Some(shape::with_recent(shows.iter().find(|s| s.id == e.podcast_id)?, e)))
        .collect())
}

/// Podcasts with the episode this person is in the middle of, the one heard last first,
/// each with when that was.
pub async fn in_progress(app: &Shared, viewer: &Viewer, limit: usize) -> Result<Vec<Value>> {
    let mut places = apps::places(&app.db, viewer, None).await?;
    places.retain(|p| !p.finished);
    places.truncate(limit);
    let ids: Vec<&str> = places.iter().map(|p| p.episode_id.as_str()).collect();
    let mut found = apps::by_ids(&app.db, viewer, &ids).await?;
    let episodes: Vec<Episode> = places.iter().filter_map(|p| found.remove(&p.episode_id)).collect();
    let mut shown = beside(app, &episodes).await?;
    for value in &mut shown {
        let at = places.iter().find(|p| value["recentEpisode"]["id"] == p.episode_id.as_str());
        value["progressLastUpdate"] = json!(at.map_or(0, |p| p.updated_at));
    }
    Ok(shown)
}

async fn personalized(State(app): State<Shared>, viewer: Viewer) -> Reply {
    exists(&app).await?;
    let shelf = |id: &str, label: &str, text: &str, kind: &str, entities: Vec<Value>| {
        json!({
            "id": id, "label": text, "labelStringKey": label, "type": kind,
            "total": entities.len(), "entities": entities,
        })
    };
    let continuing = in_progress(&app, &viewer, SHELF as usize).await?;
    let newest = beside(&app, &apps::latest(&app.db, &viewer, SHELF, 0).await?.0).await?;
    let mut added = apps::shows(&app.db, None).await?;
    added.sort_by_key(|s| std::cmp::Reverse(s.created_at));
    let added: Vec<Value> = added.iter().take(SHELF as usize).map(shape::listed).collect();
    let shelves = [
        shelf("continue-listening", "LabelContinueListening", "Continue Listening", "episode", continuing),
        shelf("newest-episodes", "LabelNewestEpisodes", "Newest Episodes", "episode", newest),
        shelf("recently-added", "LabelRecentlyAdded", "Recently Added", "podcast", added),
    ];
    Ok(Json(shelves.into_iter().filter(|s| s["total"] != 0).collect()))
}

async fn recent(State(app): State<Shared>, viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    exists(&app).await?;
    let limit = query.limit.filter(|l| *l > 0).unwrap_or(25).min(100);
    let page = query.page.unwrap_or(0).max(0);
    let (found, total) = apps::latest(&app.db, &viewer, limit, page.saturating_mul(limit)).await?;
    let episodes: Vec<Value> = beside(&app, &found)
        .await?
        .into_iter()
        .map(|mut podcast| {
            let mut episode = podcast["recentEpisode"].take();
            episode["podcast"] = podcast["media"].take();
            episode["libraryId"] = json!(LIBRARY);
            episode
        })
        .collect();
    Ok(Json(json!({ "episodes": episodes, "total": total, "limit": limit, "page": page })))
}

/// Podcasts by name or author.
async fn search(State(app): State<Shared>, _viewer: Viewer, Query(query): Query<Listing>) -> Reply {
    exists(&app).await?;
    let limit = query.limit.filter(|l| *l > 0).unwrap_or(12).min(100) as usize;
    let words = query.q.as_deref().unwrap_or_default().trim().to_lowercase();
    let mut found = if words.is_empty() { vec![] } else { apps::shows(&app.db, None).await? };
    found.retain(|s: &Show| {
        s.title.to_lowercase().contains(&words) || s.author.to_lowercase().contains(&words)
    });
    let found: Vec<Value> =
        found.iter().take(limit).map(|s| json!({ "libraryItem": shape::listed(s) })).collect();
    Ok(Json(json!({ "podcast": found, "tags": [], "genres": [] })))
}

async fn stats(State(app): State<Shared>, _viewer: Viewer) -> Reply {
    exists(&app).await?;
    Ok(Json(totals(&app).await?))
}

/// A podcast with all its episodes, if the id is one.
pub async fn item(app: &Shared, viewer: &Viewer, id: &str, query: &Listing) -> Result<Option<Value>> {
    let Some(show) = apps::show(&app.db, id).await? else { return Ok(None) };
    let episodes = apps::of_show(&app.db, viewer, id).await?;
    let mut value = shape::full(&show, &episodes);
    if query.includes("progress")
        && let Some(episode) = query.episode.as_deref()
    {
        let mut found = places::episodes(app, viewer, Some(episode)).await?;
        found.retain(|p| p["libraryItemId"] == id);
        value["userMediaProgress"] = json!(found.pop());
    }
    value["rssFeed"] = Value::Null;
    Ok(Some(value))
}

/// The episode named, if it belongs to the podcast named.
async fn belonging(app: &Shared, viewer: &Viewer, podcast: &str, episode: &str) -> Result<Episode> {
    let found = apps::episode(&app.db, viewer, episode).await?;
    if found.podcast_id == podcast {
        Ok(found)
    } else {
        Err(AppError::not_found("episode_not_found", "That episode does not exist."))
    }
}

/// A playback session with everything needed to play it.
pub async fn describe(
    app: &Shared,
    viewer: &Viewer,
    session: &apps::Session,
    conversion: Option<i64>,
) -> Reply {
    let mut episode = apps::episode(&app.db, viewer, &session.episode_id).await?;
    let show = apps::show(&app.db, &episode.podcast_id)
        .await?
        .ok_or_else(|| AppError::not_found("podcast_not_found", "That podcast does not exist."))?;
    // Measured from what will be converted.
    episode.duration_ms = conversion.or(episode.duration_ms);
    let mut value = shape::session(&viewer.user_id, session, &show, &episode);
    let mut track = shape::track(&show, &episode);
    if conversion.is_some() {
        value["playMethod"] = json!(super::play::CONVERTED);
        track = super::play::converted_track(&session.id, episode.duration_ms.unwrap_or(0));
    }
    value["audioTracks"] = json!([track]);
    value["libraryItem"] = shape::full(&show, std::slice::from_ref(&episode));
    Ok(Json(value))
}

/// How long the episode is, if this player needs it converted and it can be.
async fn conversion(
    app: &Shared,
    viewer: &Viewer,
    episode: &Episode,
    request: &StartRequest,
) -> Result<Option<i64>> {
    if !request.wants_conversion([shape::mime(episode)]) {
        return Ok(None);
    }
    let cannot = || AppError::invalid("cannot_convert", "This episode can't be converted.");
    let measured = async {
        transcode::check_on(app)?;
        let what = crate::podcasts::playable(app, &episode.id).await?;
        let length = transcode::duration(app, &viewer.user_id, &what).await?;
        super::hls::fits([length]).then_some(length).ok_or_else(cannot)
    };
    match measured.await {
        Ok(length) => Ok(Some(length)),
        Err(error) if request.force_transcode => Err(error),
        // It may still play as it is.
        Err(error) => {
            tracing::debug!(%error, "sending an episode as it is");
            Ok(None)
        }
    }
}

async fn start(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((podcast, episode)): Path<(String, String)>,
    Json(body): Json<StartRequest>,
) -> Reply {
    let episode = belonging(&app, &viewer, &podcast, &episode).await?;
    let conversion = conversion(&app, &viewer, &episode, &body).await?;
    app.streams.start(&viewer, &episode.id)?;
    let session = apps::start(
        &app.db,
        &viewer,
        &episode.id,
        &listening::random_id()?,
        &listening::device(&body.device_info),
        &player(body.media_player.as_deref()),
    )
    .await?;
    describe(&app, &viewer, &session, conversion).await
}

/// Adds listening to an open session and saves the place.
pub async fn sync(
    app: &Shared,
    viewer: &Viewer,
    session: &apps::Session,
    position_ms: i64,
    listened_ms: i64,
) -> Result<()> {
    apps::sync(&app.db, &session.id, position_ms, listened_ms).await?;
    let _ = app.streams.claim(viewer, &session.episode_id);
    let report = EpisodeReport::at(position_ms.max(0), None, 0);
    podcasts::report(&app.db, viewer, &session.episode_id, report).await?;
    app.episode_changed(viewer, &session.episode_id, Some(&session.id));
    Ok(())
}

/// Serves an episode where apps ask for a file of an item. None if `file` is not an episode.
pub async fn file(
    app: &Shared,
    viewer: &Viewer,
    item: &str,
    file: &str,
    headers: &HeaderMap,
    as_download: bool,
) -> Result<Option<Response>> {
    let Some(episode) = apps::by_ids(&app.db, viewer, &[file]).await?.remove(file) else {
        return Ok(None);
    };
    if episode.podcast_id != item {
        return Ok(None);
    }
    if as_download && !viewer.can_download() {
        return Err(AppError::forbidden());
    }
    let mut response = podcasts::stream(app, viewer, &episode.id, headers).await?;
    if !viewer.can_download() {
        response = app.streams.claim(viewer, &episode.id)?.over(response);
    } else if !as_download {
        response = app.streams.joining(viewer, &episode.id).over(response);
    }
    if as_download && response.status().is_success() {
        // The name is made of an id and an ending of our own choosing.
        let value = format!("attachment; filename=\"{}\"", episode.file_name());
        let value = HeaderValue::from_str(&value).map_err(AppError::internal)?;
        response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(Some(response))
}

/// A change to the place in an episode, as apps describe one.
pub struct Change {
    pub current_time: Option<f64>,
    pub progress: Option<f64>,
    pub is_finished: Option<bool>,
    pub last_update: Option<i64>,
}

pub async fn change(app: &Shared, viewer: &Viewer, podcast: &str, id: &str, change: Change) -> Result<()> {
    let episode = belonging(app, viewer, podcast, id).await?;
    let known = podcasts::progress(&app.db, viewer, id).await?;
    let kept = known.as_ref().map_or(0, |k| k.position_ms);
    let position = match (change.current_time, change.is_finished, change.progress) {
        (Some(time), ..) => millis(time),
        // "Not finished" starts a finished episode over and leaves any other where it is.
        (None, Some(false), _) if known.as_ref().is_some_and(|k| k.finished) => 0,
        (None, None, Some(share)) => {
            (share.clamp(0.0, 1.0) * seconds(episode.duration_ms.unwrap_or(0)) * 1000.0) as i64
        }
        _ => kept,
    };
    let age = change.last_update.map_or(0, |at| now_ms().saturating_sub(at).max(0));
    let report = EpisodeReport::at(position.max(0), change.is_finished, age);
    podcasts::report(&app.db, viewer, id, report).await?;
    app.episode_changed(viewer, id, None);
    Ok(())
}

pub async fn progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((podcast, episode)): Path<(String, String)>,
) -> Reply {
    let mut found = places::episodes(&app, &viewer, Some(&episode)).await?;
    found.retain(|p| p["libraryItemId"] == podcast.as_str());
    Ok(Json(found.pop().ok_or_else(|| AppError::not_found("no_progress", "Not started."))?))
}

pub async fn forget(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((podcast, episode)): Path<(String, String)>,
) -> Reply<&'static str> {
    belonging(&app, &viewer, &podcast, &episode).await?;
    podcasts::forget(&app.db, &viewer, &episode).await?;
    Ok(DONE)
}
