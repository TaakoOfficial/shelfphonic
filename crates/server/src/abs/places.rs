//! Where someone is in everything, as one kind of record. An app keeps a single record for a
//! book, so the place in its ebook goes into the same one as the place in its audio.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Shared, shape};
use crate::auth::Viewer;
use crate::error::Result;
use crate::podcasts::apps;
use crate::progress::{self, Entry};
use crate::reading;

fn add_reading(value: &mut Value, place: &reading::Place) {
    // PDFs and comics are counted in pages, as apps do. An EPUB location is this server's
    // own and would mean nothing to an app's reader, so only how far is said.
    if matches!(place.format.as_str(), "pdf" | "cbz") {
        value["ebookLocation"] = json!(place.location);
    }
    value["ebookProgress"] = json!(place.fraction);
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
