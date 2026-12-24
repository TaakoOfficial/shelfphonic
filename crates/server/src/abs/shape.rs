//! JSON in the shape these apps parse. The official Android app rejects a whole answer
//! when a field it calls required is absent, so fields without a counterpart here are sent
//! with a neutral value instead of being left out. Times are in seconds.

use serde_json::{Map, Value, json};

use super::API_VERSION;
use crate::auth::Viewer;
use crate::bookmarks::Bookmark;
use crate::catalog::items::{Collapsed, Group, Item, ItemContents, ItemFile, LibraryInfo};
use crate::catalog::{Chapter, NamedRef, SeriesRef};
use crate::delivery::content_type;
use crate::listening::Session;
use crate::progress::Entry;

pub fn seconds(ms: i64) -> f64 {
    ms as f64 / 1000.0
}

/// Numbers too large for the type saturate.
pub fn millis(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

/// The English name of the weekday of a "2026-12-23".
pub fn weekday(day: &str) -> &'static str {
    const NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    let mut parts = day.split('-').map(|part| part.parse::<i64>().unwrap_or(1));
    let mut next = || parts.next().unwrap_or(1);
    let (mut year, month, day) = (next(), next().clamp(1, 12), next());
    // Sakamoto's method.
    let shift = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][month as usize - 1];
    if month < 3 {
        year -= 1;
    }
    NAMES[(year + year / 4 - year / 100 + year / 400 + shift + day).rem_euclid(7) as usize]
}

/// "Ursula K. Le Guin" as "Guin, Ursula K. Le".
fn last_first(name: &str) -> String {
    match name.rsplit_once(' ') {
        Some((rest, last)) if !name.contains(',') => format!("{last}, {rest}"),
        _ => name.to_owned(),
    }
}

fn join<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

fn series_name(series: &[SeriesRef]) -> String {
    let names: Vec<String> = series
        .iter()
        .map(|s| match &s.sequence {
            Some(sequence) => format!("{} #{sequence}", s.name),
            None => s.name.clone(),
        })
        .collect();
    names.join(", ")
}

fn series_ref(series: &SeriesRef) -> Value {
    json!({ "id": series.id, "name": series.name, "sequence": series.sequence })
}

fn metadata(item: &Item) -> Map<String, Value> {
    let authors = |f: fn(&str) -> String| {
        item.authors.iter().map(|a: &NamedRef| f(&a.name)).collect::<Vec<_>>().join(", ")
    };
    let value = json!({
        "title": item.title,
        "titleIgnorePrefix": item.title,
        "subtitle": item.subtitle,
        "authorName": authors(str::to_owned),
        "authorNameLF": authors(last_first),
        "narratorName": join(item.narrators.iter().map(String::as_str)),
        "seriesName": series_name(&item.series),
        "genres": item.genres,
        "publishedYear": item.published_year.map(|y| y.to_string()),
        "publishedDate": null,
        "publisher": item.publisher,
        "description": item.description,
        "descriptionPlain": item.description,
        "isbn": item.isbn,
        "asin": item.asin,
        "language": item.language,
        "explicit": false,
        "abridged": false,
    });
    into_map(value)
}

fn full_metadata(item: &Item) -> Map<String, Value> {
    let mut all = metadata(item);
    all.insert("authors".into(), json!(item.authors));
    all.insert("narrators".into(), json!(item.narrators));
    all.insert("series".into(), item.series.iter().map(series_ref).collect());
    all
}

fn into_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// A book as lists show it.
pub fn listed(item: &Item) -> Value {
    let files = item.audio_files + i64::from(item.ebook.is_some());
    let mut media = into_map(json!({
        "id": item.id,
        "metadata": metadata(item),
        "coverPath": item.has_cover.then_some("cover.jpg"),
        "tags": [],
        "numTracks": item.audio_files,
        "numAudioFiles": item.audio_files,
        "numChapters": item.chapter_count,
        "duration": seconds(item.duration_ms),
        "size": item.size,
    }));
    if let Some((_, format)) = &item.ebook {
        media.insert("ebookFormat".into(), json!(format));
    }
    json!({
        "id": item.id,
        "ino": item.id,
        "oldLibraryItemId": null,
        "libraryId": item.library_id,
        "folderId": item.location_id,
        // Where the book is on the server is nobody's business but the administrator's.
        "path": format!("/{}", item.title),
        "relPath": item.title,
        "isFile": false,
        "mtimeMs": item.updated_at,
        "ctimeMs": item.updated_at,
        "birthtimeMs": item.added_at,
        "addedAt": item.added_at,
        "updatedAt": item.updated_at,
        "isMissing": !item.available,
        "isInvalid": false,
        "mediaType": "book",
        "media": media,
        "numFiles": files,
        "size": item.size,
    })
}

/// The same with everyone named one by one, as search results have it.
pub fn found(item: &Item) -> Value {
    let mut value = listed(item);
    value["media"]["metadata"] = Value::Object(full_metadata(item));
    value
}

