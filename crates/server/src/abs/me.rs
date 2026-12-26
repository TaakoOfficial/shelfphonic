use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::shape::{millis, seconds};
use super::{DONE, Reply, Shared, account, places, podcast_shape, podcasts, shape};
use crate::auth::Viewer;
use crate::catalog::items::{self, ItemProgress, ItemQuery, ItemSort};
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::moves::{self, Since};
use crate::podcasts::apps;
use crate::progress::{self, Moment};
use crate::{bookmarks, listening, reading};

pub async fn me(State(app): State<Shared>, viewer: Viewer) -> Reply {
    Ok(Json(account::user(&app, &viewer).await?))
}

pub async fn progress(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    let entry = places::books(&app, &viewer, Some(&id))
        .await?
        .pop()
        .ok_or_else(|| AppError::not_found("no_progress", "Not started."))?;
    Ok(Json(entry))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProgressChange {
    library_item_id: Option<String>,
    episode_id: Option<String>,
    current_time: Option<f64>,
    /// How much of the book, from 0 to 1.
    progress: Option<f64>,
    ebook_location: Option<Value>,
    ebook_progress: Option<f64>,
    is_finished: Option<bool>,
    last_update: Option<i64>,
}

async fn change(app: &Shared, viewer: &Viewer, id: &str, change: &ProgressChange) -> Result<()> {
    // An audio-only record may echo ebookLocation: null and ebookProgress: 0.
    if change.ebook_location.is_some() || change.ebook_progress.is_some_and(|v| v != 0.0) {
        if change.current_time.is_some_and(|v| v != 0.0) || change.progress.is_some_and(|v| v != 0.0) {
            return Err(AppError::invalid(
                "mixed_progress",
                "Send reading and listening updates separately.",
            ));
        }
        let (Some(Value::String(location)), Some(fraction)) = (&change.ebook_location, change.ebook_progress)
        else {
            return Err(AppError::invalid(
                "invalid_progress",
                "Send both a reading location and a fraction.",
            ));
        };
        return places::save_reading(
            app,
            viewer,
            id,
            location,
            fraction,
            change.is_finished,
            change.last_update,
        )
        .await;
    }
    let position = match (change.current_time, change.is_finished, change.progress) {
        (Some(time), _, _) => Some(millis(time)),
        // "Not finished" starts a finished book over and leaves any other where it is.
        (None, Some(false), _) => {
            let known = progress::entries(&app.db, viewer, Some(id)).await?;
            known.first().is_some_and(|e| e.finished).then_some(0)
        }
        (None, Some(true), _) => None,
        (None, None, Some(share)) => {
            let item = items::get(&app.db.read, viewer, id).await?;
            Some((share.clamp(0.0, 1.0) * item.duration_ms as f64) as i64)
        }
        (None, None, None) => {
            return Err(AppError::invalid("invalid_progress", "Send a position or completion status."));
        }
    };
    // A time comes from a player that may still have an earlier order of the tracks.
    let position = match position {
        Some(ms) if change.current_time.is_some() => {
            let playing = listening::playing_since(&app.db, viewer, id).await?;
            match playing.or(change.last_update) {
                Some(at) => Some(moves::current(&app.db.read, id, Since::Time(at), ms).await?),
                None => Some(ms),
            }
        }
        other => other,
    };
    let moment = Moment {
        position_ms: position,
        finished: change.is_finished,
        at: change.last_update.unwrap_or_else(now_ms),
    };
    if progress::record(&app.db, viewer, id, moment).await?.1 {
        app.progress_changed(viewer, id, None);
    }
    Ok(())
}

pub async fn update_progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<ProgressChange>,
) -> Reply<&'static str> {
    change(&app, &viewer, &id, &body).await?;
    Ok(DONE)
}

async fn change_episode(
    app: &Shared,
    viewer: &Viewer,
    podcast: &str,
    episode: &str,
    body: &ProgressChange,
) -> Result<()> {
    let change = podcasts::Change {
        current_time: body.current_time,
        progress: body.progress,
        is_finished: body.is_finished,
        last_update: body.last_update,
    };
    podcasts::change(app, viewer, podcast, episode, change).await
}

