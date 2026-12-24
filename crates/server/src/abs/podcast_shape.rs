//! Podcasts and episodes in the shape apps parse. A podcast is a library item whose episodes
//! carry their own audio. Nothing here names where a feed or its files are: an address can
//! hold the secret of a private feed.

use serde_json::{Value, json};

use super::API_VERSION;
use super::shape::{seconds, weekday};
use crate::delivery::content_type;
use crate::listening::utc_day;
use crate::podcasts::apps::{Episode, Session, Show};
use crate::podcasts::{NoteBlock, NoteKind};

/// The id of the library that stands for all podcasts.
pub const LIBRARY: &str = "podcasts";
const FOLDER: &str = "podcast-folder";

/// Apps show descriptions as HTML, so everything in them is escaped here.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn html(blocks: &[NoteBlock]) -> String {
    let mut out = String::new();
    let mut listing = false;
    for block in blocks {
        let item = matches!(block.kind, NoteKind::Item);
        if item != listing {
            out.push_str(if item { "<ul>" } else { "</ul>" });
            listing = item;
        }
        let tag = match block.kind {
            NoteKind::Paragraph => "p",
            NoteKind::Item => "li",
            NoteKind::Heading => "h3",
        };
        out.push_str(&format!("<{tag}>"));
        for run in &block.runs {
            let web = |href: &&str| href.starts_with("https://") || href.starts_with("http://");
            match run.href.as_deref().filter(web) {
                Some(href) => {
                    out.push_str(&format!("<a href=\"{}\">{}</a>", escape(href), escape(&run.text)))
                }
                None => out.push_str(&escape(&run.text)),
            }
        }
        out.push_str(&format!("</{tag}>"));
    }
    if listing {
        out.push_str("</ul>");
    }
    out
}

fn plain(blocks: &[NoteBlock]) -> String {
    let lines: Vec<String> =
        blocks.iter().map(|b| b.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    lines.join("\n")
}

/// "Fri, 15 Jun 2012 12:00:00 -0000", as feeds write dates.
fn rfc2822(ms: i64) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let day = utc_day(ms);
    let mut parts = day.split('-');
    let year = parts.next().unwrap_or_default();
    let month = parts.next().and_then(|m| m.parse::<usize>().ok()).unwrap_or(1).clamp(1, 12);
    let date = parts.next().unwrap_or_default();
    let second = ms.div_euclid(1000).rem_euclid(86_400);
    let weekday = weekday(&day);
    format!(
        "{}, {date} {} {year} {:02}:{:02}:{:02} -0000",
        &weekday[..3],
        MONTHS[month - 1],
        second / 3600,
        second / 60 % 60,
        second % 60,
    )
}

pub fn metadata(show: &Show) -> Value {
    let notes = show.notes();
    json!({
        "title": show.title,
        "titleIgnorePrefix": show.title,
        "author": show.author,
        "description": html(&notes),
        "descriptionPlain": plain(&notes),
        "releaseDate": null,
        "genres": [],
        "feedUrl": null,
        "imageUrl": null,
        "itunesPageUrl": null,
        "itunesId": null,
        "itunesArtistId": null,
        "explicit": false,
        "language": null,
        "type": "episodic",
    })
}

fn file_metadata(show: &Show, episode: &Episode) -> Value {
    let name = episode.file_name();
    json!({
        "filename": name,
        "ext": name.rfind('.').map_or("", |dot| &name[dot..]),
        "path": format!("/{}/{name}", show.title),
        "relPath": name,
        "size": episode.size.unwrap_or(0),
        "mtimeMs": episode.created_at,
        "ctimeMs": episode.created_at,
        "birthtimeMs": 0,
    })
}

pub fn mime(episode: &Episode) -> &'static str {
    episode.file_name().rsplit_once('.').map_or("audio/mpeg", |(_, ending)| content_type(ending))
}

/// The one file of an episode, as something to play.
pub fn track(show: &Show, episode: &Episode) -> Value {
    json!({
        "index": 1,
        "ino": episode.id,
        "startOffset": 0,
        "duration": seconds(episode.duration_ms.unwrap_or(0)),
        "title": episode.file_name(),
        "contentUrl": format!("/api/items/{}/file/{}", show.id, episode.id),
        "mimeType": mime(episode),
        "metadata": file_metadata(show, episode),
    })
}

