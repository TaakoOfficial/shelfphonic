//! Audiobook tools, with real FFmpeg.

use shelfphonic_server::db;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::support::{PASSWORD, Server, audio, epub, png};

/// A second or more of real audio, with whatever else FFmpeg is told.
fn make(path: &Path, seconds: u32, args: &[&str]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=300:sample_rate=22050:duration={seconds}"))
        .args(args)
        .arg(path)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
}

fn probe(path: &Path) -> Value {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"])
        .arg(path)
        .output()
        .expect("these tests need FFprobe");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Every file below a folder and what is in it, to prove that nothing was touched.
fn contents(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = path.metadata().unwrap().modified().unwrap();
                found.insert(path.clone(), (std::fs::read(&path).unwrap(), modified));
            }
        }
    }
    found
}

/// Three tracks of 2, 3 and 4 seconds, with a cover beside them.
async fn three_tracks(server: &Server) -> (String, Value) {
    let folder = "lib/Ann Author/Three";
    for (n, seconds) in [(1, 2), (2, 3), (3, 4)] {
        audio(
            &server.media(&format!("{folder}/{n}.mp3")),
            seconds,
            &[("title", &format!("Part {n}")), ("album", "Three Parts"), ("track", &n.to_string())],
        );
    }
    std::fs::write(server.media(&format!("{folder}/cover.png")), png(300, 300)).unwrap();
    let library = server.library("Books", "lib").await;
    let work = server.only_work().await;
    (library, work)
}

fn edition(work: &Value) -> String {
    work["editions"][0]["id"].as_str().unwrap().to_owned()
}

async fn view(server: &Server, edition: &str) -> Value {
    server.get(&format!("/editions/{edition}/audio")).await.ok()
}

async fn finished(server: &Server, job: &str) -> Value {
    for _ in 0..2400 {
        let job = server.get(&format!("/audio-jobs/{job}")).await.ok();
        if !matches!(job["state"].as_str(), Some("queued" | "running")) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the job did not finish: {}", server.get(&format!("/audio-jobs/{job}")).await.ok());
}

async fn start(server: &Server, edition: &str, body: Value) -> String {
    let job = server.post(&format!("/editions/{edition}/audio-jobs"), body).await.ok();
    job["id"].as_str().unwrap().to_owned()
}

async fn run(server: &Server, edition: &str, body: Value) -> Value {
    let id = start(server, edition, body).await;
    finished(server, &id).await
}

/// The one folder a job published into.
fn published(server: &Server) -> PathBuf {
    let only = |folder: PathBuf| {
        let mut inside: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| !p.file_name().unwrap().to_str().unwrap().starts_with('.'))
            .collect();
        assert_eq!(inside.len(), 1, "{inside:?}");
        inside.remove(0)
    };
    only(only(server.data().join("output")))
}

fn nothing_left_over(server: &Server) {
    let staging = server.data().join("output/.shelfphonic-staging");
    if staging.exists() {
        assert_eq!(std::fs::read_dir(staging).unwrap().count(), 0);
    }
}

fn starts(chapters: &Value) -> Vec<(String, i64)> {
    chapters
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["title"].as_str().unwrap().to_owned(), c["start_ms"].as_i64().unwrap()))
        .collect()
}

fn near(actual: i64, expected: i64) {
    assert!((actual - expected).abs() <= 150, "{actual} is not near {expected}");
}

