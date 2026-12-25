//! Where someone is in everything, as one kind of record. An app keeps a single record for a
//! book, so the place in its ebook goes into the same one as the place in its audio.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Shared, shape};
use crate::auth::Viewer;
use crate::catalog::items;
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::podcasts::apps;
use crate::progress::{self, Entry};
use crate::reading;

fn add_reading(value: &mut Value, place: &reading::Place) {
    // An EPUB location from the web reader isn't a CFI. Only return a CFI supplied by an app.
    if matches!(place.format.as_str(), "pdf" | "cbz" | "cbr" | "cb7") {
        value["ebookLocation"] = json!(place.location);
    } else if matches!(place.format.as_str(), "epub" | "kepub") {
        value["ebookLocation"] = json!(place.app_location);
    }
    value["ebookProgress"] = json!(place.fraction);
}

/// Save only the reading side of the app's combined record. The web reader can use a page
/// directly, but cannot resolve an app's EPUB CFI against its own rebuilt document tree.
pub(super) async fn save_reading(
    app: &Shared,
    viewer: &Viewer,
    item: &str,
    location: &str,
    fraction: f64,
    finished: Option<bool>,
    last_update: Option<i64>,
) -> Result<()> {
    let invalid = || AppError::invalid("invalid_progress", "That is not a place in this book.");
    let now = now_ms();
    let at = last_update.unwrap_or(now).min(now);
    if !(0.0..=1.0).contains(&fraction) || at < 0 || location.len() > 1024 {
        return Err(invalid());
    }
    let (edition, format, pages) = items::reading_target(&app.db.read, viewer, item).await?;
    let web = match format.as_str() {
        "pdf" | "cbz" | "cbr" | "cb7" => {
            let page = location.parse::<u32>().map_err(|_| invalid())?;
            if page == 0 || pages.is_some_and(|n| i64::from(page) > n) {
                return Err(invalid());
            }
            page.to_string()
        }
        "epub" | "kepub" => {
            // Opaque data for another reader, never markup or a web-reader navigation target.
            let cfi =
                location.strip_prefix("epubcfi(/").and_then(|s| s.strip_suffix(')')).ok_or_else(invalid)?;
            if !cfi.starts_with(|c: char| c.is_ascii_digit())
                || cfi.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '(' | ')'))
            {
                return Err(invalid());
            }
            format!("~{fraction:.8}")
        }
        _ => return Err(AppError::invalid("not_supported", "This ebook format cannot be synced.")),
    };
    let place = reading::Update { location: web, fraction, finished, updated_at: at };
    // Ignore a replay of an explicit timestamp. Live page turns can share a millisecond.
    let accept_tie = last_update.is_none();
    let (_, saved) = reading::store(&app.db, viewer, &edition, place, Some(location), accept_tie).await?;
    if saved {
        app.reading_changed(viewer, &edition);
    }
    Ok(())
}

/// Books the viewer has begun or finished, by listening or reading, or just one of them.
pub async fn books(app: &Shared, viewer: &Viewer, id: Option<&str>) -> Result<Vec<Value>> {
    let (heard, read) =
        tokio::try_join!(progress::entries(&app.db, viewer, id), reading::places(&app.db, viewer, id))?;
    let mut read: HashMap<&str, &reading::Place> = read.iter().map(|p| (p.item_id.as_str(), p)).collect();
    let mut out: Vec<Value> = heard
        .iter()
        .map(|entry| {
            let mut value = shape::progress(&viewer.user_id, entry);
            if let Some(place) = read.remove(entry.edition_id.as_str()) {
                add_reading(&mut value, place);
                value["lastUpdate"] = json!(entry.updated_at.max(place.updated_at));
            }
            value
        })
        .collect();
    let mut only_read: Vec<&reading::Place> = read.into_values().collect();
    only_read.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.item_id.cmp(&b.item_id)));
    for place in only_read {
        let entry = Entry {
            edition_id: place.item_id.clone(),
            duration_ms: None,
            position_ms: 0,
            finished: place.finished,
            updated_at: place.updated_at,
            started_at: place.started_at,
            finished_at: place.finished_at,
        };
        let mut value = shape::progress(&viewer.user_id, &entry);
        add_reading(&mut value, place);
        out.push(value);
    }
    Ok(out)
}

fn episode_value(viewer: &Viewer, place: apps::Place) -> Value {
    let entry = Entry {
        edition_id: place.episode_id,
        duration_ms: place.duration_ms,
        position_ms: place.position_ms,
        finished: place.finished,
        updated_at: place.updated_at,
        started_at: place.started_at,
        finished_at: place.finished_at,
    };
    let mut value = shape::progress(&viewer.user_id, &entry);
    value["libraryItemId"] = json!(place.podcast_id);
    value["episodeId"] = value["id"].clone();
    value["mediaItemType"] = json!("podcastEpisode");
    value
}

/// Episodes the viewer has begun or finished, or just one of them.
pub async fn episodes(app: &Shared, viewer: &Viewer, id: Option<&str>) -> Result<Vec<Value>> {
    let found = apps::places(&app.db, viewer, id).await?;
    Ok(found.into_iter().map(|p| episode_value(viewer, p)).collect())
}

pub async fn all(app: &Shared, viewer: &Viewer) -> Result<Vec<Value>> {
    let (mut all, episodes) = tokio::try_join!(books(app, viewer, None), episodes(app, viewer, None))?;
    all.extend(episodes);
    Ok(all)
}
