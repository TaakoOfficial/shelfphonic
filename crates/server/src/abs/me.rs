use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::shape::{millis, seconds};
use super::{DONE, Reply, Shared, account, shape};
use crate::auth::Viewer;
use crate::catalog::items::{self, ItemProgress, ItemQuery, ItemSort};
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::progress::{self, Moment};
use crate::{bookmarks, listening};

pub async fn me(State(app): State<Shared>, viewer: Viewer) -> Reply {
    Ok(Json(account::user(&app, &viewer).await?))
}

pub async fn progress(State(app): State<Shared>, viewer: Viewer, Path(id): Path<String>) -> Reply {
    let entry = progress::entries(&app.db, &viewer, Some(&id))
        .await?
        .pop()
        .ok_or_else(|| AppError::not_found("no_progress", "Not started."))?;
    Ok(Json(shape::progress(&viewer.user_id, &entry)))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ProgressChange {
    library_item_id: Option<String>,
    current_time: Option<f64>,
    /// How much of the book, from 0 to 1.
    progress: Option<f64>,
    ebook_location: Option<serde::de::IgnoredAny>,
    is_finished: Option<bool>,
    last_update: Option<i64>,
}

async fn change(app: &Shared, viewer: &Viewer, id: &str, change: &ProgressChange) -> Result<()> {
    let position = match (change.current_time, change.is_finished, change.progress) {
        (Some(time), _, _) => Some(millis(time)),
        // "Not finished" starts a finished book over and leaves any other where it is.
        (None, Some(false), _) => {
            let known = progress::entries(&app.db, viewer, Some(id)).await?;
            known.first().is_some_and(|e| e.finished).then_some(0)
        }
        (None, Some(true), _) => None,
        (None, None, Some(share)) if change.ebook_location.is_none() => {
            let item = items::get(&app.db.read, viewer, id).await?;
            Some((share.clamp(0.0, 1.0) * item.duration_ms as f64) as i64)
        }
        // The place in an ebook. Accepting it would promise to remember it.
        (None, None, _) => {
            return Err(AppError::invalid("not_supported", "Reading positions can't be saved here yet."));
        }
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

pub async fn update_batch(
    State(app): State<Shared>,
    viewer: Viewer,
    Json(body): Json<Vec<ProgressChange>>,
) -> Reply<&'static str> {
    for one in &body {
        change(&app, &viewer, one.library_item_id.as_deref().unwrap_or_default(), one).await?;
    }
    Ok(DONE)
}

pub async fn forget_progress(
    State(app): State<Shared>,
    viewer: Viewer,
    Path(id): Path<String>,
) -> Reply<&'static str> {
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
    let books: Vec<Value> = page
        .items
        .iter()
        .map(|(item, _)| {
            let mut book = shape::listed(item);
            let entry = entries.iter().find(|e| e.edition_id == item.id);
            book["progressLastUpdate"] = json!(entry.map_or(0, |e| e.updated_at));
            book
        })
        .collect();
    Ok(Json(json!({ "libraryItems": books })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pages {
    items_per_page: Option<i64>,
    page: Option<i64>,
}

pub async fn listening_sessions(
    State(app): State<Shared>,
    viewer: Viewer,
    Query(pages): Query<Pages>,
) -> Reply {
    let size = pages.items_per_page.unwrap_or(10).clamp(1, 100);
    let page = pages.page.unwrap_or(0).max(0);
    let (sessions, total) = listening::history(&app.db, &viewer, size, page.saturating_mul(size)).await?;
    let ids: Vec<String> = sessions.iter().map(|s| s.edition_id.clone()).collect();
    let books: BTreeMap<String, items::Item> =
        items::load(&app.db.read, &viewer, &ids).await?.into_iter().map(|i| (i.id.clone(), i)).collect();
    let shown: Vec<Value> = sessions
        .iter()
        .filter_map(|s| Some(shape::session(&viewer.user_id, s, books.get(&s.edition_id)?, None)))
        .collect();
    Ok(Json(json!({
        "total": total,
        "numPages": (total + size - 1) / size,
        "page": page,
        "itemsPerPage": size,
        "sessions": shown,
    })))
}

/// Only listening in apps is recorded so far; the web player does not report it.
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
    let today = listening::utc_day(now_ms());
    let days: Map<String, Value> =
        totals.days.iter().map(|(day, ms)| (day.clone(), json!(whole(*ms)))).collect();
    let recent: Vec<Value> = totals
        .recent
        .iter()
        .filter_map(|s| Some(shape::session(&viewer.user_id, s, books.get(&s.edition_id)?, None)))
        .collect();
    Ok(Json(json!({
        "totalTime": seconds(totals.days.iter().map(|d| d.1).sum::<i64>()).floor(),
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
    let saved = bookmarks::save(&app.db, &viewer, &id, body.time.floor() as i64, &body.title).await?;
    Ok(Json(shape::bookmark(&saved)))
}

pub async fn remove_bookmark(
    State(app): State<Shared>,
    viewer: Viewer,
    Path((id, time)): Path<(String, f64)>,
) -> Reply<&'static str> {
    bookmarks::remove(&app.db, &viewer, &id, time.floor() as i64).await?;
    Ok(DONE)
}
