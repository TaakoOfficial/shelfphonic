//! What Audiobookshelf apps rely on. The shapes checked here were recorded from a real
//! Audiobookshelf server and from what the apps parse; see docs/abs-compatibility.

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};
use shelfphonic_server::db;

use crate::support::{PASSWORD, Reply, Server, audio, epub, m4b};

struct Library {
    server: Server,
    id: String,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("not text: {value}"))
}

fn base64(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(text).replace('+', "%2B").replace('=', "%3D")
}

impl Library {
    /// Two parts of a series, a book of two files, and one with a cover.
    async fn new() -> Self {
        let server = Server::new().await;
        let tags = |album| {
            [("album", album), ("artist", "Ann Lee"), ("composer", "Rob Inglis"), ("genre", "Fantasy")]
        };
        audio(&server.media("lib/Ann Lee/Saga/1 - First/1.mp3"), 4, &tags("First"));
        audio(&server.media("lib/Ann Lee/Saga/1 - First/2.mp3"), 6, &tags("First"));
        audio(&server.media("lib/Ann Lee/Saga/2 - Second/a.mp3"), 5, &tags("Second"));
        m4b(&server.media("lib/Ursula K. Le Guin/The Left Hand of Darkness/book.m4b"));
        epub(&server.media("lib/Bo/Only Text.epub"), "Only Text", "Bo");
        let id = server.library("Books", "lib").await;
        Self { server, id }
    }

    async fn call(&self, method: Method, path: &str, body: Value) -> Reply {
        self.server.app(method, path, &self.server.admin, Some(body)).await
    }
    async fn get(&self, path: &str) -> Value {
        self.server.app(Method::GET, path, &self.server.admin, None).await.ok()
    }
    async fn list(&self, query: &str) -> Vec<Value> {
        let page = self.get(&format!("/api/libraries/{}/items?{query}", self.id)).await;
        page["results"].as_array().unwrap().clone()
    }
    async fn titles(&self, query: &str) -> Vec<String> {
        let title = |i: &Value| text(&i["media"]["metadata"]["title"]).to_owned();
        self.list(query).await.iter().map(title).collect()
    }
    async fn item(&self, title: &str) -> String {
        let all = self.list("limit=0").await;
        let found = all.iter().find(|i| i["media"]["metadata"]["title"] == title);
        text(&found.unwrap_or_else(|| panic!("no {title}"))["id"]).to_owned()
    }
    async fn play(&self, item: &str) -> Value {
        let body = json!({ "deviceInfo": { "deviceId": "d", "clientVersion": "1", "sdkVersion": 34 },
                           "mediaPlayer": "exo-player", "forceDirectPlay": false, "forceTranscode": false });
        self.call(Method::POST, &format!("/api/items/{item}/play"), body).await.ok()
    }
    async fn sign_in(&self, name: &str) -> Value {
        let request = Request::post("/login")
            .header("content-type", "application/json")
            .header("x-return-tokens", "true")
            .body(Body::from(json!({ "username": name, "password": PASSWORD }).to_string()));
        self.server.raw(request.unwrap()).await.ok()
    }
    async fn renew(&self, token: &str) -> Reply {
        let request = Request::post("/auth/refresh").header("x-refresh-token", token).body(Body::empty());
        self.server.raw(request.unwrap()).await
    }
}

