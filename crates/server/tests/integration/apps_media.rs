//! Podcasts, converted audio, smart collections and reading places as apps ask for them.
//! The shapes come from the public API documentation and from what open-source apps parse;
//! no real app has been tried against them.

use shelfphonic_server::db;
use std::io::Write;
use std::path::Path;

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};

use crate::podcasts::{Host, episodes, server_with, subscribe, wait_for_download};
use crate::s3;
use crate::support::{PASSWORD, Reply, Server, audio, epub, png};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("not text: {value}"))
}

async fn get(server: &Server, path: &str) -> Value {
    server.app(Method::GET, path, &server.admin, None).await.ok()
}

async fn status(server: &Server, method: Method, path: &str, token: &str, body: Option<Value>) -> u16 {
    server.app(method, path, token, body).await.status.as_u16()
}

/// As the native client asks: with its token, or without any.
async fn signed(server: &Server, path: &str, token: Option<&str>) -> Reply {
    let mut request = Request::get(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

/// Without a token, as a player that only has an address.
async fn bare(server: &Server, path: &str, range: Option<&str>) -> Reply {
    let mut request = Request::get(path);
    if let Some(range) = range {
        request = request.header("range", range);
    }
    server.raw(request.body(Body::empty()).unwrap()).await
}

fn play_request(extra: Value) -> Value {
    let mut body =
        json!({ "deviceInfo": { "deviceId": "d", "sdkVersion": 34 }, "mediaPlayer": "exo-player" });
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

/// A show of two episodes of real audio, and the ids: podcast, newer episode, older one.
async fn show(server: &Server, host: &Host) -> (String, String, String) {
    host.feed("/feed", &[("one", 1), ("two", 2)]);
    // Real sound, so that a downloaded copy can be measured and converted.
    for name in ["one", "two"] {
        let file = server.media(&format!("episodes/{name}.mp3"));
        audio(&file, 24, &[]);
        host.put(&format!("/{name}.mp3"), "audio/mpeg", std::fs::read(file).unwrap());
    }
    let id = subscribe(server, &host.url("/feed?key=secret"), json!({})).await;
    let list = episodes(server, &id).await;
    (id, text(&list[0]["id"]).to_owned(), text(&list[1]["id"]).to_owned())
}

#[tokio::test]
async fn podcasts_are_a_library_of_their_own() {
    let host = Host::start().await;
    let server = server_with(|_| {}).await;
    assert_eq!(get(&server, "/api/libraries").await["libraries"], json!([]));
    assert_eq!(status(&server, Method::GET, "/api/libraries/podcasts/items", &server.admin, None).await, 404);

    let (podcast, two, one) = show(&server, &host).await;
    let reader = server.user("reader", &[], false).await;
    let libraries = server.app(Method::GET, "/api/libraries?include=stats", &reader, None).await.ok();
    let library = &libraries["libraries"][0];
    assert_eq!((&library["id"], &library["mediaType"]), (&json!("podcasts"), &json!("podcast")));
    assert_eq!(library["stats"]["numAudioFiles"], 2);
    let me = server.app(Method::POST, "/api/authorize", &reader, None).await.ok();
    assert_eq!(me["userDefaultLibraryId"], "podcasts");
    assert_eq!(me["user"]["librariesAccessible"], json!(["podcasts"]));

    let items = get(&server, "/api/libraries/podcasts/items?limit=10&sort=media.metadata.title").await;
    assert_eq!((&items["total"], &items["mediaType"]), (&json!(1), &json!("podcast")));
    let listed = &items["results"][0];
    assert_eq!((&listed["mediaType"], &listed["media"]["numEpisodes"]), (&json!("podcast"), &json!(2)));
    assert_eq!(listed["media"]["metadata"]["author"], "Ann Host");
    assert_eq!(listed["media"]["autoDownloadEpisodes"], false);
    assert_eq!(get(&server, "/api/libraries/podcasts/items?filter=genres.eA").await["total"], 0);

    let full = get(&server, &format!("/api/items/{podcast}?expanded=1")).await;
    let newest = &full["media"]["episodes"][0];
    assert_eq!((&newest["id"], &newest["index"]), (&json!(two), &json!(2)));
    assert_eq!(newest["libraryItemId"], podcast.as_str());
    assert_eq!(newest["audioFile"]["ino"], two.as_str());
    assert_eq!(newest["audioTrack"]["contentUrl"], format!("/api/items/{podcast}/file/{two}"));
    assert_eq!(newest["audioTrack"]["mimeType"], "audio/mpeg");
    assert_eq!(
        (&newest["duration"], &newest["pubDate"]),
        (&json!(100.0), &json!("Mon, 02 Jun 2025 10:00:00 -0000"))
    );
    let description = text(&newest["description"]);
    assert!(description.contains("<a href=\"https://example.com/two\">link</a>"), "{description}");
    assert!(!description.contains("script") && !description.contains("javascript"), "{description}");
    // The feed's address and those of the files may be secrets.
    assert!(!full.to_string().contains("secret"), "{full}");

    let artwork = format!("/api/items/{podcast}/cover");
    assert_eq!(bare(&server, &artwork, None).await.status, 401);
    let cover = server.app(Method::GET, &artwork, &reader, None).await;
    assert_eq!(
        (cover.status.as_u16(), &cover.headers["content-type"]),
        (200, &"image/jpeg".parse().unwrap())
    );
    let batch = json!({ "libraryItemIds": [podcast] });
    let batch = server.app(Method::POST, "/api/items/batch/get", &reader, Some(batch)).await.ok();
    assert_eq!(batch["libraryItems"][0]["id"], podcast.as_str());
    let found = get(&server, "/api/libraries/podcasts/search?q=show").await;
    assert_eq!(found["podcast"][0]["libraryItem"]["id"], podcast.as_str());
    let shelves = get(&server, "/api/libraries/podcasts/personalized").await;
    assert_eq!(shelves[0]["labelStringKey"], "LabelNewestEpisodes");
    assert_eq!(shelves[0]["entities"][0]["recentEpisode"]["id"], two.as_str());
    let recent = get(&server, "/api/libraries/podcasts/recent-episodes?limit=1&page=1").await;
    assert_eq!((&recent["total"], &recent["episodes"][0]["id"]), (&json!(2), &json!(one)));
    assert_eq!(recent["episodes"][0]["podcast"]["metadata"]["title"], "The Show");

    // Listening needs no permission; keeping a copy does.
    let file = format!("/api/items/{podcast}/file/{one}");
    let part = server.app(Method::GET, &file, &reader, None).await;
    assert_eq!((part.status.as_u16(), &part.headers["content-type"]), (200, &"audio/mpeg".parse().unwrap()));
    let download = format!("{file}/download");
    assert_eq!(status(&server, Method::GET, &download, &reader, None).await, 403);
    let saved = server.app(Method::GET, &download, &server.admin, None).await;
    assert_eq!(saved.status, 200);
    assert!(text(&json!(saved.headers["content-disposition"].to_str().unwrap())).starts_with("attachment"));
    // An episode is only under its own podcast, and only for someone signed in.
    assert_eq!(
        status(&server, Method::GET, &format!("/api/items/other/file/{one}"), &reader, None).await,
        404
    );
    assert_eq!(status(&server, Method::GET, &file, "", None).await, 401);
    let wrong = format!("/api/items/other/play/{one}");
    assert_eq!(status(&server, Method::POST, &wrong, &reader, Some(play_request(json!({})))).await, 404);
}

#[tokio::test]
async fn an_episode_plays_and_keeps_its_place() {
    let host = Host::start().await;
    let server = server_with(|_| {}).await;
    let (podcast, two, one) = show(&server, &host).await;
    let reader = server.user("reader", &[], false).await;

    let start = format!("/api/items/{podcast}/play/{one}");
    let session = server.app(Method::POST, &start, &reader, Some(play_request(json!({})))).await.ok();
    let id = text(&session["id"]);
    assert_eq!((&session["mediaType"], &session["episodeId"]), (&json!("podcast"), &json!(one)));
    assert_eq!((&session["libraryItemId"], &session["playMethod"]), (&json!(podcast), &json!(0)));
    assert_eq!((&session["currentTime"], &session["duration"]), (&json!(0.0), &json!(100.0)));
    assert_eq!(session["libraryItem"]["media"]["episodes"][0]["id"], one.as_str());

    let track = format!("/public/session/{id}/track/1");
    let part = bare(&server, &track, Some("bytes=0-9")).await;
    assert_eq!((part.status.as_u16(), part.bytes.len()), (206, 10));
    assert_eq!(bare(&server, &format!("/public/session/{id}/track/2"), None).await.status, 404);

    let sync = json!({ "timeListened": 5, "currentTime": 40, "duration": 100 });
    let path = format!("/api/session/{id}/sync");
    assert_eq!(status(&server, Method::POST, &path, &reader, Some(sync.clone())).await, 200);
    // Someone else's session is not there.
    assert_eq!(status(&server, Method::POST, &path, &server.admin, Some(sync)).await, 404);
    assert_eq!(status(&server, Method::GET, &format!("/api/session/{id}"), &reader, None).await, 200);

    let progress = format!("/api/me/progress/{podcast}/{one}");
    let seen = server.app(Method::GET, &progress, &reader, None).await.ok();
    assert_eq!((&seen["currentTime"], &seen["episodeId"]), (&json!(40.0), &json!(one)));
    assert_eq!((&seen["libraryItemId"], &seen["mediaItemType"]), (&json!(podcast), &json!("podcastEpisode")));
    assert_eq!(status(&server, Method::GET, &progress, &server.admin, None).await, 404, "each their own");
    let native = server.send(Method::GET, &format!("/episodes/{one}/progress"), &reader, None).await.ok();
    assert_eq!(native["position_ms"], 40_000);
    let me = server.app(Method::GET, "/api/me", &reader, None).await.ok();
    assert_eq!(me["mediaProgress"][0]["episodeId"], one.as_str());
    let item = format!("/api/items/{podcast}?include=progress&episode={one}");
    let item = server.app(Method::GET, &item, &reader, None).await.ok();
    assert_eq!(item["userMediaProgress"]["currentTime"], 40.0);
    let started = server.app(Method::GET, "/api/me/items-in-progress", &reader, None).await.ok();
    assert_eq!(started["libraryItems"][0]["recentEpisode"]["id"], one.as_str());
    let shelves = server.app(Method::GET, "/api/libraries/podcasts/personalized", &reader, None).await.ok();
    assert_eq!(shelves[0]["labelStringKey"], "LabelContinueListening");

    let history = server.app(Method::GET, "/api/me/listening-sessions", &reader, None).await.ok();
    assert_eq!((&history["total"], &history["sessions"][0]["episodeId"]), (&json!(1), &json!(one)));
    let stats = server.app(Method::GET, "/api/me/listening-stats", &reader, None).await.ok();
    assert_eq!((&stats["totalTime"], &stats["items"][&podcast]["timeListening"]), (&json!(5.0), &json!(5)));
    assert_eq!(stats["recentSessions"][0]["displayTitle"], "Episode one");

    let close = format!("/api/session/{id}/close");
    assert_eq!(status(&server, Method::POST, &close, &reader, None).await, 200);
    assert_eq!(bare(&server, &track, None).await.status, 404);
    let again = server.app(Method::POST, &start, &reader, Some(play_request(json!({})))).await.ok();
    assert_eq!(again["currentTime"], 40.0);

    // Marked, unmarked, forgotten.
    let change = async |body: Value| status(&server, Method::PATCH, &progress, &reader, Some(body)).await;
    assert_eq!(change(json!({ "isFinished": true })).await, 200);
    let done = server.app(Method::GET, &progress, &reader, None).await.ok();
    assert_eq!((&done["isFinished"], &done["currentTime"]), (&json!(true), &json!(40.0)));
    assert_eq!(change(json!({ "isFinished": false })).await, 200);
    assert_eq!(status(&server, Method::GET, &progress, &reader, None).await, 404);
    let batch = json!([{ "libraryItemId": podcast, "episodeId": two, "currentTime": 7 }]);
    assert_eq!(
        status(&server, Method::PATCH, "/api/me/progress/batch/update", &reader, Some(batch)).await,
        200
    );
    // Apps forget by the record's id, which is the episode's.
    assert_eq!(status(&server, Method::DELETE, &format!("/api/me/progress/{two}"), &reader, None).await, 200);
    let me = server.app(Method::GET, "/api/me", &reader, None).await.ok();
    assert_eq!(me["mediaProgress"], json!([]));

    // Listened to offline, and sent twice.
    let now: i64 = db::query_scalar("SELECT CAST(unixepoch('subsec') * 1000 AS BIGINT)")
        .fetch_one(&server.inner.db.read)
        .await
        .unwrap();
    let local = json!({ "id": "4f9f0a0e-2f0e-4c11-9a5e-00000000000a", "libraryItemId": podcast, "episodeId": two,
                        "date": "2026-01-02", "currentTime": 30, "timeListening": 60,
                        "startedAt": now - 120_000, "updatedAt": now - 60_000 });
    let body = json!({ "sessions": [local] });
    for _ in 0..2 {
        let results =
            server.app(Method::POST, "/api/session/local-all", &reader, Some(body.clone())).await.ok();
        assert_eq!(results["results"][0]["success"], true);
    }
    let path = format!("/api/me/progress/{podcast}/{two}");
    assert_eq!(server.app(Method::GET, &path, &reader, None).await.ok()["currentTime"], 30.0);
    let stats = server.app(Method::GET, "/api/me/listening-stats", &reader, None).await.ok();
    assert_eq!(stats["days"]["2026-01-02"], 60);

    // Signing the device out silences its players.
    let signed_in = server.login("reader", PASSWORD).await.ok();
    let token = text(&signed_in["access_token"]);
    let live = server.app(Method::POST, &start, token, Some(play_request(json!({})))).await.ok();
    let live = format!("/public/session/{}/track/1", text(&live["id"]));
    assert_eq!(bare(&server, &live, None).await.status, 200);
    let body = json!({ "refresh_token": signed_in["refresh_token"] });
    assert_eq!(server.send(Method::POST, "/auth/logout", "", Some(body)).await.status, 204);
    assert_eq!(bare(&server, &live, None).await.status, 404);
}

/// The segments a playlist lists.
fn segments(playlist: &Reply) -> Vec<String> {
    assert_eq!(playlist.status, 200, "{}", String::from_utf8_lossy(&playlist.bytes));
    assert_eq!(playlist.headers["content-type"], "application/vnd.apple.mpegurl");
    let text = String::from_utf8(playlist.bytes.clone()).unwrap();
    assert!(text.starts_with("#EXTM3U") && text.ends_with("#EXT-X-ENDLIST\n"), "{text}");
    text.lines().filter(|l| !l.starts_with('#')).map(str::to_owned).collect()
}

/// MPEG-TS comes in packets of 188 bytes, each beginning with the same byte.
fn assert_segment(reply: &Reply) {
    assert_eq!(reply.status, 200, "{}", String::from_utf8_lossy(&reply.bytes));
    assert_eq!(reply.headers["content-type"], "video/mp2t");
    assert!(!reply.bytes.is_empty() && reply.bytes.len().is_multiple_of(188) && reply.bytes[0] == 0x47);
}

async fn playable(server: &Server, session: &Value, wanted: usize, seconds: f64) -> String {
    assert_eq!(session["playMethod"], 2, "{session}");
    let track = &session["audioTracks"][0];
    assert_eq!(track["mimeType"], "application/vnd.apple.mpegurl");
    let address = text(&track["contentUrl"]).to_owned();
    let found = segments(&bare(server, &address, None).await);
    assert_eq!(found.len(), wanted, "{found:?}");
    let folder = address.trim_end_matches("output.m3u8");
    let mut whole = Vec::new();
    for name in &found {
        let segment = bare(server, &format!("{folder}{name}"), None).await;
        assert_segment(&segment);
        whole.extend(segment.bytes);
    }
    // One after another they are the whole recording, stamped in order.
    let joined = server.media("joined.ts");
    std::fs::write(&joined, whole).unwrap();
    let probe = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(&joined)
        .output()
        .expect("these tests need FFmpeg");
    let length: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().unwrap();
    assert!((length - seconds).abs() < 1.0, "{length} instead of {seconds}");
    for name in ["seg-99.ts", "other.ts", "seg--1.ts"] {
        assert_eq!(bare(server, &format!("{folder}{name}"), None).await.status, 404, "{name}");
    }
    address
}

/// A second or more of Apple Lossless.
fn apple_lossless(path: &std::path::Path, seconds: u32) {
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=300:sample_rate=22050:duration={seconds}"))
        .args(["-c:a", "alac"])
        .arg(path)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
}

/// Two files of Apple Lossless, which many players can't play.
async fn lossless(server: &Server) -> String {
    for (name, seconds) in [("1", 14), ("2", 3)] {
        let path = server.media(&format!("lib/Ann Lee/Loss/{name}.m4a"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        apple_lossless(&path, seconds);
    }
    let library = server.library("Books", "lib").await;
    let items = get(server, &format!("/api/libraries/{library}/items")).await;
    text(&items["results"][0]["id"]).to_owned()
}

#[tokio::test]
async fn a_player_that_cannot_play_a_file_gets_it_converted() {
    let server = Server::new().await;
    let item = lossless(&server).await;
    let start = format!("/api/items/{item}/play");
    let play = async |extra: Value| {
        server.app(Method::POST, &start, &server.admin, Some(play_request(extra))).await.ok()
    };

    for extra in [
        json!({}),
        json!({ "forceDirectPlay": true, "supportedMimeTypes": ["audio/mpeg"] }),
        json!({ "supportedMimeTypes": ["audio/mpeg", "audio/mp4"] }),
    ] {
        let session = play(extra).await;
        assert_eq!(session["playMethod"], 0);
        assert!(text(&session["audioTracks"][0]["contentUrl"]).starts_with("/api/items/"));
    }

    // Two segments for the first file, one for the second.
    let lacking = play(json!({ "supportedMimeTypes": ["audio/mpeg"] })).await;
    playable(&server, &lacking, 3, 17.0).await;
    // As the official app does after a failure.
    let forced = play(json!({ "forceTranscode": true, "forceDirectPlay": false })).await;
    let address = playable(&server, &forced, 3, 17.0).await;
    let close = format!("/api/session/{}/close", text(&forced["id"]));
    assert_eq!(status(&server, Method::POST, &close, &server.admin, None).await, 200);
    assert_eq!(bare(&server, &address, None).await.status, 404);
    assert_eq!(bare(&server, &address.replace("output.m3u8", "seg-0.ts"), None).await.status, 404);
    assert_eq!(bare(&server, "/public/session/nothing/hls/output.m3u8", None).await.status, 404);
}

#[tokio::test]
async fn a_signed_in_player_gets_a_converted_playlist_to_seek_in() {
    let server = Server::new().await;
    lossless(&server).await;
    let works = server.get("/works").await.ok();
    let work = server.get(&format!("/works/{}", text(&works["items"][0]["id"]))).await.ok();
    let file = text(&work["editions"][0]["files"][0]["id"]).to_owned();
    let base = format!("/api/v1/files/{file}/hls");

    let list = signed(&server, &format!("{base}/output.m3u8"), Some(&server.admin)).await;
    assert_eq!(list.status, 200);
    let list = String::from_utf8(list.bytes).unwrap();
    let names: Vec<&str> = list.lines().filter(|l| l.ends_with(".ts")).collect();
    assert_eq!(names.len(), 2, "{list}");
    for name in names {
        let segment = signed(&server, &format!("{base}/{name}"), Some(&server.admin)).await;
        assert_segment(&segment);
    }
    assert_eq!(signed(&server, &format!("{base}/seg-9.ts"), Some(&server.admin)).await.status, 404);
    assert_eq!(signed(&server, &format!("{base}/anything"), Some(&server.admin)).await.status, 404);
    assert_eq!(signed(&server, &format!("{base}/output.m3u8"), None).await.status, 401);
}

#[tokio::test]
async fn a_book_in_a_bucket_is_converted_from_a_copy() {
    let (bucket, endpoint) = s3::Bucket::start().await;
    for (name, seconds) in [("1", 14), ("2", 3)] {
        bucket.put(&format!("audio/Ann Lee/Loss/{name}.m4a"), |path| apple_lossless(path, seconds));
    }
    let server = s3::server().await;
    let body = json!({ "name": "Remote", "s3": s3::settings(&endpoint) });
    let library = text(&server.post("/libraries", body).await.ok()["id"]).to_owned();
    s3::scanned(&server).await;
    let items = get(&server, &format!("/api/libraries/{library}/items")).await;
    let start = format!("/api/items/{}/play", text(&items["results"][0]["id"]));

    let forced = play_request(json!({ "forceTranscode": true }));
    let session = server.app(Method::POST, &start, &server.admin, Some(forced.clone())).await.ok();
    playable(&server, &session, 3, 17.0).await;

    // The web player's conversion takes the same copy, so each file was fetched once in all.
    let work = server.only_work().await;
    let file = text(&work["editions"][0]["files"][0]["id"]).to_owned();
    let whole = server.get(&format!("/files/{file}/converted")).await;
    assert_eq!(whole.headers["content-type"], "audio/mpeg");
    let mut fetched = bucket.whole_reads();
    fetched.sort();
    fetched.dedup();
    assert_eq!((bucket.whole_reads().len(), fetched.len()), (2, 2), "{fetched:?}");

    // A copy that could never fit is not promised.
    let server = server
        .restart(|c| {
            c.outbound_allow = vec!["127.0.0.1".into(), String::new()];
            c.cache_mb = 0;
        })
        .await;
    assert_eq!(status(&server, Method::POST, &start, &server.admin, Some(forced)).await, 400);
}

#[tokio::test]
async fn conversion_that_is_off_says_so() {
    let mut server = Server::fresh(|config| config.max_transcodes = 0).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    let item = lossless(&server).await;
    let start = format!("/api/items/{item}/play");
    let forced = play_request(json!({ "forceTranscode": true }));
    assert_eq!(status(&server, Method::POST, &start, &server.admin, Some(forced)).await, 400);
    let lacking = play_request(json!({ "supportedMimeTypes": ["audio/mpeg"] }));
    let session = server.app(Method::POST, &start, &server.admin, Some(lacking)).await.ok();
    assert_eq!(session["playMethod"], 0, "better the file as it is than nothing");
}

#[tokio::test]
async fn a_downloaded_episode_can_be_converted() {
    let host = Host::start().await;
    let server = server_with(|_| {}).await;
    let (podcast, _, one) = show(&server, &host).await;
    let start = format!("/api/items/{podcast}/play/{one}");
    let forced = play_request(json!({ "forceTranscode": true }));
    // Without a copy it is converted as it is read from the publisher.
    let session = server.app(Method::POST, &start, &server.admin, Some(forced.clone())).await.ok();
    assert!((session["duration"].as_f64().unwrap() - 24.0).abs() < 1.0, "{}", session["duration"]);
    playable(&server, &session, 3, 24.0).await;

    assert_eq!(server.post(&format!("/episodes/{one}/download"), json!({})).await.status, 202);
    wait_for_download(&server, &one, "done").await;
    let session = server.app(Method::POST, &start, &server.admin, Some(forced)).await.ok();
    // The feed said 100 seconds. The copy has 24, which is what counts.
    assert!((session["duration"].as_f64().unwrap() - 24.0).abs() < 1.0, "{}", session["duration"]);
    playable(&server, &session, 3, 24.0).await;

    // A signed-in player asks for the same by the episode's id.
    let native = format!("/api/v1/episodes/{one}/hls/output.m3u8");
    let list = signed(&server, &native, Some(&server.admin)).await;
    assert_eq!(list.status, 200);
    assert!(String::from_utf8(list.bytes).unwrap().contains("end-2.ts"));
    let segment = native.replace("output.m3u8", "seg-0.ts");
    assert_segment(&signed(&server, &segment, Some(&server.admin)).await);
}

fn cbz(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for page in 1..=4 {
        zip.start_file(format!("{page}.png"), zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&png(100, 150)).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn reading_places_reach_apps() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let server = Server::new().await;
    audio(&server.media("lib/Ann Lee/Both/1.mp3"), 4, &[("album", "Both"), ("artist", "Ann Lee")]);
    epub(&server.media("lib/Ann Lee/Both/Both.epub"), "Both", "Ann Lee");
    cbz(&server.media("lib/Bo/Comic/Comic.cbz"));
    let library = server.library("Books", "lib").await;
    let reader = server.user("reader", &[&library], false).await;
    let items = get(&server, &format!("/api/libraries/{library}/items")).await;
    let of = |title: &str| {
        let items = items["results"].as_array().unwrap();
        let found = items.iter().find(|i| i["media"]["metadata"]["title"] == title);
        text(&found.unwrap_or_else(|| panic!("no {title} in {items:?}"))["id"]).to_owned()
    };
    let (both, comic) = (of("Both"), of("Comic"));
    let ebook_of = async |item: &str| {
        let work: String = db::query_scalar("SELECT work_id FROM editions WHERE id = ?")
            .bind(item)
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap();
        let work = server.get(&format!("/works/{work}")).await.ok();
        let editions = work["editions"].as_array().unwrap().clone();
        text(&editions.iter().find(|e| e["kind"] == "ebook").unwrap()["id"]).to_owned()
    };
    let read = async |edition: &str, token: &str, location: &str, fraction: f64| {
        let body = json!({ "location": location, "fraction": fraction });
        server.send(Method::PUT, &format!("/editions/{edition}/reading"), token, Some(body)).await.ok();
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}/socket.io/?EIO=4&transport=websocket", listener.local_addr().unwrap());
    let router = server.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let (mut socket, _) = tokio_tungstenite::connect_async(&address).await.unwrap();
    for message in ["40".to_owned(), format!("42{}", json!(["auth", reader]))] {
        socket.send(Message::text(message)).await.unwrap();
    }
    // The greeting, the connection and the signed-in user.
    for _ in 0..3 {
        socket.next().await.unwrap().unwrap();
    }

    read(&ebook_of(&both).await, &reader, "2:150", 0.4).await;
    let news = tokio::time::timeout(std::time::Duration::from_secs(30), socket.next()).await;
    let news = news.expect("nothing arrived").unwrap().unwrap().into_text().unwrap();
    let news: Value = serde_json::from_str(&news[2..]).unwrap();
    assert_eq!(news[0], "user_item_progress_updated");
    assert_eq!(
        (&news[1]["data"]["libraryItemId"], &news[1]["data"]["ebookProgress"]),
        (&json!(both), &json!(0.4))
    );
    read(&ebook_of(&comic).await, &reader, "3", 0.5).await;

    let of_reader = async |path: String| server.app(Method::GET, &path, &reader, None).await;
    let seen = of_reader(format!("/api/me/progress/{both}")).await.ok();
    // An EPUB place is in this server's own terms, so only how far is said.
    assert_eq!((&seen["ebookProgress"], &seen["ebookLocation"]), (&json!(0.4), &Value::Null));
    assert_eq!((&seen["currentTime"], &seen["isFinished"]), (&json!(0.0), &json!(false)));
    let seen = of_reader(format!("/api/me/progress/{comic}")).await.ok();
    assert_eq!((&seen["ebookProgress"], &seen["ebookLocation"]), (&json!(0.5), &json!("3")));
    let me = of_reader("/api/me".into()).await.ok();
    assert_eq!(me["mediaProgress"].as_array().unwrap().len(), 2);
    let item = of_reader(format!("/api/items/{comic}?include=progress")).await.ok();
    assert_eq!(item["userMediaProgress"]["ebookLocation"], "3");

    // Listening and reading share the record.
    let listen = json!({ "position_ms": 2000 });
    server.send(Method::PUT, &format!("/editions/{both}/progress"), &reader, Some(listen)).await.ok();
    let seen = of_reader(format!("/api/me/progress/{both}")).await.ok();
    assert_eq!((&seen["currentTime"], &seen["ebookProgress"]), (&json!(2.0), &json!(0.4)));

    // Pages travel in both directions. Clearing the combined record is still ambiguous.
    let path = format!("/api/me/progress/{comic}");
    let turn = json!({ "ebookLocation": "4", "ebookProgress": 0.75 });
    assert_eq!(status(&server, Method::PATCH, &path, &reader, Some(turn.clone())).await, 200);
    let web = format!("/editions/{comic}/reading");
    let page = server.send(Method::GET, &web, &reader, None).await.ok();
    assert_eq!((&page["location"], &page["fraction"]), (&json!("4"), &json!(0.75)));
    let stale = json!({ "ebookLocation": "1", "ebookProgress": 0, "lastUpdate": 1 });
    assert_eq!(status(&server, Method::PATCH, &path, &reader, Some(stale)).await, 200);
    let tied = json!({ "ebookLocation": "2", "ebookProgress": 0.25, "lastUpdate": page["updated_at"] });
    assert_eq!(status(&server, Method::PATCH, &path, &reader, Some(tied)).await, 200);
    assert_eq!(of_reader(path.clone()).await.ok()["ebookLocation"], "4");
    for bad in [
        json!({ "ebookLocation": "5", "ebookProgress": 0.5 }),
        json!({ "ebookLocation": "0", "ebookProgress": 0.5 }),
        json!({ "ebookLocation": "3", "ebookProgress": 1.5 }),
        json!({ "ebookLocation": "3" }),
        json!({ "ebookProgress": 0.5 }),
    ] {
        assert_eq!(status(&server, Method::PATCH, &path, &reader, Some(bad)).await, 400);
    }
    assert_eq!(server.send(Method::GET, &web, &reader, None).await.ok(), page);
    assert_eq!(status(&server, Method::DELETE, &path, &reader, None).await, 400);

    // The recording's id selects the first ebook. An EPUB CFI survives for other apps,
    // while the web reader receives a fraction and the recording stays at two seconds.
    let cfi = "epubcfi(/6/2[ch]!/4/2/1:2)";
    let book_path = format!("/api/me/progress/{both}");
    let batch = json!([
        {"libraryItemId": both, "ebookLocation": cfi, "ebookProgress": 0.62},
        {"libraryItemId": comic, "ebookLocation": "1", "ebookProgress": 0}
    ]);
    assert_eq!(
        status(&server, Method::PATCH, "/api/me/progress/batch/update", &reader, Some(batch)).await,
        200
    );
    assert_eq!(of_reader(path.clone()).await.ok()["ebookLocation"], "1");
    let seen = of_reader(book_path.clone()).await.ok();
    assert_eq!((&seen["currentTime"], &seen["ebookLocation"]), (&json!(2.0), &json!(cfi)));
    let ebook = ebook_of(&both).await;
    let position = format!("/editions/{ebook}/reading");
    let saved = server.send(Method::GET, &position, &reader, None).await.ok();
    assert_eq!(saved["location"], "~0.62000000");
    assert_eq!(saved["fraction"], 0.62);
    for bad in [
        json!({"ebookLocation": "1:2", "ebookProgress": 0.2}),
        json!({"ebookLocation": "epubcfi(/6/<tag>)", "ebookProgress": 0.2}),
        json!({"ebookLocation": format!("epubcfi(/6/{})", "2".repeat(1024)), "ebookProgress": 0.2}),
        json!({"ebookLocation": cfi, "ebookProgress": 0.2, "currentTime": 3}),
    ] {
        assert_eq!(status(&server, Method::PATCH, &book_path, &reader, Some(bad)).await, 400);
    }
    assert_eq!(of_reader(book_path.clone()).await.ok(), seen);
    read(&ebook, &reader, "1:30", 0.25).await;
    let seen = of_reader(book_path).await.ok();
    assert_eq!((&seen["ebookLocation"], &seen["ebookProgress"]), (&Value::Null, &json!(0.25)));
    assert_eq!(seen["currentTime"], 2.0);

    // Each person's own, and gone with the access to the library.
    assert_eq!(status(&server, Method::GET, &path, &server.admin, None).await, 404);
    let users = server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap();
    let change = json!({ "library_ids": [] });
    server.patch(&format!("/users/{}", text(&user["id"])), change).await.ok();
    assert_eq!(status(&server, Method::GET, &path, &reader, None).await, 404);
    assert_eq!(status(&server, Method::PATCH, &path, &reader, Some(turn)).await, 404);
}

#[tokio::test]
async fn an_app_can_start_a_pdf_and_rewind_despite_a_fast_clock() {
    let server = Server::new().await;
    let path = server.media("lib/Ann/Field.pdf");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"%PDF-1.4\n%%EOF").unwrap();
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    let id = text(&work["editions"][0]["id"]);
    let path = format!("/api/me/progress/{id}");
    let last_page = json!({"ebookLocation": "10", "ebookProgress": 1, "lastUpdate": 1});
    assert_eq!(status(&server, Method::PATCH, &path, &server.admin, Some(last_page)).await, 200);
    assert_eq!(get(&server, &path).await["isFinished"], false);
    let report =
        json!({"ebookLocation": "10", "ebookProgress": 1, "isFinished": true, "lastUpdate": i64::MAX});
    assert_eq!(status(&server, Method::PATCH, &path, &server.admin, Some(report)).await, 200);
    let finished = get(&server, &path).await;
    assert_eq!(finished["isFinished"], true);
    assert!(finished["lastUpdate"].as_i64().unwrap() < i64::MAX);
    let revisit = json!({"ebookLocation": "3", "ebookProgress": 0.3});
    assert_eq!(status(&server, Method::PATCH, &path, &server.admin, Some(revisit)).await, 200);
    let revisited = get(&server, &path).await;
    assert_eq!(revisited["ebookLocation"], "3");
    assert_eq!(revisited["isFinished"], true);
    assert_eq!(revisited["finishedAt"], finished["finishedAt"]);
    let rewind = json!({"ebookLocation": "2", "ebookProgress": 0.2, "isFinished": false});
    assert_eq!(status(&server, Method::PATCH, &path, &server.admin, Some(rewind)).await, 200);
    let moved = get(&server, &path).await;
    assert_eq!((&moved["ebookLocation"], &moved["isFinished"]), (&json!("2"), &json!(false)));
    let web = server.get(&format!("/editions/{id}/reading")).await.ok();
    assert_eq!((&web["location"], &web["fraction"]), (&json!("2"), &json!(0.2)));
}

#[tokio::test]
async fn smart_collections_show_as_collections_that_cannot_be_changed() {
    let server = Server::new().await;
    let tags = |album, genre| [("album", album), ("artist", "Ann Lee"), ("genre", genre)];
    audio(&server.media("lib/Ann Lee/One/1.mp3"), 2, &tags("One", "Fantasy"));
    audio(&server.media("lib/Ann Lee/Two/1.mp3"), 2, &tags("Two", "Horror"));
    let library = server.library("Books", "lib").await;
    let rules = |genre: &str| json!({ "match": "all", "conditions": [{ "field": "genre", "op": "is", "value": genre }] });
    let make = async |name: &str, genre: &str, shared: bool| {
        let body = json!({ "library_id": library, "name": name, "shared": shared, "rules": rules(genre) });
        text(&server.post("/smart-collections", body).await.ok()["id"]).to_owned()
    };
    let shared = make("Dragons", "Fantasy", true).await;
    make("Mine", "Horror", false).await;
    make("Nothing yet", "Poetry", true).await;

    let all = get(&server, "/api/collections").await;
    let names: Vec<&str> = all["collections"].as_array().unwrap().iter().map(|c| text(&c["name"])).collect();
    assert_eq!(names, ["Dragons", "Mine"]);
    let path = format!("/api/libraries/{library}/collections");
    let page = get(&server, &format!("{path}?limit=1&page=1")).await;
    assert_eq!((&page["total"], &page["results"][0]["name"]), (&json!(2), &json!("Mine")));
    let one = get(&server, &format!("/api/collections/{shared}")).await;
    assert_eq!(one["books"][0]["media"]["metadata"]["title"], "One");
    assert!(one["books"][0]["media"]["tracks"].is_array());

    // Real collections still work, and come first.
    let item = text(&one["books"][0]["id"]).to_owned();
    let new = json!({ "libraryId": library, "name": "By hand", "books": [item] });
    let made = server.app(Method::POST, "/api/collections", &server.admin, Some(new)).await.ok();
    let page = get(&server, &path).await;
    assert_eq!((&page["total"], &page["results"][0]["id"]), (&json!(3), &made["id"]));

    for (method, address) in [
        (Method::PATCH, format!("/api/collections/{shared}")),
        (Method::DELETE, format!("/api/collections/{shared}")),
        (Method::DELETE, format!("/api/collections/{shared}/book/{item}")),
    ] {
        let body = Some(json!({ "name": "x" }));
        assert_eq!(
            status(&server, method.clone(), &address, &server.admin, body).await,
            400,
            "{method} {address}"
        );
    }

    let reader = server.user("reader", &[&library], false).await;
    let seen = server.app(Method::GET, "/api/collections", &reader, None).await.ok();
    assert_eq!(seen["collections"].as_array().unwrap().len(), 2, "a private one stays private");
    let outsider = server.user("outsider", &[], false).await;
    assert_eq!(
        server.app(Method::GET, "/api/collections", &outsider, None).await.ok()["collections"],
        json!([])
    );
    let single = format!("/api/collections/{shared}");
    assert_eq!(status(&server, Method::GET, &single, &outsider, None).await, 404);
}

#[tokio::test]
async fn an_episode_counts_towards_what_plays_at_once() {
    let host = Host::start().await;
    let server = server_with(|_| {}).await;
    let (podcast, two, one) = show(&server, &host).await;
    let reader = server.user("reader", &[], false).await;
    let second = server.login("reader", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    server.patch(&format!("/users/{id}"), json!({ "max_streams": 1 })).await.ok();

    let start = format!("/api/items/{podcast}/play/{one}");
    let session = server.app(Method::POST, &start, &reader, Some(play_request(json!({})))).await.ok();
    let track = format!("/public/session/{}/track/1", text(&session["id"]));
    assert_eq!(bare(&server, &track, Some("bytes=0-9")).await.status, 206);
    // Not this episode elsewhere, nor another one, by any of the ways to ask.
    let other = format!("/episodes/{two}/stream");
    server.send(Method::GET, &other, &second, None).await.fails(409, "stream_limit");
    let beat = format!("/streams/{two}");
    let playing = Some(json!({ "playing": true }));
    server.send(Method::PUT, &beat, &second, playing.clone()).await.fails(409, "stream_limit");
    let elsewhere = format!("/api/items/{podcast}/play/{two}");
    let status = status(&server, Method::POST, &elsewhere, &second, Some(play_request(json!({})))).await;
    assert_eq!(status, 409);
    server.send(Method::PUT, &beat, &reader, Some(json!({ "playing": false }))).await;
    server.send(Method::PUT, "/streams/nothing", &reader, playing).await.fails(404, "episode_not_found");
    // Saving a copy is not playing, for those who may download, and only for them.
    let keep = format!("/episodes/{two}/stream?keep=true");
    server.send(Method::GET, &keep, &second, None).await.fails(403, "forbidden");
    server.patch(&format!("/users/{id}"), json!({ "can_download": true })).await.ok();
    let claim = Some(json!({ "playing": true }));
    server.send(Method::PUT, &format!("/streams/{one}"), &reader, claim).await;
    assert_eq!(server.send(Method::GET, &keep, &second, None).await.status, 200);
    server.send(Method::GET, &other, &second, None).await.fails(409, "stream_limit");
}
