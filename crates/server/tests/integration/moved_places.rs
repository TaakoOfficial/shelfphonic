//! Saved places and bookmarks stay with their audio when tracks move. With real FFmpeg files.

use axum::http::Method;
use serde_json::{Value, json};

use super::support::{PASSWORD, Server, audio};

const FOLDER: &str = "lib/Ann Author/Three";

fn part(server: &Server, name: &str, seconds: u32, track: u32) {
    let title = format!("Part {name}");
    let tags = [("title", title.as_str()), ("album", "Three Parts"), ("track", &track.to_string())];
    audio(&server.media(&format!("{FOLDER}/{name}.mp3")), seconds, &tags);
}

struct Book {
    server: Server,
    library: String,
    edition: String,
    ben: String,
}

impl Book {
    async fn new() -> Self {
        let server = Server::new().await;
        for (name, seconds, track) in [("1", 20, 1), ("2", 30, 2), ("3", 40, 3)] {
            part(&server, name, seconds, track);
        }
        let library = server.library("Books", "lib").await;
        let work = server.only_work().await;
        let edition = work["editions"][0]["id"].as_str().unwrap().to_owned();
        let ben = server.user("ben", &[&library], true).await;
        Self { server, library, edition, ben }
    }

    async fn files(&self) -> Vec<(String, i64)> {
        let view = self.server.get(&format!("/editions/{}/audio", self.edition)).await.ok();
        let files = view["files"].as_array().unwrap();
        files
            .iter()
            .map(|f| (f["id"].as_str().unwrap().to_owned(), f["duration_ms"].as_i64().unwrap()))
            .collect()
    }

    async fn reorder(&self, ids: &[&str]) {
        let path = format!("/editions/{}/track-order", self.edition);
        self.server.put(&path, json!({ "file_ids": ids })).await.ok();
    }

    async fn place(&self, token: &str) -> Value {
        let path = format!("/editions/{}/progress", self.edition);
        self.server.send(Method::GET, &path, token, None).await.ok()
    }

    async fn save(&self, token: &str, body: Value) -> i64 {
        let path = format!("/editions/{}/progress", self.edition);
        self.server.send(Method::PUT, &path, token, Some(body)).await.ok()["position_ms"].as_i64().unwrap()
    }

    async fn mark(&self, token: &str, seconds: i64, title: &str) {
        let path = format!("/editions/{}/bookmarks/{seconds}", self.edition);
        self.server.send(Method::PUT, &path, token, Some(json!({ "title": title }))).await.ok();
    }

    async fn marks(&self, token: &str) -> Vec<(i64, String)> {
        let path = format!("/editions/{}/bookmarks", self.edition);
        let all = self.server.send(Method::GET, &path, token, None).await.ok();
        all.as_array()
            .unwrap()
            .iter()
            .map(|m| (m["seconds"].as_i64().unwrap(), m["title"].as_str().unwrap().to_owned()))
            .collect()
    }

    async fn app(&self, method: Method, path: &str, body: Option<Value>) -> Value {
        let reply = self.server.app(method, path, &self.server.admin, body).await;
        assert_eq!(reply.status, 200, "{path}: {}", String::from_utf8_lossy(&reply.bytes));
        serde_json::from_slice(&reply.bytes).unwrap_or(Value::Null)
    }
}

fn near(actual: i64, expected: i64) {
    assert!((actual - expected).abs() <= 1000, "{actual} is not near {expected}");
}