/// A book in a list of one series, with its place in that series.
pub fn in_series(item: &Item, series: &str) -> Value {
    let mut value = listed(item);
    if let Some(series) = item.series.iter().find(|s| s.id == series) {
        value["media"]["metadata"]["series"] = series_ref(series);
    }
    value
}

pub fn collapsed(item: &Item, series: Option<&Collapsed>) -> Value {
    let mut value = listed(item);
    if let Some(series) = series {
        let sequence = item.series.iter().find(|s| s.id == series.id).and_then(|s| s.sequence.clone());
        value["collapsedSeries"] = json!({
            "id": series.id,
            "name": series.name,
            "nameIgnorePrefix": series.name,
            "sequence": sequence,
            "numBooks": series.item_ids.len(),
            "libraryItemIds": series.item_ids,
        });
    }
    value
}

fn file_metadata(item: &Item, file: &ItemFile) -> Value {
    let name = file.name.rsplit('/').next().unwrap_or_default();
    json!({
        "filename": name,
        "ext": name.rfind('.').map_or("", |dot| &name[dot..]),
        "path": format!("/{}/{}", item.title, file.name),
        "relPath": file.name,
        "size": file.size,
        "mtimeMs": file.modified_ms,
        "ctimeMs": file.modified_ms,
        "birthtimeMs": 0,
    })
}

fn audio_file(item: &Item, file: &ItemFile, index: usize) -> Map<String, Value> {
    into_map(json!({
        "index": index + 1,
        "ino": file.id,
        "metadata": file_metadata(item, file),
        "addedAt": file.added_at,
        "updatedAt": file.added_at,
        "exclude": false,
        "manuallyVerified": false,
        "error": null,
        "format": file.format,
        "duration": seconds(file.duration_ms.unwrap_or(0)),
        "bitRate": file.bitrate,
        "codec": file.codec,
        "channels": file.channels,
        "chapters": [],
        "embeddedCoverArt": null,
        "metaTags": {},
        "mimeType": content_type(&file.format),
    }))
}

fn tracks(item: &Item, files: &[ItemFile]) -> Vec<Value> {
    let mut offset = 0;
    files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let mut track = audio_file(item, file, index);
            track.insert("title".into(), track["metadata"]["filename"].clone());
            track.insert("startOffset".into(), json!(seconds(offset)));
            track.insert("contentUrl".into(), json!(format!("/api/items/{}/file/{}", item.id, file.id)));
            offset += file.duration_ms.unwrap_or(0);
            Value::Object(track)
        })
        .collect()
}

fn chapters(chapters: &[Chapter]) -> Vec<Value> {
    chapters
        .iter()
        .enumerate()
        .map(|(id, c)| {
            json!({ "id": id, "start": seconds(c.start_ms), "end": seconds(c.end_ms), "title": c.title })
        })
        .collect()
}

/// A book with its files and chapters.
pub fn full(item: &Item, contents: &ItemContents) -> Value {
    let mut value = listed(item);
    let ebook = contents.ebook.as_ref().map(|file| {
        json!({
            "ino": file.id,
            "metadata": file_metadata(item, file),
            "ebookFormat": file.format,
            "addedAt": file.added_at,
            "updatedAt": file.added_at,
        })
    });
    let media = &mut value["media"];
    media["libraryItemId"] = json!(item.id);
    media["metadata"] = Value::Object(full_metadata(item));
    media["audioFiles"] =
        contents.audio.iter().enumerate().map(|(i, file)| Value::Object(audio_file(item, file, i))).collect();
    media["chapters"] = json!(chapters(&contents.chapters));
    media["ebookFile"] = json!(ebook);
    media["tracks"] = json!(tracks(item, &contents.audio));
    value["lastScan"] = json!(item.updated_at);
    value["scanVersion"] = json!(API_VERSION);
    let files =
        contents.audio.iter().map(|f| ("audio", f)).chain(contents.ebook.iter().map(|f| ("ebook", f)));
    value["libraryFiles"] = files
        .map(|(kind, file)| {
            json!({
                "ino": file.id,
                "metadata": file_metadata(item, file),
                "isSupplementary": null,
                "addedAt": file.added_at,
                "updatedAt": file.added_at,
                "fileType": kind,
            })
        })
        .collect();
    value
}

pub fn progress(user_id: &str, entry: &Entry) -> Value {
    let duration = entry.duration_ms.unwrap_or(0);
    let share = match (entry.finished, duration) {
        (true, _) => 1.0,
        (false, 0) => 0.0,
        (false, duration) => (entry.position_ms as f64 / duration as f64).min(1.0),
    };
    json!({
        "id": entry.edition_id,
        "userId": user_id,
        "libraryItemId": entry.edition_id,
        "episodeId": null,
        "mediaItemId": entry.edition_id,
        "mediaItemType": "book",
        "duration": seconds(duration),
        "progress": share,
        "currentTime": seconds(entry.position_ms),
        "isFinished": entry.finished,
        "hideFromContinueListening": false,
        "ebookLocation": null,
        "ebookProgress": 0,
        "lastUpdate": entry.updated_at,
        "startedAt": entry.started_at,
        "finishedAt": entry.finished_at,
    })
}