/// `index` counts from the oldest, from 1.
pub fn episode(show: &Show, episode: &Episode, index: usize) -> Value {
    let number = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let published = (episode.published_at > 0).then_some(episode.published_at);
    json!({
        "libraryItemId": show.id,
        "podcastId": show.id,
        "id": episode.id,
        "index": index,
        "season": number(episode.season),
        "episode": number(episode.number),
        "episodeType": "full",
        "title": episode.title,
        "subtitle": null,
        "description": html(&episode.notes()),
        "enclosure": null,
        "pubDate": published.map(rfc2822),
        "publishedAt": published,
        "audioFile": {
            "index": 1,
            "ino": episode.id,
            "metadata": file_metadata(show, episode),
            "addedAt": episode.created_at,
            "updatedAt": episode.created_at,
            "exclude": false,
            "manuallyVerified": false,
            "error": null,
            "format": episode.file_name().rsplit_once('.').map_or("", |(_, ending)| ending),
            "duration": seconds(episode.duration_ms.unwrap_or(0)),
            "bitRate": null,
            "codec": null,
            "channels": null,
            "chapters": [],
            "embeddedCoverArt": null,
            "metaTags": {},
            "mimeType": mime(episode),
        },
        "audioTrack": track(show, episode),
        "chapters": [],
        "duration": seconds(episode.duration_ms.unwrap_or(0)),
        "size": episode.size.unwrap_or(0),
        "addedAt": episode.created_at,
        "updatedAt": episode.created_at,
    })
}

/// A podcast as lists show it, without its episodes.
pub fn listed(show: &Show) -> Value {
    let updated = show.latest_at.unwrap_or(0).max(show.created_at);
    json!({
        "id": show.id,
        "ino": show.id,
        "oldLibraryItemId": null,
        "libraryId": LIBRARY,
        "folderId": FOLDER,
        "path": format!("/{}", show.title),
        "relPath": show.title,
        "isFile": false,
        "mtimeMs": updated,
        "ctimeMs": updated,
        "birthtimeMs": show.created_at,
        "addedAt": show.created_at,
        "updatedAt": updated,
        "isMissing": false,
        "isInvalid": false,
        "mediaType": "podcast",
        "media": {
            "id": show.id,
            "libraryItemId": show.id,
            "metadata": metadata(show),
            "coverPath": show.cover_hash.as_ref().map(|_| "cover.jpg"),
            "tags": [],
            "numEpisodes": show.episode_count,
            "autoDownloadEpisodes": false,
            "autoDownloadSchedule": null,
            "lastEpisodeCheck": show.checked_at,
            "maxEpisodesToKeep": 0,
            "maxNewEpisodesToDownload": 0,
            "size": show.size,
        },
        "numFiles": show.episode_count,
        "size": show.size,
    })
}

/// A podcast with episodes, which arrive newest first.
pub fn full(show: &Show, episodes: &[Episode]) -> Value {
    let mut value = listed(show);
    let count = episodes.len();
    value["media"]["episodes"] =
        episodes.iter().enumerate().map(|(i, e)| episode(show, e, count - i)).collect();
    value["libraryFiles"] = json!([]);
    value["lastScan"] = json!(show.checked_at);
    value["scanVersion"] = json!(API_VERSION);
    value
}

/// A podcast with one of its episodes set beside it, as shelves and the newest list have it.
pub fn with_recent(show: &Show, one: &Episode) -> Value {
    let mut value = listed(show);
    value["recentEpisode"] = episode(show, one, 1);
    value
}

pub fn session(user_id: &str, session: &Session, show: &Show, one: &Episode) -> Value {
    let mut device = session.device.clone();
    device["userId"] = json!(user_id);
    json!({
        "id": session.id,
        "userId": user_id,
        "libraryId": LIBRARY,
        "libraryItemId": show.id,
        "bookId": null,
        "episodeId": one.id,
        "mediaType": "podcast",
        "mediaMetadata": metadata(show),
        "chapters": [],
        "displayTitle": one.title,
        "displayAuthor": if show.author.is_empty() { &show.title } else { &show.author },
        "coverPath": show.cover_hash.as_ref().map(|_| "cover.jpg"),
        "duration": seconds(one.duration_ms.unwrap_or(0)),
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::podcasts::NoteRun;

    #[test]
    fn descriptions_cannot_carry_markup() {
        let run =
            |text: &str, href: Option<&str>| NoteRun { text: text.into(), href: href.map(str::to_owned) };
        let blocks = [
            NoteBlock { kind: NoteKind::Item, runs: vec![run("<img onerror=x>", None)] },
            NoteBlock {
                kind: NoteKind::Paragraph,
                runs: vec![run("a", Some("https://x/\"><b>")), run("b", Some("javascript:x"))],
            },
        ];
        assert_eq!(
            html(&blocks),
            "<ul><li>&lt;img onerror=x&gt;</li></ul>\
             <p><a href=\"https://x/&quot;&gt;&lt;b&gt;\">a</a>b</p>"
        );
    }

    #[test]
    fn dates() {
        assert_eq!(rfc2822(1_339_761_600_000), "Fri, 15 Jun 2012 12:00:00 -0000");
    }
}