#[tokio::test]
async fn edited_chapters_survive_scans_and_can_be_restored() {
    let server = Server::new().await;
    let (library, work) = three_tracks(&server).await;
    let edition = edition(&work);
    let before = view(&server, &edition).await;
    assert_eq!(before["chapters"].as_array().unwrap().len(), 3);
    assert_eq!(before["issues"], json!([]));
    assert_eq!(before["chapters_locked"], false);
    let original = contents(&server.media("lib"));

    // Renamed, retimed, one removed and one added.
    let body = json!({ "chapters": [
        { "title": "Opening", "start_ms": 0, "end_ms": 1500 },
        { "title": "Added", "start_ms": 1500 },
        { "title": "Rest", "start_ms": 6000, "end_ms": 7000 },
    ]});
    let after = server.put(&format!("/editions/{edition}/chapters"), body).await.ok();
    assert_eq!(after["chapters_locked"], true);
    assert_eq!(after["chapters"][1]["end_ms"], 6000);
    assert_eq!(after["issues"][0]["code"], "gap", "{after}");

    let job = server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(job["state"], "completed");
    let kept = server.only_work().await;
    assert_eq!(kept["editions"][0]["chapters"][0]["title"], "Opening");
    assert_eq!(kept["editions"][0]["locked_fields"], json!(["chapters"]));

    for bad in [
        json!([{ "title": "", "start_ms": 0 }]),
        json!([{ "title": "a", "start_ms": 0, "end_ms": 99_000_000 }]),
        json!([{ "title": "a", "start_ms": 0, "end_ms": 4000 }, { "title": "b", "start_ms": 3000 }]),
    ] {
        let path = format!("/editions/{edition}/chapters");
        server.put(&path, json!({ "chapters": bad })).await.fails(422, "invalid_chapters");
    }

    let job = run(&server, &edition, json!({ "kind": "restore_chapters" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    let restored = view(&server, &edition).await;
    assert_eq!(restored["chapters_locked"], false);
    assert_eq!(starts(&restored["chapters"]), starts(&before["chapters"]));
    assert_eq!(contents(&server.media("lib")), original);
}

#[tokio::test]
async fn a_chosen_track_order_survives_scans() {
    let server = Server::new().await;
    let (library, work) = three_tracks(&server).await;
    let edition = edition(&work);
    let files = view(&server, &edition).await["files"].clone();
    let id = |n: usize| files[n]["id"].as_str().unwrap().to_owned();
    let path = format!("/editions/{edition}/track-order");

    server.put(&path, json!({ "file_ids": [id(0), id(1)] })).await.fails(409, "tracks_changed");
    server.put(&path, json!({ "file_ids": [id(0), id(1), id(1)] })).await.fails(409, "tracks_changed");
    server.put(&path, json!({ "file_ids": [id(0), id(1), "other"] })).await.fails(409, "tracks_changed");

    let after = server.put(&path, json!({ "file_ids": [id(2), id(0), id(1)] })).await.ok();
    assert_eq!(after["track_order_locked"], true);
    let names = |v: &Value| {
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&after), ["3.mp3", "1.mp3", "2.mp3"]);
    // Chapters went with their files.
    let chapters = starts(&after["chapters"]);
    assert_eq!(chapters.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["Part 3", "Part 1", "Part 2"]);
    near(chapters[1].1, 4000);

    // A full scan keeps the order, and a new file goes to the end.
    audio(&server.media("lib/Ann Author/Three/0.mp3"), 1, &[("title", "New"), ("track", "9")]);
    let job = server.scan_with(&library, json!({ "full": true })).await;
    assert_eq!(job["state"], "completed");
    let scanned = view(&server, &edition).await;
    assert_eq!(names(&scanned), ["3.mp3", "1.mp3", "2.mp3", "0.mp3"]);
    assert_eq!(
        starts(&scanned["chapters"]).iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
        ["Part 3", "Part 1", "Part 2", "New"]
    );

    let job = run(&server, &edition, json!({ "kind": "restore_tracks" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    let restored = view(&server, &edition).await;
    assert_eq!(restored["track_order_locked"], false);
    assert_eq!(names(&restored), ["1.mp3", "2.mp3", "3.mp3", "0.mp3"]);
}

#[tokio::test]
async fn combines_tracks_into_one_book_and_leaves_the_originals() {
    let server = Server::new().await;
    let (_, work) = three_tracks(&server).await;
    let edition = edition(&work);
    // Titles that would add lines or keys to what FFmpeg reads.
    let hostile = "Two = 2; #\\ [CHAPTER]";
    let body = json!({ "chapters": [
        { "title": "One", "start_ms": 0 },
        { "title": hostile, "start_ms": 2000 },
        { "title": "Three", "start_ms": 5000 },
    ]});
    server.put(&format!("/editions/{edition}/chapters"), body).await.ok();
    server
        .patch(
            &format!("/works/{}", work["id"].as_str().unwrap()),
            json!({ "title": "../../Out: A \"Book\"" }),
        )
        .await
        .ok();
    server.patch(&format!("/editions/{edition}"), json!({ "narrators": ["Nora Reader"] })).await.ok();
    let original = contents(&server.media("lib"));

    let job = run(&server, &edition, json!({ "kind": "combine", "normalise": true })).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(job["progress"], 1000);
    assert_eq!(contents(&server.media("lib")), original);
    nothing_left_over(&server);

    let folder = published(&server);
    // Nothing escaped the output folder, whatever the title said.
    assert!(folder.starts_with(server.data().join("output")));
    let file = folder.join(job["files"][0]["name"].as_str().unwrap());
    assert_eq!(file.extension().unwrap(), "m4b");
    assert!(job["files"][0].get("path").is_none(), "{job}");
    let made = probe(&file);
    let tags = &made["format"]["tags"];
    assert_eq!(tags["title"], "../../Out: A \"Book\"");
    assert_eq!(tags["artist"], "Ann Author");
    assert_eq!(tags["composer"], "Nora Reader");
    let chapters = made["chapters"].as_array().unwrap();
    let titles: Vec<_> = chapters.iter().map(|c| c["tags"]["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["One", hostile, "Three"]);
    let at = |c: &Value| (c["start_time"].as_str().unwrap().parse::<f64>().unwrap() * 1000.0) as i64;
    near(at(&chapters[1]), 2000);
    near(at(&chapters[2]), 5000);
    let streams = made["streams"].as_array().unwrap();
    assert!(streams.iter().any(|s| s["codec_name"] == "aac"));
    assert!(streams.iter().any(|s| s["disposition"]["attached_pic"] == 1), "no cover");
    let length: f64 = made["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((8.8..9.3).contains(&length), "{length}");

    let path = format!("/audio-jobs/{}/files/0", job["id"].as_str().unwrap());
    let download = server.get(&path).await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.headers["content-type"], "audio/mp4");
    assert_eq!(download.bytes, std::fs::read(&file).unwrap());
    server
        .get(&format!("/audio-jobs/{}/files/1", job["id"].as_str().unwrap()))
        .await
        .fails(404, "file_not_found");

    // A second run makes a second book; the first stays.
    let kept = std::fs::read(&file).unwrap();
    let again = run(&server, &edition, json!({ "kind": "combine", "bitrate_kbps": 48 })).await;
    assert_eq!(again["state"], "completed", "{again}");
    assert_eq!(std::fs::read(&file).unwrap(), kept);

    // A tampered record cannot make the server send anything outside the output folder.
    db::query("UPDATE audio_jobs SET outputs = ? WHERE id = ?")
        .bind(r#"[{"name":"x.m4b","size":1,"path":"../signing.key"}]"#)
        .bind(job["id"].as_str().unwrap())
        .execute(&server.inner.db.write)
        .await
        .unwrap();
    let escaped = server.get(&path).await;
    assert_ne!(escaped.status, StatusCode::OK);
}

#[tokio::test]
async fn combines_wma_but_writes_no_details_into_it() {
    let server = Server::new().await;
    for track in [1, 2] {
        audio(&server.media(&format!("lib/Ann Author/Old/{track}.wma")), 2, &[("album", "Old")]);
    }
    server.library("Books", "lib").await;
    let id = edition(&server.only_work().await);

    let job = run(&server, &id, json!({ "kind": "combine" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    let made = probe(&published(&server).join(job["files"][0]["name"].as_str().unwrap()));
    assert_eq!(made["streams"][0]["codec_name"], "aac");

    let job = run(&server, &id, json!({ "kind": "embed" })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job["error"].as_str().unwrap().contains("Nothing can be written into 1.wma"), "{job}");
}

/// What the tools make is read back by a scan the way it was meant.
#[tokio::test]
async fn a_combined_book_scans_as_the_same_book() {
    let server = Server::new().await;
    let (_, work) = three_tracks(&server).await;
    let job = run(&server, &edition(&work), json!({ "kind": "combine" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    let file = published(&server).join(job["files"][0]["name"].as_str().unwrap());
    std::fs::create_dir_all(server.media("again/Ann Author/Three")).unwrap();
    std::fs::copy(file, server.media("again/Ann Author/Three/book.m4b")).unwrap();
    server.library("Again", "again").await;
    let works = server.works("sort=added&order=desc").await;
    let again = server.get(&format!("/works/{}", works[0]["id"].as_str().unwrap())).await.ok();
    assert_eq!(again["title"], "Three Parts");
    let chapters = starts(&again["editions"][0]["chapters"]);
    assert_eq!(chapters.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["Part 1", "Part 2", "Part 3"]);
}

#[tokio::test]
async fn writes_details_into_copies_of_every_format() {
    let server = Server::new().await;
    let folder = "lib/Ann Author/Mixed";
    make(&server.media(&format!("{folder}/1.mp3")), 1, &["-metadata", "genre=Kept"]);
    make(&server.media(&format!("{folder}/2.m4a")), 1, &["-c:a", "aac"]);
    make(&server.media(&format!("{folder}/3.flac")), 1, &[]);
    make(&server.media(&format!("{folder}/4.ogg")), 1, &["-c:a", "libvorbis"]);
    make(&server.media(&format!("{folder}/5.opus")), 1, &["-c:a", "libopus"]);
    make(&server.media(&format!("{folder}/6.wav")), 1, &[]);
    make(&server.media(&format!("{folder}/7.aac")), 2, &["-c:a", "aac"]);
    std::fs::write(server.media(&format!("{folder}/cover.png")), png(300, 300)).unwrap();
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    let original = contents(&server.media("lib"));
    let id = edition(&work);

    let job = run(&server, &id, json!({ "kind": "embed" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(contents(&server.media("lib")), original);
    let out = published(&server);
    let names: Vec<_> =
        job["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["1.mp3", "2.m4a", "3.flac", "4.ogg", "5.opus", "6.wav", "7.m4a"]);
    for (index, name) in names.iter().enumerate() {
        let made = probe(&out.join(name));
        let stream = &made["streams"][0];
        let tags: BTreeMap<String, String> = [&made["format"]["tags"], &stream["tags"]]
            .iter()
            .filter_map(|t| t.as_object())
            .flatten()
            .map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap_or_default().to_owned()))
            .collect();
        assert_eq!(tags.get("album").map(String::as_str), Some(work["title"].as_str().unwrap()), "{name}");
        assert_eq!(tags.get("artist").map(String::as_str), Some("Ann Author"), "{name}");
        // WAV has no place for a track number out of how many.
        if !name.ends_with(".wav") {
            assert_eq!(tags.get("track"), Some(&format!("{}/7", index + 1)), "{name}");
        }
        let picture =
            made["streams"].as_array().unwrap().iter().any(|s| s["disposition"]["attached_pic"] == 1);
        assert_eq!(picture, !matches!(*name, "4.ogg" | "5.opus" | "6.wav"), "{name}");
    }
    // What was in a file and isn't replaced stays.
    assert_eq!(probe(&out.join("1.mp3"))["format"]["tags"]["genre"], "Kept");
}

#[tokio::test]
async fn reports_damage_and_doubles() {
    let server = Server::new().await;
    let folder = "lib/Ann Author/Broken";
    audio(&server.media(&format!("{folder}/1.mp3")), 3, &[]);
    std::fs::copy(server.media(&format!("{folder}/1.mp3")), server.media(&format!("{folder}/2.mp3")))
        .unwrap();
    // Says it lasts 30 seconds, and stops half way.
    let cut = server.media(&format!("{folder}/3.flac"));
    make(&cut, 30, &[]);
    let whole = std::fs::read(&cut).unwrap();
    std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    let id = edition(&work);

    let found =
        |v: &Value, code: &str| v["issues"].as_array().unwrap().iter().filter(|i| i["code"] == code).count();
    let quick = view(&server, &id).await;
    assert_eq!(found(&quick, "duplicate"), 1, "{quick}");
    assert_eq!(found(&quick, "corrupt"), 0, "{quick}");

    let job = run(&server, &id, json!({ "kind": "check" })).await;
    assert_eq!(job["state"], "completed", "{job}");
    let checked = view(&server, &id).await;
    assert_eq!(found(&checked, "corrupt"), 1, "{checked}");
    let messages: Vec<_> =
        checked["issues"].as_array().unwrap().iter().map(|i| i["message"].as_str().unwrap()).collect();
    assert!(messages.iter().any(|m| m.contains("is the same as")), "{messages:?}");

    // The damaged file stops a combine, and nothing half made is left.
    let job = run(&server, &id, json!({ "kind": "combine" })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job["error"].as_str().unwrap().contains("3.flac"), "{job}");
    assert_eq!(job["files"], json!([]));
    nothing_left_over(&server);
    assert_eq!(
        std::fs::read_dir(server.data().join("output")).unwrap().count(),
        1,
        "only the staging folder"
    );
}

#[tokio::test]
async fn refuses_hostile_and_changed_files() {
    let server = Server::new().await;
    let folder = "lib/Ann Author/Hostile";
    audio(&server.media(&format!("{folder}/1.mp3")), 2, &[]);
    // A playlist that asks for another file.
    let secret = server.data().join("signing.key");
    let playlist = format!("#EXTM3U\n#EXTINF:5,\nfile:{}\n", secret.display());
    std::fs::write(server.media(&format!("{folder}/2.mp3")), playlist).unwrap();
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    let id = edition(&work);
    let path = format!("/editions/{id}/audio-jobs");
    server.post(&path, json!({ "kind": "combine" })).await.fails(409, "unreadable_files");
    let report = view(&server, &id).await;
    assert!(report["issues"].as_array().unwrap().iter().any(|i| i["code"] == "corrupt"));

    server.post(&path, json!({ "kind": "embed", "normalise": true })).await.fails(422, "invalid_options");
    server
        .post(&path, json!({ "kind": "combine", "bitrate_kbps": 9999 }))
        .await
        .fails(422, "invalid_options");

    // A file replaced since the scan is not read as if it were the old one.
    audio(&server.media(&format!("{folder}/1.mp3")), 5, &[]);
    let job = run(&server, &id, json!({ "kind": "check" })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job["error"].as_str().unwrap().contains("changed since"), "{job}");
}

#[tokio::test]
async fn only_people_who_may_edit_use_the_tools() {
    let server = Server::new().await;
    let (library, work) = three_tracks(&server).await;
    let id = edition(&work);
    let listener = server.user("listener", &[&library], true).await;
    let outsider = server.user("outsider", &[], true).await;
    let body = json!({ "username": "editor", "password": PASSWORD, "role": "user", "can_download": false,
                       "can_edit": true, "all_libraries": false, "library_ids": [library] });
    server.post("/users", body).await.ok();
    let editor = server.login("editor", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let body = json!({ "username": "stranger", "password": PASSWORD, "role": "user", "can_download": true,
                       "can_edit": true, "all_libraries": false, "library_ids": [] });
    server.post("/users", body).await.ok();
    let stranger = server.login("stranger", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();

    let done = run(&server, &id, json!({ "kind": "combine" })).await;
    let job = done["id"].as_str().unwrap();
    let chapters = json!({ "chapters": [] });
    let order = json!({ "file_ids": [] });
    let combine = json!({ "kind": "combine" });
    for (method, path, body) in [
        (Method::GET, format!("/editions/{id}/audio"), None),
        (Method::PUT, format!("/editions/{id}/chapters"), Some(chapters)),
        (Method::PUT, format!("/editions/{id}/track-order"), Some(order)),
        (Method::POST, format!("/editions/{id}/audio-jobs"), Some(combine)),
        (Method::GET, format!("/audio-jobs/{job}"), None),
        (Method::POST, format!("/audio-jobs/{job}/cancel"), None),
        (Method::GET, format!("/audio-jobs/{job}/files/0"), None),
        (Method::DELETE, format!("/audio-jobs/{job}/files"), None),
    ] {
        server.send(method.clone(), &path, "", body.clone()).await.fails(401, "unauthorized");
        server.send(method.clone(), &path, &listener, body.clone()).await.fails(403, "forbidden");
        server.send(method.clone(), &path, &outsider, body.clone()).await.fails(403, "forbidden");
        // May edit, but not this library: as if it did not exist.
        let reply = server.send(method, &path, &stranger, body).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    let seen = server.send(Method::GET, &format!("/editions/{id}/audio"), &editor, None).await.ok();
    assert_eq!(seen["output_folder"], Value::Null);
    let file = format!("/audio-jobs/{job}/files/0");
    server.send(Method::GET, &file, &editor, None).await.fails(403, "forbidden");
    assert!(view(&server, &id).await["output_folder"].is_string());
    // Every book's made files at once are for administrators.
    for (method, path) in [(Method::GET, "/made-files"), (Method::DELETE, "/made-files?folder=x")] {
        server.send(method.clone(), path, "", None).await.fails(401, "unauthorized");
        server.send(method, path, &editor, None).await.fails(403, "forbidden");
    }
    // Who may edit the book may delete what was made from it.
    let files = format!("/audio-jobs/{job}/files");
    let deleted = server.send(Method::DELETE, &files, &editor, None).await.ok();
    assert_eq!(deleted["files"], json!([]));

    epub(&server.media("lib/Bo/Text.epub"), "Text", "Bo");
    server.scan(&library).await;
    let text = server.works("q=Text").await[0]["id"].as_str().unwrap().to_owned();
    let text = server.get(&format!("/works/{text}")).await.ok();
    server.get(&format!("/editions/{}/audio", edition(&text))).await.fails(422, "not_audiobook");
}

/// A book long enough that its job is still running when something happens to it.
async fn long_book(server: &Server) -> String {
    make(&server.media("lib/Ann Author/Long/1.mp3"), 40 * 60, &["-b:a", "8k"]);
    server.library("Books", "lib").await;
    edition(&server.only_work().await)
}

async fn under_way(server: &Server, job: &str) {
    for _ in 0..1200 {
        let seen = server.get(&format!("/audio-jobs/{job}")).await.ok();
        assert!(matches!(seen["state"].as_str(), Some("queued" | "running")), "{seen}");
        if seen["progress"].as_i64().unwrap() > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the job made no progress");
}

#[tokio::test]
async fn a_job_can_be_cancelled_and_one_book_has_one_at_a_time() {
    let server = Server::new().await;
    let id = long_book(&server).await;
    let job = start(&server, &id, json!({ "kind": "combine" })).await;
    under_way(&server, &job).await;
    let path = format!("/editions/{id}/audio-jobs");
    server.post(&path, json!({ "kind": "check" })).await.fails(409, "job_unfinished");
    server.post(&format!("/audio-jobs/{job}/cancel"), json!({})).await.ok();
    let ended = finished(&server, &job).await;
    assert_eq!(ended["state"], "cancelled", "{ended}");
    assert_eq!(ended["files"], json!([]));
    nothing_left_over(&server);
    assert_eq!(std::fs::read_dir(server.data().join("output")).unwrap().count(), 1);
}

#[tokio::test]
async fn an_interrupted_job_starts_again_after_a_restart() {
    let server = Server::new().await;
    let id = long_book(&server).await;
    let job = start(&server, &id, json!({ "kind": "combine" })).await;
    under_way(&server, &job).await;
    let server = server.restart(|_| {}).await;
    let ended = finished(&server, &job).await;
    assert_eq!(ended["state"], "completed", "{ended}");
    nothing_left_over(&server);
    published(&server);
}

#[tokio::test]
async fn an_output_folder_that_is_missing_is_not_made() {
    let elsewhere = tempfile::tempdir().unwrap();
    let missing = elsewhere.path().join("not-mounted");
    let folder = missing.clone();
    let mut server = Server::fresh(move |config| config.output_dir = Some(folder)).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    let (_, work) = three_tracks(&server).await;
    let job = run(&server, &edition(&work), json!({ "kind": "embed" })).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job["error"].as_str().unwrap().contains("output folder"), "{job}");
    assert!(!missing.exists());
}

#[tokio::test]
async fn made_files_can_be_deleted_and_nothing_else_is() {
    let server = Server::new().await;
    let (_, work) = three_tracks(&server).await;
    let id = edition(&work);
    let originals = contents(&server.media("lib"));
    let job = run(&server, &id, json!({ "kind": "embed" })).await;
    let job = job["id"].as_str().unwrap();
    let folder = published(&server);
    // Something a person added beside what was made.
    std::fs::write(folder.join("mine.txt"), "keep").unwrap();

    let deleted = server.delete(&format!("/audio-jobs/{job}/files")).await.ok();
    assert_eq!((&deleted["state"], &deleted["files"]), (&json!("completed"), &json!([])));
    server.get(&format!("/audio-jobs/{job}/files/0")).await.fails(404, "file_not_found");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "the marker and the added file");
    // Asking again is harmless.
    server.delete(&format!("/audio-jobs/{job}/files")).await.ok();
    assert_eq!(contents(&server.media("lib")), originals);

    let made = server.get("/made-files").await.ok();
    assert_eq!((&made["limit"], &made["size"]), (&Value::Null, &json!(4)));
    let name = made["folders"][0]["folder"].as_str().unwrap().to_owned();
    assert_eq!(made["folders"][0]["files"][0]["name"], "mine.txt");
    for wrong in ["..", "Ann%20Author", "nobody/nothing"] {
        server.delete(&format!("/made-files?folder={wrong}")).await.fails(404, "folder_not_found");
    }
    let encoded: String = name.bytes().map(|b| format!("%{b:02X}")).collect();
    let left = server.delete(&format!("/made-files?folder={encoded}")).await.ok();
    assert_eq!(left["folders"], json!([]));
    assert_eq!(std::fs::read_dir(server.data().join("output")).unwrap().count(), 1, "only staging");
}

#[tokio::test]
async fn made_files_of_a_removed_book_are_still_listed() {
    let server = Server::new().await;
    let (library, work) = three_tracks(&server).await;
    run(&server, &edition(&work), json!({ "kind": "combine" })).await;
    server.delete(&format!("/libraries/{library}")).await;
    let made = server.get("/made-files").await.ok();
    assert!(made["size"].as_u64().unwrap() > 0, "{made}");
    assert!(made["folders"][0]["files"][0]["name"].as_str().unwrap().ends_with(".m4b"));
}

#[tokio::test]
async fn made_files_take_no_more_than_the_limit() {
    let server = Server::new().await;
    let (_, work) = three_tracks(&server).await;
    let id = edition(&work);
    let first = run(&server, &id, json!({ "kind": "embed" })).await;
    let used = server.get("/made-files").await.ok()["size"].as_u64().unwrap();
    assert!(used > 0);

    let server = server.restart(move |config| config.output_max_bytes = used).await;
    let path = format!("/editions/{id}/audio-jobs");
    server.post(&path, json!({ "kind": "embed" })).await.fails(409, "output_full");
    server.post(&path, json!({ "kind": "combine" })).await.fails(409, "output_full");
    // Work that writes nothing goes on, and nothing was added.
    assert_eq!(run(&server, &id, json!({ "kind": "check" })).await["state"], "completed");
    let made = server.get("/made-files").await.ok();
    assert_eq!((&made["limit"], &made["size"]), (&json!(used), &json!(used)));

    // Room is there again once the files are gone.
    server.delete(&format!("/audio-jobs/{}/files", first["id"].as_str().unwrap())).await.ok();
    let again = run(&server, &id, json!({ "kind": "embed" })).await;
    assert_eq!(again["state"], "completed", "{again}");
    nothing_left_over(&server);
}

/// How loud the first audio stream of a file is, in LUFS, over a stretch of it.
fn loudness(path: &Path, from: u32, seconds: u32) -> f64 {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-ss", &from.to_string(), "-t", &seconds.to_string(), "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af", "loudnorm=print_format=json", "-f", "null", "-"])
        .output()
        .expect("these tests need FFmpeg");
    let said = String::from_utf8_lossy(&output.stderr);
    let report = &said[said.rfind('{').unwrap()..];
    let report: Value = serde_json::from_str(&report[..=report.find('}').unwrap()]).unwrap();
    report["input_i"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn loudness_is_measured_over_the_whole_book_and_then_applied() {
    let server = Server::new().await;
    // A quiet part, and one 8 dB quieter still.
    for (n, volume) in [(1, "-10dB"), (2, "-18dB")] {
        let path = server.media(&format!("lib/Ann Author/Quiet/{n}.wav"));
        make(&path, 8, &["-af", &format!("volume={volume}")]);
    }
    server.library("Books", "lib").await;
    let edition = edition(&server.only_work().await);
    let original = contents(&server.media("lib"));

    let job = run(&server, &edition, json!({ "kind": "combine", "normalise": true })).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(contents(&server.media("lib")), original);
    let file = published(&server).join(job["files"][0]["name"].as_str().unwrap());
    let whole = loudness(&file, 0, 16);
    assert!((-19.5..=-16.5).contains(&whole), "{whole}");
    // One gain for the whole book keeps the difference between the parts, which a single
    // pass, not knowing what is coming, evens out.
    let difference = loudness(&file, 1, 6) - loudness(&file, 9, 6);
    assert!((6.5..=9.5).contains(&difference), "{difference}");
}

#[tokio::test]
async fn a_silent_book_is_combined_without_normalising() {
    let server = Server::new().await;
    let path = server.media("lib/Ann Author/Silence/1.wav");
    make(&path, 4, &["-af", "volume=0"]);
    server.library("Books", "lib").await;
    let edition = edition(&server.only_work().await);
    let job = run(&server, &edition, json!({ "kind": "combine", "normalise": true })).await;
    assert_eq!(job["state"], "completed", "{job}");
}