pub fn bookmark(bookmark: &Bookmark) -> Value {
    json!({
        "libraryItemId": bookmark.edition_id,
        "time": bookmark.seconds,
        "title": bookmark.title,
        "createdAt": bookmark.created_at,
    })
}

pub fn library(library: &LibraryInfo, order: usize) -> Value {
    let folders: Vec<Value> = library
        .locations
        .iter()
        .map(|id| {
            json!({ "id": id, "fullPath": format!("/{}", library.name), "libraryId": library.id,
                    "addedAt": library.created_at })
        })
        .collect();
    json!({
        "id": library.id,
        "name": library.name,
        "folders": folders,
        "displayOrder": order + 1,
        "icon": "books-1",
        "mediaType": "book",
        "provider": "",
        "settings": {
            "coverAspectRatio": 1,
            "audiobooksOnly": false,
            "epubsAllowScriptedContent": false,
            "hideSingleBookSeries": false,
            "onlyShowLaterBooksInContinueSeries": false,
        },
        "lastScan": library.last_scan_at,
        "lastScanVersion": API_VERSION,
        "createdAt": library.created_at,
        "lastUpdate": library.updated_at,
    })
}

pub fn author(group: &Group, library_id: &str) -> Value {
    json!({
        "id": group.id,
        "asin": null,
        "name": group.name,
        "description": null,
        "imagePath": null,
        "libraryId": library_id,
        "addedAt": group.added_at,
        "updatedAt": group.updated_at,
        "numBooks": group.work_count,
        "lastFirst": last_first(&group.name),
    })
}

pub fn series(group: &Group, library_id: &str) -> Value {
    json!({
        "id": group.id,
        "name": group.name,
        "nameIgnorePrefix": group.name,
        "description": null,
        "addedAt": group.added_at,
        "updatedAt": group.updated_at,
        "libraryId": library_id,
    })
}

/// A playback session. With `contents` it can be played; without, it is history.
pub fn session(user_id: &str, session: &Session, item: &Item, contents: Option<&ItemContents>) -> Value {
    let mut device = session.device.clone();
    device["userId"] = json!(user_id);
    let mut value = json!({
        "id": session.id,
        "userId": user_id,
        "libraryId": item.library_id,
        "libraryItemId": item.id,
        "bookId": item.id,
        "episodeId": null,
        "mediaType": "book",
        "mediaMetadata": full_metadata(item),
        "chapters": contents.map_or_else(Vec::new, |c| chapters(&c.chapters)),
        "displayTitle": item.title,
        "displayAuthor": join(item.authors.iter().map(|a| a.name.as_str())),
        "coverPath": item.has_cover.then_some("cover.jpg"),
        "duration": seconds(item.duration_ms),
        // Direct play: the app fetches the files as they are.
        "playMethod": 0,
        "mediaPlayer": session.player,
        "deviceInfo": device,
        "serverVersion": API_VERSION,
        "date": session.day,
        "dayOfWeek": weekday(&session.day),
        "timeListening": session.listened_ms / 1000,
        "startTime": seconds(session.start_ms),
        "currentTime": seconds(session.position_ms),
        "startedAt": session.started_at,
        "updatedAt": session.updated_at,
    });
    if let Some(contents) = contents {
        value["audioTracks"] = json!(tracks(item, &contents.audio));
        value["libraryItem"] = full(item, contents);
    }
    value
}

pub fn permissions(viewer: &Viewer) -> Value {
    json!({
        "download": viewer.can_download(),
        // Editing happens in the web client. Saying so hides controls that would fail.
        "update": false,
        "delete": false,
        "upload": false,
        "createEreader": false,
        "accessAllLibraries": viewer.sees_all_libraries(),
        "accessAllTags": true,
        "accessExplicitContent": true,
        "selectedTagsNotAccessible": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_survive_the_round_trip() {
        for ms in [0, 1, 999, 1001, 86_399_999, 360_000_000] {
            assert_eq!(millis(seconds(ms)), ms);
        }
        assert_eq!(millis(f64::NAN), 0);
        assert_eq!(millis(1e300), i64::MAX);
    }

    #[test]
    fn weekdays() {
        for (day, name) in [
            ("1970-01-01", "Thursday"),
            ("2000-02-29", "Tuesday"),
            ("2026-01-01", "Thursday"),
            ("2026-12-23", "Wednesday"),
        ] {
            assert_eq!(weekday(day), name);
        }
        weekday("not a day");
    }

    #[test]
    fn names() {
        assert_eq!(last_first("Frank Herbert"), "Herbert, Frank");
        assert_eq!(last_first("Homer"), "Homer");
        assert_eq!(last_first("Herbert, Frank"), "Herbert, Frank");
        let one = |sequence: Option<&str>| SeriesRef {
            id: "s".into(),
            name: "Earthsea".into(),
            sequence: sequence.map(str::to_owned),
        };
        assert_eq!(series_name(&[one(Some("2.5")), one(None)]), "Earthsea #2.5, Earthsea");
        assert_eq!(series_name(&[]), "");
    }
}