#[tokio::test]
async fn reordering_moves_every_accounts_places_and_bookmarks() {
    let book = Book::new().await;
    let admin = book.server.admin.clone();
    let files = book.files().await;
    let [one, two, three] = [files[0].1, files[1].1, files[2].1];
    // The admin is 5 s into part two, the other account 5 s into part three.
    book.save(&admin, json!({ "position_ms": one + 5000 })).await;
    book.save(&book.ben, json!({ "position_ms": one + two + 5000 })).await;
    let in_two = (one + 10_000) / 1000;
    book.mark(&admin, 3, "In one").await;
    book.mark(&admin, in_two, "In two").await;
    book.mark(&book.ben, 3, "Mine").await;
    let before = book.place(&admin).await;

    book.reorder(&[&files[2].0, &files[0].0, &files[1].0]).await;

    let after = book.place(&admin).await;
    near(after["position_ms"].as_i64().unwrap(), three + one + 5000);
    assert_eq!(after["updated_at"], before["updated_at"], "nobody was anywhere new");
    near(book.place(&book.ben).await["position_ms"].as_i64().unwrap(), 5000);
    let marks = book.marks(&admin).await;
    assert_eq!(marks.iter().map(|m| m.1.as_str()).collect::<Vec<_>>(), ["In one", "In two"]);
    near(marks[0].0 * 1000, three + 3000);
    near(marks[1].0 * 1000, three + one + 10_000);
    near(book.marks(&book.ben).await[0].0 * 1000, three + 3000);

    // A player that still has the first order says so, and is understood. One that has the
    // new order is taken at its word.
    let work = book.server.only_work().await;
    assert_eq!(work["editions"][0]["layout"], 1);
    near(book.save(&admin, json!({ "position_ms": one + 8000, "layout": 0 })).await, three + one + 8000);
    near(book.save(&admin, json!({ "position_ms": 8000, "layout": 1 })).await, 8000);
    let path = format!("/editions/{}/bookmarks/7", book.edition);
    let body = json!({ "title": "Late", "layout": 0 });
    let saved = book.server.send(Method::PUT, &path, &admin, Some(body)).await.ok();
    near(saved["seconds"].as_i64().unwrap() * 1000, three + 7000);

    // A report from before the change, sent late and without saying which order.
    book.server
        .post(
            "/users",
            json!({ "username": "cat", "password": PASSWORD, "role": "admin", "can_download": true,
        "can_edit": true, "all_libraries": true, "library_ids": [] }),
        )
        .await
        .ok();
    let cat = book.server.login("cat", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    near(
        book.save(&cat, json!({ "position_ms": one + 2000, "age_ms": 3_600_000 })).await,
        three + one + 2000,
    );

    // Back again: everything returns to where it began.
    let again: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    book.reorder(&again).await;
    near(book.place(&book.ben).await["position_ms"].as_i64().unwrap(), one + two + 5000);
    near(book.marks(&book.ben).await[0].0 * 1000, 3000);
}

#[tokio::test]
async fn an_app_that_is_playing_keeps_its_order_and_its_places_move() {
    let book = Book::new().await;
    let files = book.files().await;
    let [one, _, three] = [files[0].1, files[1].1, files[2].1];
    let play = format!("/api/items/{}/play", book.edition);
    let session = book.app(Method::POST, &play, Some(json!({}))).await;
    let id = session["id"].as_str().unwrap().to_owned();
    let track = format!("/public/session/{id}/track/1");
    let first = std::fs::read(book.server.media(&format!("{FOLDER}/1.mp3"))).unwrap();

    book.reorder(&[&files[2].0, &files[0].0, &files[1].0]).await;

    // Track 1 is still what it was for this session.
    assert_eq!(book.server.app(Method::GET, &track, "", None).await.bytes, first);
    // It reports 8 s into its second track, which is part two.
    let sync = format!("/api/session/{id}/sync");
    book.app(Method::POST, &sync, Some(json!({ "currentTime": (one + 8000) / 1000, "timeListened": 8 })))
        .await;
    let expected = three + one + 8000;
    let progress = format!("/api/me/progress/{}", book.edition);
    let seconds = |value: &Value| (value.as_f64().unwrap() * 1000.0) as i64;
    near(seconds(&book.app(Method::GET, &progress, None).await["currentTime"]), expected);
    let history = book.app(Method::GET, "/api/me/listening-sessions", None).await;
    near(seconds(&history["sessions"][0]["currentTime"]), expected);

    // A bookmark and a place set from the same player mean the same audio.
    let mark = format!("/api/me/item/{}/bookmark", book.edition);
    let made = book.app(Method::POST, &mark, Some(json!({ "time": 4, "title": "Here" }))).await;
    near(made["time"].as_i64().unwrap() * 1000, three + 4000);
    book.app(Method::PATCH, &progress, Some(json!({ "currentTime": 6 }))).await;
    near(seconds(&book.app(Method::GET, &progress, None).await["currentTime"]), three + 6000);

    // Once it starts again it has the new order, and is taken at its word.
    book.app(Method::POST, &format!("/api/session/{id}/close"), None).await;
    let next = book.app(Method::POST, &play, Some(json!({}))).await;
    let next = next["id"].as_str().unwrap();
    let third = std::fs::read(book.server.media(&format!("{FOLDER}/3.mp3"))).unwrap();
    let track = format!("/public/session/{next}/track/1");
    assert_eq!(book.server.app(Method::GET, &track, "", None).await.bytes, third);
    book.app(Method::POST, &format!("/api/session/{next}/sync"), Some(json!({ "currentTime": 9 }))).await;
    near(seconds(&book.app(Method::GET, &progress, None).await["currentTime"]), 9000);

    // Listening without a connection that began before the change.
    let local = json!({
        "id": "8d6f3f0e-6f4e-4a53-9a3e-9a3c1f3f0001",
        "libraryItemId": book.edition,
        "startTime": 1,
        "currentTime": 12,
        "timeListening": 11,
        "startedAt": 1000,
        "updatedAt": i64::MAX,
    });
    book.app(Method::POST, "/api/session/local", Some(local)).await;
    near(seconds(&book.app(Method::GET, &progress, None).await["currentTime"]), three + 12_000);
}

#[tokio::test]
async fn places_move_when_a_scan_finds_tracks_added_or_merged() {
    let book = Book::new().await;
    let admin = book.server.admin.clone();
    let files = book.files().await;
    let [one, two, _] = [files[0].1, files[1].1, files[2].1];
    book.save(&admin, json!({ "position_ms": one + two + 5000 })).await;
    book.mark(&book.ben, (one + 5000) / 1000, "In two").await;

    // An introduction turns up, sorting first.
    part(&book.server, "0", 10, 0);
    assert_eq!(book.server.scan(&book.library).await["state"], "completed");
    let now = book.files().await;
    assert_eq!(now.len(), 4);
    let intro = now[0].1;
    near(book.place(&admin).await["position_ms"].as_i64().unwrap(), intro + one + two + 5000);
    near(book.marks(&book.ben).await[0].0 * 1000, intro + one + 5000);

    // The last two parts are merged into one file of the same length together.
    for name in ["2", "3"] {
        std::fs::remove_file(book.server.media(&format!("{FOLDER}/{name}.mp3"))).unwrap();
    }
    part(&book.server, "2-3", 70, 2);
    assert_eq!(book.server.scan(&book.library).await["state"], "completed");
    assert_eq!(book.files().await.len(), 3);
    near(book.place(&admin).await["position_ms"].as_i64().unwrap(), intro + one + two + 5000);
    near(book.marks(&book.ben).await[0].0 * 1000, intro + one + 5000);
}

#[tokio::test]
async fn bookmark_changes_sent_late_find_their_audio_after_a_reorder() {
    let book = Book::new().await;
    let admin = book.server.admin.clone();
    let files = book.files().await;
    let [one, three] = [files[0].1, files[2].1];
    let path = |seconds: i64| format!("/editions/{}/bookmarks/{seconds}", book.edition);
    book.mark(&admin, 3, "Kept").await;
    book.mark(&admin, 8, "Removed").await;
    book.server.send(Method::DELETE, &path(8), &admin, None).await;

    book.reorder(&[&files[2].0, &files[0].0, &files[1].0]).await;

    // Made offline before the other device removed it: the removal stands, where the audio is now.
    let body = json!({ "title": "Removed", "layout": 0, "age_ms": 3_600_000 });
    book.server.send(Method::PUT, &path(8), &admin, Some(body)).await.fails(409, "bookmark_removed");

    // Removed offline, in the old order of the tracks.
    let late = format!("{}?layout=0&age_ms=1000&seen=Kept", path(3));
    near(book.marks(&admin).await[0].0 * 1000, three + 3000);
    assert_eq!(book.server.send(Method::DELETE, &late, &admin, None).await.status, 204);
    assert!(book.marks(&admin).await.is_empty());

    // Made offline in part two, by the old order.
    let body = json!({ "title": "New", "layout": 0, "age_ms": 1000 });
    let made = book.server.send(Method::PUT, &path((one + 10_000) / 1000), &admin, Some(body)).await.ok();
    near(made["seconds"].as_i64().unwrap() * 1000, three + one + 10_000);
}