pub async fn update_episode_progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, episode)): Path<(String, String)>,
    Json(body): Json<ProgressChange>,
) -> Reply<&'static str> {
    change_episode(&app, &viewer, &id, &episode, &body).await?;
    Ok(DONE)
}

pub async fn update_batch(
    State(app): State<Shared>,
    viewer: Viewer,
    Json(body): Json<Vec<ProgressChange>>,
) -> Reply<&'static str> {
    for one in &body {
        let item = one.library_item_id.as_deref().unwrap_or_default();
        match one.episode_id.as_deref() {
            Some(episode) => change_episode(&app, &viewer, item, episode, one).await?,
            None => change(&app, &viewer, item, one).await?,
        }
    }
    Ok(DONE)
}

pub async fn forget_progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Reply<&'static str> {
    // Apps forget a place by the record's own id, which for an episode is the episode's.
    if apps::by_ids(&app.db, &viewer, &[&id]).await?.contains_key(&id) {
        crate::podcasts::forget(&app.db, &viewer, &id).await?;
        return Ok(DONE);
    }
    let heard = progress::entries(&app.db, &viewer, Some(&id)).await?;
    if heard.is_empty() && !reading::places(&app.db, &viewer, Some(&id)).await?.is_empty() {
        return Err(AppError::invalid("not_supported", "Clear a reading place in the browser.").into());
    }
    progress::forget(&app.db, &viewer, &id).await?;
    Ok(DONE)
}