#[tokio::test]
async fn an_app_can_find_the_server_and_sign_in() {
    let fresh = Server::fresh(|_| {}).await;
    assert_eq!(fresh.app(Method::GET, "/status", "", None).await.ok()["isInit"], false);

    let library = Library::new().await;
    let status = library.server.app(Method::GET, "/status", "", None).await.ok();
    assert_eq!((&status["isInit"], &status["authMethods"]), (&json!(true), &json!(["local"])));
    assert_eq!(library.server.app(Method::GET, "/ping", "", None).await.bytes, br#"{"success":true}"#);

    let session = library.sign_in("admin").await;
    assert_eq!(session["userDefaultLibraryId"], library.id.as_str());
    assert_eq!(session["serverSettings"]["version"], status["serverVersion"]);
    let user = &session["user"];
    assert!(user["token"].is_null(), "no token that never expires");
    let me = library.server.app(Method::POST, "/api/authorize", text(&user["accessToken"]), None).await.ok();
    assert_eq!(me["user"]["username"], "admin");
    assert!(me["user"]["accessToken"].is_null());

    // Refused in words, which apps show as they are.
    let wrong = json!({ "username": "admin", "password": "wrong password" });
    let refused = library.server.app(Method::POST, "/login", "", Some(wrong)).await;
    assert_eq!(refused.status, 401);
    assert_eq!(refused.bytes, b"That username and password don't match.");

    // A new pair replaces the old, and signing out ends both.
    let renewed = library.renew(text(&user["refreshToken"])).await.ok();
    let token = text(&renewed["user"]["accessToken"]);
    assert_eq!(library.server.app(Method::GET, "/api/me", token, None).await.status, 200);
    let logout = Request::post("/logout")
        .header("x-refresh-token", text(&renewed["user"]["refreshToken"]))
        .body(Body::empty());
    assert_eq!(library.server.raw(logout.unwrap()).await.status, 200);
    assert_eq!(library.server.app(Method::GET, "/api/me", token, None).await.status, 401);
    assert_eq!(library.renew("nonsense").await.status, 401);
}

#[tokio::test]
async fn a_lost_reply_does_not_sign_a_phone_out() {
    let library = Library::new().await;
    let session = library.sign_in("admin").await;
    let old = text(&session["user"]["refreshToken"]);
    let long_ago = async || {
        db::query("UPDATE sessions SET rotated_at = rotated_at - 3600000")
            .execute(&library.server.inner.db.write)
            .await
            .unwrap();
    };
    library.renew(old).await.ok();
    long_ago().await;
    // The app never got that reply, and tries again an hour later with what it has.
    let renewed = library.renew(old).await.ok();
    let token = text(&renewed["user"]["accessToken"]);
    library.server.app(Method::GET, "/api/me", token, None).await.ok();
    // It got this one. Whoever uses the old token now is someone else.
    long_ago().await;
    assert_eq!(library.renew(old).await.status, 401);
    assert_eq!(library.server.app(Method::GET, "/api/me", token, None).await.status, 401);
}

#[tokio::test]
async fn browsing() {
    let library = Library::new().await;
    let libraries = library.get("/api/libraries?include=stats").await;
    let one = &libraries["libraries"][0];
    assert_eq!((&one["mediaType"], &one["stats"]["totalItems"]), (&json!("book"), &json!(4)));
    assert_eq!(one["stats"]["numAudioFiles"], 4);
    let detail = library.get(&format!("/api/libraries/{}?include=filterdata", library.id)).await;
    let filters = &detail["filterdata"];
    assert_eq!(&library.get(&format!("/api/libraries/{}/filterdata", library.id)).await, filters);
    assert_eq!(
        (&filters["narrators"][1], &filters["series"][0]["name"]),
        (&json!("Rob Inglis"), &json!("Saga"))
    );

    let all = ["First", "The Left Hand of Darkness", "Only Text", "Second"];
    assert_eq!(library.titles("sort=media.metadata.title").await, all);
    let mut reversed = all;
    reversed.reverse();
    assert_eq!(library.titles("sort=media.metadata.title&desc=1").await, reversed);
    assert_eq!(library.titles("sort=media.metadata.title&limit=2&page=1").await, all[2..]);
    assert_eq!(library.titles("sort=size&desc=1").await.len(), 4);
    assert_eq!(library.titles("sort=random").await.len(), 4);

    let page = library.get(&format!("/api/libraries/{}/items?limit=1&page=3", library.id)).await;
    assert_eq!((&page["total"], &page["page"], &page["limit"]), (&json!(4), &json!(3), &json!(1)));

    // Filters.
    let series = text(&filters["series"][0]["id"]).to_owned();
    let by_series = format!("sort=sequence&filter=series.{}", base64(&series));
    assert_eq!(library.titles(&by_series).await, ["First", "Second"]);
    assert_eq!(library.list(&by_series).await[1]["media"]["metadata"]["series"]["sequence"], "2");
    let authors = library.get(&format!("/api/libraries/{}/authors", library.id)).await;
    let ann = authors["authors"].as_array().unwrap().iter().find(|a| a["name"] == "Ann Lee").unwrap();
    let author = text(&ann["id"]).to_owned();
    for (group, value, count) in [
        ("authors", author.as_str(), 2),
        ("narrators", "Rob Inglis", 2),
        ("genres", "Fantasy", 2),
        ("series", "no-series", 2),
        ("progress", "not-started", 4),
        ("progress", "finished", 0),
        ("ebooks", "ebook", 1),
        ("tags", "nothing has tags", 0),
    ] {
        let found = library.titles(&format!("filter={group}.{}", base64(value))).await;
        assert_eq!(found.len(), count, "{group} {value}: {found:?}");
    }
    assert!(library.titles("filter=issues").await.is_empty());

    // One entry stands for the series.
    let collapsed = library.list("collapseseries=1&sort=media.metadata.title").await;
    assert_eq!(collapsed.len(), 3);
    let saga = collapsed.iter().find(|i| i["collapsedSeries"].is_object()).unwrap();
    assert_eq!(saga["media"]["metadata"]["title"], "First");
    assert_eq!(saga["collapsedSeries"]["numBooks"], 2);
    assert_eq!(saga["collapsedSeries"]["libraryItemIds"][0], saga["id"]);
    let past =
        library.get(&format!("/api/libraries/{}/items?collapseseries=1&limit=2&page=9", library.id)).await;
    assert_eq!((past["results"].as_array().unwrap().len(), &past["total"]), (0, &json!(3)));

    let list = library.get(&format!("/api/libraries/{}/series?limit=10&page=0", library.id)).await;
    assert_eq!(list["results"][0]["books"][1]["media"]["metadata"]["title"], "Second");
    let person = library.get(&format!("/api/authors/{author}?include=items,series")).await;
    assert_eq!(person["libraryItems"].as_array().unwrap().len(), 2);
    assert_eq!(person["series"][0]["items"].as_array().unwrap().len(), 2);
    let stats = library.get(&format!("/api/libraries/{}/stats", library.id)).await;
    assert_eq!(stats["genresWithCount"][0], json!({ "genre": "Fantasy", "count": 2 }));

    let found = library.get(&format!("/api/libraries/{}/search?q=saga&limit=5", library.id)).await;
    assert_eq!(found["series"][0]["books"].as_array().unwrap().len(), 2);
    assert_eq!(found["book"].as_array().unwrap().len(), 2);
    let found = library.get(&format!("/api/libraries/{}/search?q=Ann", library.id)).await;
    assert_eq!(found["authors"][0]["name"], "Ann Lee");
    library.get(&format!("/api/libraries/{}/search?q=", library.id)).await;
}

#[tokio::test]
async fn a_book_has_what_the_android_app_requires() {
    let library = Library::new().await;
    let id = library.item("First").await;
    let book = library.get(&format!("/api/items/{id}?expanded=1&include=progress,rssfeed")).await;
    for field in ["id", "ino", "libraryId", "folderId", "path", "relPath", "mediaType"] {
        assert!(book[field].is_string(), "{field}");
    }
    for field in ["mtimeMs", "ctimeMs", "birthtimeMs", "addedAt", "updatedAt"] {
        assert!(book[field].is_i64(), "{field}");
    }
    let media = &book["media"];
    let track = &media["tracks"][1];
    assert_eq!((&track["index"], &track["title"]), (&json!(2), &json!("2.mp3")));
    assert!((track["startOffset"].as_f64().unwrap() - 4.0).abs() < 0.2, "{track}");
    assert_eq!(track["metadata"]["path"], media["audioFiles"][1]["metadata"]["path"]);
    assert_eq!(media["chapters"][1]["id"], 1);
    assert_eq!(media["metadata"]["seriesName"], "Saga #1");
    assert_eq!(media["metadata"]["authorNameLF"], "Lee, Ann");
    let answer = book.to_string();
    let folder = library.server.media("lib").to_string_lossy().replace('\\', "\\\\");
    assert!(!answer.contains(&folder), "a server folder leaked");

    let batch = library
        .call(Method::POST, "/api/items/batch/get", json!({ "libraryItemIds": [id, "missing"] }))
        .await
        .ok();
    assert_eq!(batch["libraryItems"].as_array().unwrap().len(), 1);

    let ebook = library.get(&format!("/api/items/{}", library.item("Only Text").await)).await;
    assert_eq!(ebook["media"]["ebookFile"]["ebookFormat"], "epub");
    assert_eq!(ebook["media"]["numTracks"], 0);
    let play = format!("/api/items/{}/play", text(&ebook["id"]));
    assert_eq!(library.call(Method::POST, &play, json!({})).await.status, 404);
}

#[tokio::test]
async fn playing_saves_the_position_everywhere() {
    let library = Library::new().await;
    let item = library.item("First").await;
    let session = library.play(&item).await;
    let id = text(&session["id"]);
    assert_eq!((&session["playMethod"], &session["currentTime"]), (&json!(0), &json!(0.0)));
    assert_eq!(session["deviceInfo"]["sdkVersion"], "34");
    assert_eq!(session["audioTracks"].as_array().unwrap().len(), 2);

    // The player has only the address.
    let range = Request::get(format!("/public/session/{id}/track/2")).header("range", "bytes=0-9");
    let part = library.server.raw(range.body(Body::empty()).unwrap()).await;
    assert_eq!((part.status.as_u16(), part.bytes.len()), (206, 10));
    assert_eq!(part.headers["content-type"], "audio/mpeg");
    let past_the_end = format!("/public/session/{id}/track/3");
    assert_eq!(library.server.app(Method::GET, &past_the_end, "", None).await.status, 404);

    let sync = json!({ "timeListened": 3, "currentTime": 5.25, "duration": 10 });
    let done = library.call(Method::POST, &format!("/api/session/{id}/sync"), sync).await;
    assert_eq!((done.status.as_u16(), done.bytes.as_slice()), (200, &b"OK"[..]));
    let native = library.server.get(&format!("/editions/{item}/progress")).await.ok();
    assert_eq!(native["position_ms"], 5250);
    let seen = library.get(&format!("/api/me/progress/{item}")).await;
    assert_eq!((&seen["currentTime"], &seen["isFinished"]), (&json!(5.25), &json!(false)));
    assert!((seen["progress"].as_f64().unwrap() - 0.52).abs() < 0.03, "{seen}");
    let shelves = library.get(&format!("/api/libraries/{}/personalized", library.id)).await;
    assert_eq!(shelves[0]["labelStringKey"], "LabelContinueListening");
    assert_eq!(shelves[0]["entities"][0]["id"], item.as_str());
    assert_eq!(library.get("/api/me/items-in-progress").await["libraryItems"][0]["id"], item.as_str());

    // The official app closes without a body, others send a last report.
    let last = json!({ "timeListened": 2, "currentTime": 6 });
    assert_eq!(library.call(Method::POST, &format!("/api/session/{id}/close"), last).await.status, 200);
    assert_eq!(
        library.server.app(Method::GET, &format!("/public/session/{id}/track/1"), "", None).await.status,
        404
    );
    let late = json!({ "timeListened": 1, "currentTime": 7 });
    assert_eq!(library.call(Method::POST, &format!("/api/session/{id}/sync"), late).await.status, 404);
    let again = library.play(&item).await;
    assert_eq!(again["currentTime"], 6.0);
    let close = format!("/api/session/{}/close", text(&again["id"]));
    assert_eq!(library.server.app(Method::POST, &close, &library.server.admin, None).await.status, 200);

    let stats = library.get("/api/me/listening-stats").await;
    assert_eq!((&stats["totalTime"], &stats["today"]), (&json!(5.0), &json!(5)));
    assert_eq!(stats["recentSessions"][0]["displayTitle"], "First");
    let history = library.get("/api/me/listening-sessions?itemsPerPage=10&page=0").await;
    assert_eq!((&history["total"], &history["numPages"]), (&json!(1), &json!(1)));
    assert_eq!(history["sessions"][0]["timeListening"], 5);
}

#[tokio::test]
async fn marking_and_bookmarks() {
    let library = Library::new().await;
    let item = library.item("First").await;
    let path = format!("/api/me/progress/{item}");
    let missing = library.server.app(Method::GET, &path, &library.server.admin, None).await;
    assert_eq!(missing.status, 404);
    let change = async |body: Value| library.call(Method::PATCH, &path, body).await.status.as_u16();
    assert_eq!(change(json!({ "currentTime": 5, "duration": 10, "progress": 0.5 })).await, 200);
    // Not finished yet, so there is nothing to undo.
    assert_eq!(change(json!({ "isFinished": false })).await, 200);
    assert_eq!(library.get(&path).await["currentTime"], 5.0);
    assert_eq!(change(json!({ "progress": 0.2 })).await, 200);
    assert!((library.get(&path).await["currentTime"].as_f64().unwrap() - 2.0).abs() < 0.1);
    assert_eq!(change(json!({ "currentTime": 5 })).await, 200);
    assert_eq!(change(json!({ "isFinished": true })).await, 200);
    let done = library.get(&path).await;
    assert_eq!(
        (&done["isFinished"], &done["progress"], &done["currentTime"]),
        (&json!(true), &json!(1.0), &json!(5.0))
    );
    assert!(done["finishedAt"].is_i64());
    assert_eq!(library.play(&item).await["currentTime"], 0.0, "a finished book starts over");
    // An app that was away knows an older place.
    assert_eq!(change(json!({ "currentTime": 2, "isFinished": false, "lastUpdate": 1000 })).await, 200);
    assert_eq!(library.get(&path).await["isFinished"], true);
    // This recording has no companion ebook.
    assert_eq!(change(json!({ "ebookLocation": "epubcfi(/6/4)", "ebookProgress": 0.4 })).await, 400);
    let batch = json!([{ "libraryItemId": item, "isFinished": false }]);
    assert_eq!(library.call(Method::PATCH, "/api/me/progress/batch/update", batch).await.status, 200);
    let open = library.server.app(Method::GET, &path, &library.server.admin, None).await;
    assert_eq!(open.status, 404, "not finished means not started");

    let marks = format!("/api/me/item/{item}/bookmark");
    let made = library.call(Method::POST, &marks, json!({ "time": 3.7, "title": "here" })).await.ok();
    assert_eq!((&made["time"], &made["libraryItemId"]), (&json!(3), &json!(item)));
    library.call(Method::PATCH, &marks, json!({ "time": 3, "title": "there" })).await.ok();
    let all = library.get(&format!("/api/me/bookmarks/{item}")).await;
    assert_eq!(
        (all["bookmarks"].as_array().unwrap().len(), &all["bookmarks"][0]["title"]),
        (1, &json!("there"))
    );
    assert_eq!(library.get("/api/me").await["bookmarks"], all["bookmarks"]);
    let remove =
        async || library.server.app(Method::DELETE, &format!("{marks}/3"), &library.server.admin, None).await;
    assert_eq!(remove().await.status, 200);
    assert_eq!(remove().await.status, 404);
}

#[tokio::test]
async fn offline_listening_arrives_once_and_in_order() {
    let library = Library::new().await;
    let item = library.item("First").await;
    let now = library.server.inner.db.clone();
    let now: i64 = db::query_scalar("SELECT CAST(unixepoch('subsec') * 1000 AS BIGINT)")
        .fetch_one(&now.read)
        .await
        .unwrap();
    let local = |n: u8, at: i64, time: f64| {
        json!({ "id": format!("4f9f0a0e-2f0e-4c11-9a5e-00000000000{n}"), "libraryItemId": item, "episodeId": null,
                "mediaType": "book", "date": "2026-01-02", "startTime": 0, "currentTime": time,
                "timeListening": 60, "startedAt": at - 60_000, "updatedAt": at, "mediaPlayer": "exo-player" })
    };
    let mut lost = local(9, now, 1.0);
    lost["libraryItemId"] = json!("gone");
    let body = json!({ "deviceInfo": { "deviceId": "d" },
                       "sessions": [local(1, now - 7_200_000, 3.0), lost, local(2, now - 3_600_000, 6.0)] });
    for expected in [true, false] {
        let results = library.call(Method::POST, "/api/session/local-all", body.clone()).await.ok();
        let results = results["results"].as_array().unwrap().clone();
        // The first is out of date once the second is known.
        assert_eq!((&results[0]["success"], &results[0]["progressSynced"]), (&json!(true), &json!(expected)));
        assert_eq!(results[1]["success"], false);
        assert_eq!((&results[2]["success"], &results[2]["progressSynced"]), (&json!(true), &json!(true)));
    }
    let progress = async || library.get(&format!("/api/me/progress/{item}")).await["currentTime"].clone();
    assert_eq!(progress().await, 6.0);
    let stats = library.get("/api/me/listening-stats").await;
    assert_eq!(stats["days"], json!({ "2026-01-02": 120 }), "sending twice must not count twice");

    // Going back on another device was later, so it stands.
    library.server.put(&format!("/editions/{item}/progress"), json!({ "position_ms": 1000 })).await.ok();
    library.call(Method::POST, "/api/session/local", local(3, now - 1000, 8.0)).await;
    assert_eq!(progress().await, 1.0);
    // A phone whose clock is ahead must not lock the position.
    library.call(Method::POST, "/api/session/local", local(4, now + 86_400_000, 7.0)).await;
    assert_eq!(progress().await, 7.0);
    library.server.put(&format!("/editions/{item}/progress"), json!({ "position_ms": 2000 })).await.ok();
    assert_eq!(progress().await, 2.0);
}

#[tokio::test]
async fn people_see_only_what_is_theirs() {
    let library = Library::new().await;
    let item = library.item("First").await;
    audio(&library.server.media("other/Zed/Secret/1.mp3"), 3, &[]);
    let hidden = library.server.library("Hidden", "other").await;
    let secret =
        library.server.works(&format!("library={hidden}")).await[0]["id"].as_str().unwrap().to_owned();
    let secret = library.server.get(&format!("/works/{secret}")).await.ok()["editions"][0].clone();
    let (secret, secret_file) = (text(&secret["id"]).to_owned(), text(&secret["files"][0]["id"]).to_owned());
    let reader = library.server.user("reader", &[&library.id], false).await;
    let ask = async |method: Method, path: String, body: Option<Value>| {
        library.server.app(method, &path, &reader, body).await
    };
    let status = async |path: String| ask(Method::GET, path, None).await.status.as_u16();

    let all = ask(Method::GET, "/api/libraries".into(), None).await.ok();
    assert_eq!(all["libraries"].as_array().unwrap().len(), 1);
    let me = ask(Method::GET, "/api/me".into(), None).await.ok();
    assert_eq!(me["librariesAccessible"], json!([library.id]));
    assert_eq!((&me["permissions"]["download"], &me["type"]), (&json!(false), &json!("user")));
    for path in [
        format!("/api/libraries/{hidden}"),
        format!("/api/libraries/{hidden}/items"),
        format!("/api/libraries/{hidden}/search?q=secret"),
        format!("/api/items/{secret}"),
        format!("/api/items/{secret}/file/{secret_file}"),
        // Another book's address does not help.
        format!("/api/items/{item}/file/{secret_file}"),
        format!("/api/me/progress/{secret}"),
    ] {
        assert_eq!(status(path.clone()).await, 404, "{path}");
    }
    let play = ask(Method::POST, format!("/api/items/{secret}/play"), Some(json!({}))).await;
    assert_eq!(play.status, 404);
    let late = json!({ "id": "4f9f0a0e-2f0e-4c11-9a5e-000000000001", "libraryItemId": secret, "currentTime": 1, "updatedAt": 1 });
    assert_eq!(ask(Method::POST, "/api/session/local".into(), Some(late)).await.status, 404);

    // Listening is allowed without permission to download, as in the web client.
    let book = ask(Method::GET, format!("/api/items/{item}"), None).await.ok();
    let file = text(&book["media"]["audioFiles"][0]["ino"]).to_owned();
    assert_eq!(status(format!("/api/items/{item}/file/{file}")).await, 200);
    assert_eq!(status(format!("/api/items/{item}/file/{file}/download")).await, 403);
    let ebook = library.item("Only Text").await;
    assert_eq!(status(format!("/api/items/{ebook}/ebook")).await, 403);

    // One person's session is nobody else's, whatever their role.
    let session = library.play(&item).await;
    let id = text(&session["id"]);
    assert_eq!(status(format!("/api/session/{id}")).await, 404);
    let sync = ask(Method::POST, format!("/api/session/{id}/sync"), Some(json!({ "currentTime": 9 }))).await;
    assert_eq!(sync.status, 404);
    ask(Method::POST, format!("/api/session/{id}/close"), None).await;
    let track = format!("/public/session/{id}/track/1");
    assert_eq!(library.server.app(Method::GET, &track, "", None).await.status, 200, "still open");
    assert_eq!(status(format!("/api/me/progress/{item}")).await, 404);
}

#[tokio::test]
async fn an_audio_address_dies_with_the_sign_in() {
    let library = Library::new().await;
    let item = library.item("First").await;
    let reader = library.server.user("reader", &[&library.id], false).await;
    let start = async || {
        let play = format!("/api/items/{item}/play");
        let session = library.server.app(Method::POST, &play, &reader, Some(json!({}))).await.ok();
        format!("/public/session/{}/track/1", text(&session["id"]))
    };
    let status = async |path: &str| library.server.app(Method::GET, path, "", None).await.status.as_u16();
    let track = start().await;
    assert_eq!(status(&track).await, 200);
    // Losing the library, for a moment.
    let users = library.server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap().clone();
    let user = format!("/users/{}", text(&user["id"]));
    library.server.patch(&user, json!({ "library_ids": [] })).await;
    assert_eq!(status(&track).await, 404);
    library.server.patch(&user, json!({ "library_ids": [library.id] })).await;
    assert_eq!(status(&track).await, 200);
    // Forgotten in a drawer.
    db::query("UPDATE listening_sessions SET updated_at = updated_at - 90000000")
        .execute(&library.server.inner.db.write)
        .await
        .unwrap();
    assert_eq!(status(&track).await, 404);
    let track = start().await;
    assert_eq!(status(&track).await, 200);
    let sessions = library.server.send(Method::GET, "/auth/sessions", &reader, None).await.ok();
    let end = format!("/auth/sessions/{}", text(&sessions[0]["id"]));
    library.server.send(Method::DELETE, &end, &reader, None).await;
    assert_eq!(status(&track).await, 404);
}

#[tokio::test]
async fn media_addresses_take_a_token_and_nothing_else_does() {
    let library = Library::new().await;
    let item = library.item("The Left Hand of Darkness").await;
    let book = library.get(&format!("/api/items/{item}")).await;
    let file = format!("/api/items/{item}/file/{}", text(&book["media"]["audioFiles"][0]["ino"]));
    let admin = &library.server.admin;
    let status = async |path: String| library.server.app(Method::GET, &path, "", None).await.status.as_u16();
    assert_eq!(status(file.clone()).await, 401);
    assert_eq!(status(format!("{file}?token={admin}")).await, 200);
    assert_eq!(status(format!("{file}/download?token={admin}")).await, 200);
    assert_eq!(status(format!("{file}?token=junk")).await, 401);
    for path in ["/api/me", "/api/libraries", "/api/v1/works"] {
        assert_eq!(status(format!("{path}?token={admin}")).await, 401, "{path}");
    }

    let path = format!("/api/items/{item}/cover?width=200");
    assert_eq!(status(path.clone()).await, 401);
    assert_eq!(status(format!("{path}&token=junk")).await, 401);
    let reader = library.server.user("reader", &[&library.id], false).await;
    let cover = library.server.app(Method::GET, &path, &reader, None).await;
    assert_eq!(
        (cover.status.as_u16(), &cover.headers["content-type"]),
        (200, &"image/jpeg".parse().unwrap())
    );
    assert_eq!(cover.headers["cache-control"], "private, no-cache");
    let large = library
        .server
        .app(Method::GET, &format!("/api/items/{item}/cover?raw=1&token={admin}"), "", None)
        .await;
    assert!(large.bytes.len() > cover.bytes.len());
    assert_eq!(status(format!("/api/items/nope/cover?token={admin}")).await, 404);
    let without = library.item("First").await;
    assert_eq!(status(format!("/api/items/{without}/cover?token={admin}")).await, 404);

    // A cached copy must be revalidated against today's library permissions.
    let cached = async || {
        let request = Request::get(&path)
            .header("authorization", format!("Bearer {reader}"))
            .header("if-none-match", &cover.headers["etag"])
            .body(Body::empty())
            .unwrap();
        library.server.raw(request).await.status.as_u16()
    };
    assert_eq!(cached().await, 304);
    let users = library.server.get("/users").await.ok();
    let user = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap();
    library.server.patch(&format!("/users/{}", text(&user["id"])), json!({ "library_ids": [] })).await.ok();
    assert_eq!(cached().await, 404);
    assert_eq!(status(format!("{path}&token={reader}")).await, 404);
}

#[tokio::test]
async fn the_app_api_can_be_switched_off() {
    let server = Server::fresh(|config| config.app_api = false).await;
    let ping = server.app(Method::GET, "/ping", "", None).await;
    assert!(!String::from_utf8_lossy(&ping.bytes).contains("success"));
    assert_ne!(server.app(Method::POST, "/login", "", Some(json!({}))).await.status, 401);
    // On, it leaves the web client's own page alone and names what it can't do.
    let server = Server::new().await;
    assert_ne!(server.app(Method::GET, "/login", "", None).await.status, 405);
    assert_eq!(server.app(Method::GET, "/api/podcasts/feed", &server.admin, None).await.status, 404);
    assert_eq!(server.get("/works").await.status, 200);
}

#[tokio::test]
async fn an_open_app_hears_about_changes() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let library = Library::new().await;
    let item = library.item("First").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}/socket.io/?EIO=4&transport=websocket", listener.local_addr().unwrap());
    let router = library.server.router.clone();
    tokio::spawn(async move { axum::serve(listener, router).await });

    let open = async |token: &str| {
        let (mut socket, _) = tokio_tungstenite::connect_async(&address).await.unwrap();
        for message in ["40".to_owned(), format!("42{}", json!(["auth", token]))] {
            socket.send(Message::text(message)).await.unwrap();
        }
        let mut heard = Vec::new();
        for _ in 0..3 {
            heard.push(socket.next().await.unwrap().unwrap().into_text().unwrap().to_string());
        }
        assert!(heard[0].starts_with("0{") && heard[1].starts_with("40{"), "{heard:?}");
        (socket, heard.pop().unwrap())
    };
    assert!(open("junk").await.1.starts_with(r#"42["auth_failed""#));
    let reader = library.server.user("reader", &[&library.id], false).await;
    let (mut other, _) = open(&reader).await;
    let outsider = library.server.user("outsider", &[], false).await;
    let (mut shut_out, _) = open(&outsider).await;
    let (mut mine, greeting) = open(&library.server.admin).await;
    assert!(greeting.starts_with(r#"42["init""#) && greeting.contains(r#""username":"admin""#));

    // Some clients begin with a plain request and then move over.
    let plain = library.server.app(Method::GET, "/socket.io/?transport=polling&EIO=4", "", None).await;
    let greeting: Value = serde_json::from_slice(&plain.bytes[1..]).unwrap();
    assert_eq!((plain.bytes[0], &greeting["upgrades"]), (b'0', &json!(["websocket"])));
    let moved = format!("{address}&sid={}", text(&greeting["sid"]));
    let (mut moved, _) = tokio_tungstenite::connect_async(&moved).await.unwrap();
    moved.send(Message::text("2probe")).await.unwrap();
    assert_eq!(moved.next().await.unwrap().unwrap().into_text().unwrap().as_str(), "3probe");

    // From the web client to the app, and to nobody else.
    library.server.put(&format!("/editions/{item}/progress"), json!({ "position_ms": 4000 })).await.ok();
    // Generous: this is how long to wait for something that should come.
    let wait = std::time::Duration::from_secs(30);
    let news = tokio::time::timeout(wait, mine.next()).await.unwrap().unwrap().unwrap().into_text().unwrap();
    let news: Value = serde_json::from_str(&news[2..]).unwrap();
    assert_eq!(news[0], "user_item_progress_updated");
    assert_eq!(
        (&news[1]["data"]["currentTime"], &news[1]["data"]["libraryItemId"]),
        (&json!(4.0), &json!(item))
    );
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), other.next()).await;
    assert!(quiet.is_err(), "someone else heard it");

    let hear = async |socket: &mut tokio_tungstenite::WebSocketStream<_>| -> (String, Value) {
        let next = tokio::time::timeout(wait, socket.next()).await.expect("nothing arrived");
        let next = next.unwrap().unwrap().into_text().unwrap();
        serde_json::from_str(&next[2..]).unwrap()
    };

    // A collection, to everyone with the library, whoever made it and wherever.
    let new = json!({ "kind": "collection", "library_id": library.id, "name": "Set",
                      "edition_ids": [item] });
    let set = library.server.post("/lists", new).await.ok();
    for socket in [&mut mine, &mut other] {
        let (name, data) = hear(socket).await;
        assert_eq!((name.as_str(), &data["books"][0]["id"]), ("collection_added", &json!(item)));
    }
    assert_eq!(library.server.delete(&format!("/lists/{}", text(&set["id"]))).await.status, 204);
    for socket in [&mut mine, &mut other] {
        assert_eq!(hear(socket).await.0, "collection_removed");
    }

    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), shut_out.next()).await;
    assert!(quiet.is_err(), "a collection was told to someone without the library");

    // A playlist, only to its owner, and gone when an app takes its last book off.
    let body = json!({ "libraryId": library.id, "name": "Q", "items": [{ "libraryItemId": item }] });
    let list = library.call(Method::POST, "/api/playlists", body).await.ok();
    let id = text(&list["id"]);
    let (name, data) = hear(&mut mine).await;
    assert_eq!((name.as_str(), &data["items"][0]["libraryItemId"]), ("playlist_added", &json!(item)));
    library.server.patch(&format!("/lists/{id}"), json!({ "name": "Q2" })).await.ok();
    let (name, data) = hear(&mut mine).await;
    assert_eq!((name.as_str(), &data["name"]), ("playlist_updated", &json!("Q2")));
    let path = format!("/api/playlists/{id}/item/{item}");
    library.server.app(Method::DELETE, &path, &library.server.admin, None).await.ok();
    let (name, data) = hear(&mut mine).await;
    assert_eq!((name.as_str(), &data["items"]), ("playlist_removed", &json!([])));

    // Bookmarks made in the browser.
    library.server.put(&format!("/editions/{item}/bookmarks/2"), json!({ "title": "there" })).await.ok();
    let (name, data) = hear(&mut mine).await;
    assert_eq!((name.as_str(), &data["bookmarks"][0]["title"]), ("user_updated", &json!("there")));

    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), other.next()).await;
    assert!(quiet.is_err(), "someone else heard it");
}