pub async fn items_in_progress(State(app): State<Shared>, viewer: Viewer) -> Reply {
    let query = ItemQuery {
        progress: Some(ItemProgress::InProgress),
        sort: ItemSort::Listened,
        descending: true,
        limit: Some(25),
        ..Default::default()
    };
    let (page, entries) = tokio::try_join!(
        items::list(&app.db.read, &viewer, &query),
        progress::entries(&app.db, &viewer, None),
    )?;
    let mut books: Vec<Value> = page
        .items
        .iter()
        .map(|(item, _)| {
            let mut book = shape::listed(item);
            let entry = entries.iter().find(|e| e.edition_id == item.id);
            book["progressLastUpdate"] = json!(entry.map_or(0, |e| e.updated_at));
            book
        })
        .collect();
    books.extend(podcasts::in_progress(&app, &viewer, 25).await?);
    books.sort_by_key(|item| std::cmp::Reverse(item["progressLastUpdate"].as_i64()));
    books.truncate(25);
    Ok(Json(json!({ "libraryItems": books })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pages {
    items_per_page: Option<i64>,
    page: Option<i64>,
}

/// A page of the history, books and episodes together, newest first.
async fn sessions_page(app: &Shared, viewer: &Viewer, size: i64, offset: i64) -> Result<(Vec<Value>, i64)> {
    let (listened, total) = crate::podcasts::history(&app.db, viewer, size, offset).await?;
    let ids: Vec<&str> = listened.iter().map(|l| l.id.as_str()).collect();
    let editions: Vec<String> = listened.iter().filter_map(|l| l.edition_id.clone()).collect();
    let episode_ids: Vec<&str> = listened.iter().filter_map(|l| l.episode_id.as_deref()).collect();
    let (of_books, of_episodes, books, episodes) = tokio::try_join!(
        listening::by_ids(&app.db, viewer, &ids),
        apps::sessions(&app.db, viewer, &ids),
        items::load(&app.db.read, viewer, &editions),
        apps::by_ids(&app.db, viewer, &episode_ids),
    )?;
    let of_books: BTreeMap<&str, &listening::Session> = of_books.iter().map(|s| (s.id.as_str(), s)).collect();
    let books: BTreeMap<&str, &items::Item> = books.iter().map(|i| (i.id.as_str(), i)).collect();
    let podcasts: Vec<&str> = episodes.values().map(|e| e.podcast_id.as_str()).collect();
    let shows = apps::shows(&app.db, Some(&podcasts)).await?;
    let shown = listened
        .iter()
        .filter_map(|one| match &one.episode_id {
            Some(id) => {
                let episode = episodes.get(id)?;
                let show = shows.iter().find(|s| s.id == episode.podcast_id)?;
                let session = of_episodes.get(&one.id)?;
                Some(podcast_shape::session(&viewer.user_id, session, show, episode))
            }
            None => {
                let session = of_books.get(one.id.as_str())?;
                let book = books.get(session.edition_id.as_str())?;
                Some(shape::session(&viewer.user_id, session, book, None))
            }
        })
        .collect();
    Ok((shown, total))
}

pub async fn listening_sessions(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(pages): Query<Pages>,
) -> Reply {
    let size = pages.items_per_page.unwrap_or(10).clamp(1, 100);
    let page = pages.page.unwrap_or(0).max(0);
    let (sessions, total) = sessions_page(&app, &viewer, size, page.saturating_mul(size)).await?;
    Ok(Json(json!({
        "total": total,
        "numPages": (total + size - 1) / size,
        "page": page,
        "itemsPerPage": size,
        "sessions": sessions,
    })))
}

pub async fn listening_stats(State(app): State<Shared>, viewer: Viewer) -> Reply {
    let totals = listening::totals(&app.db, &viewer).await?;
    let ids: Vec<String> = totals.editions.iter().map(|e| e.0.clone()).collect();
    let books: BTreeMap<String, items::Item> =
        items::load(&app.db.read, &viewer, &ids).await?.into_iter().map(|i| (i.id.clone(), i)).collect();
    let whole = |ms: i64| ms / 1000;
    let mut by_item = Map::new();
    for (id, listened) in &totals.editions {
        if let Some(item) = books.get(id) {
            let book = shape::listed(item);
            by_item.insert(
                id.clone(),
                json!({ "id": id, "timeListening": whole(*listened), "mediaMetadata": book["media"]["metadata"] }),
            );
        }
    }
    let podcasts = apps::listened(&app.db, &viewer).await?;
    let ids: Vec<&str> = podcasts.iter().map(|p| p.0.as_str()).collect();
    for show in apps::shows(&app.db, Some(&ids)).await? {
        let listened = podcasts.iter().find(|p| p.0 == show.id).map_or(0, |p| p.1);
        let value = json!({ "id": show.id, "timeListening": whole(listened),
                            "mediaMetadata": podcast_shape::metadata(&show) });
        by_item.insert(show.id, value);
    }
    let today = listening::utc_day(now_ms());
    let all_days = crate::podcasts::days(&app.db, &viewer).await?;
    let days: Map<String, Value> =
        all_days.iter().map(|(day, ms)| (day.clone(), json!(whole(*ms)))).collect();
    let recent = sessions_page(&app, &viewer, 10, 0).await?.0;
    Ok(Json(json!({
        "totalTime": seconds(all_days.iter().map(|d| d.1).sum::<i64>()).floor(),
        "items": by_item,
        "today": days.get(&today).cloned().unwrap_or(json!(0)),
        "days": days,
        "recentSessions": recent,
    })))
}

pub async fn bookmarks(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    let all = bookmarks::list(&app.db, &viewer, Some(&id)).await?;
    Ok(Json(json!({ "bookmarks": all.iter().map(shape::bookmark).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct BookmarkRequest {
    time: f64,
    #[serde(default)]
    title: String,
}

pub async fn save_bookmark(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
    Json(body): Json<BookmarkRequest>,
) -> Reply {
    let mut seconds = body.time.floor() as i64;
    if let Some(at) = listening::playing_since(&app.db, &viewer, &id).await? {
        seconds = moves::current_second(&app.db.read, &id, Since::Time(at), seconds).await?;
    }
    let saved = bookmarks::save(&app.db, &viewer, &id, seconds, &body.title, None).await?;
    app.bookmarks_changed(&viewer);
    Ok(Json(shape::bookmark(&saved)))
}

pub async fn remove_bookmark(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, time)): Path<(String, f64)>,
) -> Reply<&'static str> {
    let mut seconds = time.floor() as i64;
    if let Some(at) = listening::playing_since(&app.db, &viewer, &id).await? {
        seconds = moves::current_second(&app.db.read, &id, Since::Time(at), seconds).await?;
    }
    bookmarks::remove(&app.db, &viewer, &id, seconds, None, 0).await?;
    app.bookmarks_changed(&viewer);
    Ok(DONE)
}
