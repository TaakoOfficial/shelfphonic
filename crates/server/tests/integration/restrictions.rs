//! What an administrator may hold an account to: a last day, a number of things played at
//! once, and an age rating. Mostly attempts to get around them.

use shelfphonic_server::db;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::BodyExt;
use md5::{Digest, Md5};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::support::{PASSWORD, Reply, Server, audio, png};

fn now() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

async fn user_id(server: &Server, name: &str) -> String {
    let users = server.get("/users").await.ok();
    let found = users.as_array().unwrap().iter().find(|u| u["username"] == name).unwrap();
    found["id"].as_str().unwrap().to_owned()
}

async fn hold(server: &Server, name: &str, to: Value) -> Value {
    let id = user_id(server, name).await;
    server.patch(&format!("/users/{id}"), to).await.ok()
}

async fn status(server: &Server, method: Method, path: &str, token: &str, body: Option<Value>) -> u16 {
    server.app(method, path, token, body).await.status.as_u16()
}

async fn with_header(server: &Server, path: &str, name: &str, value: &str) -> Reply {
    let request = Request::get(path).header(name, value).body(Body::empty()).unwrap();
    server.raw(request).await
}

fn basic(username: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{username}:{password}")))
}

async fn app_password(server: &Server, token: &str, purpose: &str) -> String {
    let body = json!({ "name": "Reader", "purpose": purpose, "current_password": PASSWORD });
    let made = server.send(Method::POST, "/auth/app-passwords", token, Some(body)).await.ok();
    made["password"].as_str().unwrap().to_owned()
}

fn play_request() -> Value {
    json!({ "deviceInfo": { "deviceId": "d", "clientVersion": "1", "sdkVersion": 34 },
            "mediaPlayer": "exo-player", "forceDirectPlay": false, "forceTranscode": false })
}

fn kosync(username: &str, password: &str) -> Request<Body> {
    let key: String = Md5::digest(password).iter().map(|b| format!("{b:02x}")).collect();
    Request::get("/kosync/users/auth")
        .header("x-auth-user", username)
        .header("x-auth-key", key)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn an_expired_account_gets_in_by_no_way_at_all() {
    let server = Server::new().await;
    epub_rated(&server.media("lib/A/Book.epub"), "Book", "A", None);
    let library = server.library("Books", "lib").await;
    server.user("ada", &[&library], true).await;
    let session = server.login("ada", PASSWORD).await.ok();
    let token = session["access_token"].as_str().unwrap().to_owned();
    let refresh = session["refresh_token"].as_str().unwrap().to_owned();

    let made = json!({ "name": "script", "current_password": PASSWORD });
    let key = server.send(Method::POST, "/auth/api-keys", &token, Some(made)).await.ok();
    let key = key["key"].as_str().unwrap().to_owned();
    let opds = app_password(&server, &token, "opds").await;
    let reader = app_password(&server, &token, "koreader").await;
    let sign_in = Request::post("/login")
        .header("content-type", "application/json")
        .header("x-return-tokens", "true")
        .body(Body::from(json!({ "username": "ada", "password": PASSWORD }).to_string()))
        .unwrap();
    let app = server.raw(sign_in).await.ok();
    let app_token = app["user"]["accessToken"].as_str().unwrap().to_owned();
    let app_refresh = app["user"]["refreshToken"].as_str().unwrap().to_owned();

    let ways = async || {
        let renew = Request::post("/auth/refresh")
            .header("x-refresh-token", &app_refresh)
            .body(Body::empty())
            .unwrap();
        let body = json!({ "refresh_token": refresh });
        [
            ("password", server.login("ada", PASSWORD).await.status),
            ("access token", server.send(Method::GET, "/auth/me", &token, None).await.status),
            ("cookie", {
                let cookie = format!("shelfphonic_access={token}");
                with_header(&server, "/api/v1/auth/me", "cookie", &cookie).await.status
            }),
            ("api key", server.send(Method::GET, "/auth/me", &key, None).await.status),
            ("opds", with_header(&server, "/opds", "authorization", &basic("ada", &opds)).await.status),
            ("koreader", server.raw(kosync("ada", &reader)).await.status),
            ("app token", server.app(Method::GET, "/api/me", &app_token, None).await.status),
            ("app key", server.app(Method::GET, "/api/me", &key, None).await.status),
            ("app refresh", server.raw(renew).await.status),
            ("refresh", server.send(Method::POST, "/auth/refresh", "", Some(body)).await.status),
        ]
    };

    // Not yet: everything works up to the last moment.
    hold(&server, "ada", json!({ "expires_at": now() + 3_600_000 })).await;
    assert_eq!(server.send(Method::GET, "/auth/me", &token, None).await.status, 200);

    let held = hold(&server, "ada", json!({ "expires_at": now() - 1 })).await;
    assert_eq!(held["is_active"], true, "expiry is apart from being turned off");
    for (way, status) in ways().await {
        assert!(status == 401 || status == 403, "{way} still gets in: {status}");
    }

    // Lifted, and what was never revoked works again.
    hold(&server, "ada", json!({ "expires_at": null })).await;
    assert_eq!(server.login("ada", PASSWORD).await.status, 200);
    assert_eq!(server.send(Method::GET, "/auth/me", &key, None).await.status, 200);
    assert_eq!(with_header(&server, "/opds", "authorization", &basic("ada", &opds)).await.status, 200);
    assert_eq!(server.raw(kosync("ada", &reader)).await.status, 200);

    // Running out on its own, with nobody changing anything.
    hold(&server, "ada", json!({ "expires_at": now() + 1500 })).await;
    assert_eq!(server.send(Method::GET, "/auth/me", &key, None).await.status, 200);
    tokio::time::sleep(Duration::from_millis(1600)).await;
    for (way, status) in ways().await {
        assert!(status == 401 || status == 403, "{way} still gets in: {status}");
    }
}

#[tokio::test]
async fn the_last_administrator_cannot_be_locked_out() {
    let server = Server::new().await;
    let me = user_id(&server, "admin").await;
    let own = format!("/users/{me}");
    for at in [now() - 1, now() + 86_400_000] {
        server.patch(&own, json!({ "expires_at": at })).await.fails(409, "last_admin");
    }
    server.patch(&own, json!({ "expires_at": 0 })).await.fails(422, "invalid_expiry");

    // A second administrator who will lapse does not count as one who stays.
    let other = json!({ "username": "second", "password": PASSWORD, "role": "admin", "can_download": true,
        "can_edit": true, "all_libraries": true, "library_ids": [], "expires_at": now() + 86_400_000 });
    let other = server.post("/users", other).await.ok();
    let other = format!("/users/{}", other["id"].as_str().unwrap());
    server.patch(&own, json!({ "expires_at": now() + 1000 })).await.fails(409, "last_admin");
    server.patch(&own, json!({ "is_active": false })).await.fails(409, "last_admin");
    server.patch(&own, json!({ "role": "user" })).await.fails(409, "last_admin");

    // With one who stays, the first may be given a last day.
    server.patch(&other, json!({ "expires_at": null })).await.ok();
    server.patch(&own, json!({ "expires_at": now() + 86_400_000 })).await.ok();

    // Only administrators set any of this.
    let token = server.user("reader", &[], false).await;
    let id = user_id(&server, "reader").await;
    for body in [
        json!({ "expires_at": null }),
        json!({ "max_streams": null }),
        json!({ "max_age_rating": null }),
        json!({ "allow_unrated": true }),
    ] {
        let reply = server.send(Method::PATCH, &format!("/users/{id}"), &token, Some(body)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
    }
    let reader = format!("/users/{id}");
    server.patch(&reader, json!({ "max_streams": 0 })).await.fails(422, "invalid_stream_limit");
    server.patch(&reader, json!({ "max_age_rating": 19 })).await.fails(422, "invalid_age_rating");
}

/// An EPUB that says which ages it is for.
pub(crate) fn epub_rated(path: &Path, title: &str, author: &str, ages: Option<&str>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    let ages =
        ages.map(|a| format!("<meta property=\"schema:typicalAgeRange\">{a}</meta>")).unwrap_or_default();
    let opf = format!(
        "<package><metadata><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator>{ages}</metadata>\
         <manifest><item id=\"c\" href=\"c.png\" media-type=\"image/png\" properties=\"cover-image\"/>\
         <item id=\"t\" href=\"t.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
         <spine><itemref idref=\"t\"/></spine></package>"
    );
    let container = "<container><rootfiles><rootfile full-path=\"b.opf\"/></rootfiles></container>";
    for (name, data) in [
        ("META-INF/container.xml", container.as_bytes()),
        ("b.opf", opf.as_bytes()),
        ("t.xhtml", b"<html><body><p>Words.</p></body></html>".as_slice()),
        ("c.png", &png(300, 450)),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

struct Book {
    work: String,
    edition: String,
    file: String,
}

async fn book(server: &Server, title: &str) -> Book {
    let works = server.works("page_size=100").await;
    let found = works.iter().find(|w| w["title"] == title);
    let work = found.unwrap_or_else(|| panic!("no {title} in {works:?}"))["id"].as_str().unwrap().to_owned();
    let detail = server.get(&format!("/works/{work}")).await.ok();
    let edition = &detail["editions"][0];
    Book {
        edition: edition["id"].as_str().unwrap().to_owned(),
        file: edition["files"][0]["id"].as_str().unwrap().to_owned(),
        work,
    }
}

struct Shelf {
    server: Server,
    library: String,
    /// Rated 18 by its own file, in audio and as an ebook, and rated 6 and unrated others.
    grown: Book,
    text: Book,
    child: Book,
    unrated: Book,
}

async fn shelf() -> Shelf {
    let server = Server::new().await;
    let tags = |album, artist, composer, genre| {
        [("album", album), ("artist", artist), ("composer", composer), ("genre", genre)]
    };
    let mut grown = tags("Grown", "Adela Adult", "Deep Voice", "Horror").to_vec();
    grown.push(("ITUNESADVISORY", "1"));
    audio(&server.media("lib/Adela Adult/Dark Saga/1 - Grown/1.mp3"), 4, &grown);
    let child = tags("Child", "Kit Kind", "Soft Voice", "Animals");
    audio(&server.media("lib/Kit Kind/Bright Saga/1 - Child/1.mp3"), 4, &child);
    epub_rated(&server.media("lib/Adela Adult/Grown Text.epub"), "Grown Text", "Adela Adult", Some("16-"));
    epub_rated(&server.media("lib/Nan Nobody/Mystery.epub"), "Mystery", "Nan Nobody", None);
    let library = server.library("Books", "lib").await;
    let grown = book(&server, "Grown").await;
    let text = book(&server, "Grown Text").await;
    let child = book(&server, "Child").await;
    let unrated = book(&server, "Mystery").await;
    server.patch(&format!("/works/{}", child.work), json!({ "age_rating": 6 })).await.ok();
    Shelf { server, library, grown, text, child, unrated }
}

impl Shelf {
    /// Nothing that says a held-back book is there.
    #[track_caller]
    fn silent(&self, about: &str, reply: &[u8]) {
        let text = String::from_utf8_lossy(reply);
        for word in [
            "Grown",
            "Adela",
            "Deep Voice",
            "Horror",
            "Dark Saga",
            &self.grown.work,
            &self.grown.edition,
            &self.grown.file,
            &self.text.work,
            &self.text.edition,
            &self.text.file,
        ] {
            assert!(!text.contains(word), "{about} gives away {word}: {text}");
        }
    }
}

#[tokio::test]
async fn ratings_are_read_from_the_files_and_hand_edits_are_kept() {
    let shelf = shelf().await;
    let server = &shelf.server;
    let rating = async |work: &str| server.get(&format!("/works/{work}")).await.ok()["age_rating"].clone();
    assert_eq!(rating(&shelf.grown.work).await, 18, "an explicit recording");
    assert_eq!(rating(&shelf.text.work).await, 16, "an EPUB's age range");
    assert_eq!(rating(&shelf.unrated.work).await, Value::Null);

    let path = format!("/works/{}", shelf.grown.work);
    server.patch(&path, json!({ "age_rating": 19 })).await.fails(422, "invalid_age_rating");
    server.patch(&path, json!({ "age_rating": 12 })).await.ok();
    server.scan_with(&shelf.library, json!({ "full": true })).await;
    assert_eq!(rating(&shelf.grown.work).await, 12, "a scan leaves a hand edit alone");
    server.patch(&path, json!({ "age_rating": null })).await.ok();
    server.scan_with(&shelf.library, json!({ "full": true })).await;
    assert_eq!(rating(&shelf.grown.work).await, Value::Null, "cleared by hand stays cleared");
    server.patch(&path, json!({ "unlock": ["age_rating"] })).await.ok();
    server.scan_with(&shelf.library, json!({ "full": true })).await;
    assert_eq!(rating(&shelf.grown.work).await, 18);

    // Merging never makes a book milder.
    let into = format!("/works/{}/merge", shelf.child.work);
    server.post(&into, json!({ "work_ids": [shelf.text.work] })).await.ok();
    assert_eq!(rating(&shelf.child.work).await, 16);
    let split = format!("/editions/{}/split", shelf.text.edition);
    server.post(&split, json!({})).await.ok();
    let editions: Option<i64> = db::query_scalar(
        "SELECT w.age_rating FROM works w JOIN editions e ON e.work_id = w.id WHERE e.id = ?",
    )
    .bind(&shelf.text.edition)
    .fetch_one(&server.inner.db.read)
    .await
    .unwrap();
    assert_eq!(editions, Some(16), "a book split off keeps the rating");
}

#[tokio::test]
async fn a_held_back_account_finds_no_trace_of_higher_rated_books() {
    let shelf = shelf().await;
    let server = &shelf.server;
    let reader = server.user("reader", &[&shelf.library], true).await;
    let (grown, text) = (&shelf.grown, &shelf.text);

    // While still allowed everything, the account leaves traces all over.
    let put = async |path: String, body: Value| {
        server.send(Method::PUT, &path, &reader, Some(body)).await.ok();
    };
    put(format!("/editions/{}/progress", grown.edition), json!({ "position_ms": 1000 })).await;
    put(format!("/editions/{}/reading", text.edition), json!({ "location": "0:0", "fraction": 0.2 })).await;
    put(format!("/editions/{}/bookmarks/1", grown.edition), json!({ "title": "Here" })).await;
    let collection = json!({ "kind": "collection", "library_id": shelf.library, "name": "Winter",
                             "edition_ids": [grown.edition, shelf.child.edition] });
    let collection = server.post("/lists", collection).await.ok();
    let collection = format!("/lists/{}", collection["id"].as_str().unwrap());
    let playlist = json!({ "kind": "playlist", "library_id": shelf.library, "name": "Mine",
                           "edition_ids": [grown.edition, shelf.child.edition] });
    server.send(Method::POST, "/lists", &reader, Some(playlist)).await.ok();
    let play = format!("/api/items/{}/play", grown.edition);
    let session = server.app(Method::POST, &play, &reader, Some(play_request())).await.ok();
    let session = session["id"].as_str().unwrap().to_owned();
    let sync = json!({ "timeListened": 5, "currentTime": 2, "duration": 4 });
    let path = format!("/api/session/{session}/sync");
    assert_eq!(status(server, Method::POST, &path, &reader, Some(sync.clone())).await, 200);
    let opds = app_password(server, &reader, "opds").await;

    let held = hold(server, "reader", json!({ "max_age_rating": 12 })).await;
    assert_eq!((&held["max_age_rating"], &held["allow_unrated"]), (&json!(12), &json!(false)));

    // Lists of books, people and numbers.
    for path in [
        "/works?page_size=100",
        "/works?q=grown",
        "/works?q=adela",
        "/works?q=grwon",
        "/authors",
        "/narrators",
        "/series",
        "/genres",
        "/libraries",
        "/lists",
        "/listening",
        "/statistics",
        &collection,
    ] {
        let reply = server.send(Method::GET, path, &reader, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        shelf.silent(path, &reply.bytes);
    }
    let seen = server.send(Method::GET, "/libraries", &reader, None).await.ok();
    assert_eq!(seen[0]["work_count"], 1);

    // Asked for outright.
    for (method, path, body) in [
        (Method::GET, format!("/works/{}", grown.work), None),
        (Method::GET, format!("/works/{}/cover", grown.work), None),
        (Method::GET, format!("/works/{}/cover", text.work), None),
        (Method::GET, format!("/files/{}/content", grown.file), None),
        (Method::GET, format!("/files/{}/stream", grown.file), None),
        (Method::GET, format!("/files/{}/converted", grown.file), None),
        (Method::GET, format!("/files/{}/content", text.file), None),
        (Method::GET, format!("/editions/{}/download", grown.edition), None),
        (Method::GET, format!("/editions/{}/download", text.edition), None),
        (Method::GET, format!("/editions/{}/progress", grown.edition), None),
        (Method::PUT, format!("/editions/{}/progress", grown.edition), Some(json!({ "position_ms": 2 }))),
        (Method::GET, format!("/editions/{}/reading", text.edition), None),
        (Method::GET, format!("/editions/{}/reading/book", text.edition), None),
        (Method::GET, format!("/editions/{}/bookmarks", grown.edition), None),
        (Method::PUT, format!("/editions/{}/bookmarks/2", grown.edition), Some(json!({ "title": "x" }))),
        (Method::GET, format!("/editions/{}/annotations", text.edition), None),
        (Method::PUT, format!("/streams/{}", grown.edition), Some(json!({ "playing": true }))),
        (
            Method::POST,
            "/lists".to_owned(),
            Some(json!({ "kind": "playlist", "name": "New",
            "library_id": shelf.library, "edition_ids": [grown.edition] })),
        ),
    ] {
        let reply = server.send(method, &path, &reader, body).await;
        assert!(matches!(reply.status.as_u16(), 404 | 422), "{path}: {}", reply.status);
        shelf.silent(&path, &reply.bytes);
    }

    // A smart collection made by someone who may see everything.
    let rules =
        json!({ "match": "all", "conditions": [{ "field": "added", "op": "within_days", "value": "1" }] });
    let preview = json!({ "library_id": shelf.library, "rules": rules });
    let reply = server.send(Method::POST, "/smart-collections/preview", &reader, Some(preview)).await;
    shelf.silent("smart preview", &reply.bytes);

    // The apps' routes, with what was started before the limit.
    let items = format!("/api/libraries/{}", shelf.library);
    for path in [
        format!("{items}/items"),
        format!("{items}/items?limit=0&minified=1"),
        format!("{items}/filterdata"),
        format!("{items}/series"),
        format!("{items}/authors"),
        format!("{items}/narrators"),
        format!("{items}/personalized"),
        format!("{items}/search?q=grown"),
        format!("{items}/search?q=adela"),
        format!("{items}/stats"),
        format!("{items}/collections"),
        format!("{items}/playlists"),
        "/api/collections".to_owned(),
        "/api/playlists".to_owned(),
        "/api/me".to_owned(),
        "/api/me/items-in-progress".to_owned(),
        "/api/me/listening-stats".to_owned(),
        "/api/me/listening-sessions".to_owned(),
    ] {
        let reply = server.app(Method::GET, &path, &reader, None).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        shelf.silent(&path, &reply.bytes);
    }
    let batch = json!({ "libraryItemIds": [grown.edition, text.edition] });
    let reply = server.app(Method::POST, "/api/items/batch/get", &reader, Some(batch)).await;
    shelf.silent("batch", &reply.bytes);
    for (method, path, body) in [
        (Method::GET, format!("/api/items/{}", grown.edition), None),
        (Method::GET, format!("/api/items/{}", text.edition), None),
        (Method::GET, format!("/api/items/{}/cover", grown.edition), None),
        (Method::POST, play.clone(), Some(play_request())),
        (Method::GET, format!("/api/items/{}/file/{}", grown.edition, grown.file), None),
        (Method::GET, format!("/api/items/{}/file/{}/download", grown.edition, grown.file), None),
        (Method::GET, format!("/api/items/{}/ebook", text.edition), None),
        (Method::GET, format!("/api/items/{}/ebook/{}", text.edition, text.file), None),
        (Method::GET, format!("/public/session/{session}/track/1"), None),
        (Method::POST, format!("/api/session/{session}/sync"), Some(sync)),
        (Method::GET, format!("/api/me/progress/{}", grown.edition), None),
        (Method::PATCH, format!("/api/me/progress/{}", grown.edition), Some(json!({ "isFinished": true }))),
        (
            Method::POST,
            format!("/api/me/item/{}/bookmark", grown.edition),
            Some(json!({ "time": 3, "title": "x" })),
        ),
    ] {
        let reply = server.app(method, &path, &reader, body).await;
        assert!(!reply.status.is_success(), "{path}: {}", reply.status);
        shelf.silent(&path, &reply.bytes);
    }

    // The catalogues for reading apps.
    let auth = basic("reader", &opds);
    for path in [
        "/opds/books",
        "/opds/recent",
        "/opds/authors",
        "/opds/series",
        "/opds/libraries",
        "/opds/books?q=grown",
        "/opds/v2/books",
        "/opds/v2/recent",
        "/opds/v2/authors",
        "/opds/v2/series",
        "/opds/v2/books?q=grown",
    ] {
        let reply = with_header(server, path, "authorization", &auth).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        // A search repeats what was asked for.
        if !path.contains("q=") {
            shelf.silent(path, &reply.bytes);
        } else {
            assert!(!String::from_utf8_lossy(&reply.bytes).contains("Adela"), "{path}");
        }
    }
    for path in [
        format!("/opds/covers/{}", text.work),
        format!("/opds/files/{}", text.file),
        format!("/opds/v2/covers/{}", text.work),
        format!("/opds/v2/files/{}", text.file),
        format!("/opds/v2/publications/{}", text.work),
    ] {
        let reply = with_header(server, &path, "authorization", &auth).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }

    // The allowed book is all still there, and unrated ones only if said so.
    let titles = async || {
        let page = server.send(Method::GET, "/works", &reader, None).await.ok();
        let of = |w: &Value| w["title"].as_str().unwrap().to_owned();
        page["items"].as_array().unwrap().iter().map(of).collect::<Vec<_>>()
    };
    assert_eq!(titles().await, ["Child"]);
    hold(server, "reader", json!({ "allow_unrated": true })).await;
    assert_eq!(titles().await, ["Child", "Mystery"]);
    hold(server, "reader", json!({ "allow_unrated": false, "max_age_rating": 5 })).await;
    assert!(titles().await.is_empty());
    server
        .send(Method::GET, &format!("/works/{}", shelf.unrated.work), &reader, None)
        .await
        .fails(404, "work_not_found");
    hold(server, "reader", json!({ "max_age_rating": null })).await;
    assert_eq!(titles().await.len(), 4);
}

#[tokio::test]
async fn a_held_back_account_cannot_lift_its_own_limit() {
    let shelf = shelf().await;
    let server = &shelf.server;
    let editor = json!({ "username": "editor", "password": PASSWORD, "role": "user", "can_download": true,
        "can_edit": true, "all_libraries": true, "library_ids": [], "max_age_rating": 12 });
    server.post("/users", editor).await.ok();
    let editor = server.login("editor", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let path = format!("/works/{}", shelf.child.work);
    for body in
        [json!({ "age_rating": 0 }), json!({ "age_rating": null }), json!({ "unlock": ["age_rating"] })]
    {
        server.send(Method::PATCH, &path, &editor, Some(body)).await.fails(403, "forbidden");
    }
    server.send(Method::PATCH, &path, &editor, Some(json!({ "title": "Child" }))).await.ok();
    // Nor get at a held-back book by joining it to one it can see.
    let into = format!("{path}/merge");
    let reply =
        server.send(Method::POST, &into, &editor, Some(json!({ "work_ids": [shelf.grown.work] }))).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let edit = format!("/works/{}", shelf.grown.work);
    let reply = server.send(Method::PATCH, &edit, &editor, Some(json!({ "title": "Child" }))).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

/// The start of a response, with the rest still to be read.
async fn open(server: &Server, path: &str, token: &str) -> (u16, Body) {
    let request = Request::get(path).header("authorization", format!("Bearer {token}"));
    let response = server.router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
    (response.status().as_u16(), response.into_body())
}

#[tokio::test]
async fn no_more_is_played_at_once_than_the_account_may() {
    let shelf = shelf().await;
    let server = &shelf.server;
    let first = server.user("listener", &[&shelf.library], false).await;
    let second = server.login("listener", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    hold(server, "listener", json!({ "max_streams": 1 })).await;

    let one = format!("/api/v1/files/{}/stream", shelf.grown.file);
    let other = format!("/api/v1/files/{}/stream", shelf.child.file);
    let get = async |path: &str, token: &str| status(server, Method::GET, path, token, None).await;
    let beat = async |edition: &str, token: &str, playing: bool| {
        let body = Some(json!({ "playing": playing }));
        status(server, Method::PUT, &format!("/api/v1/streams/{edition}"), token, body).await
    };

    let (status_one, sending) = open(server, &one, &first).await;
    assert_eq!(status_one, 200);
    // Neither another device, nor another file, nor another way of asking.
    assert_eq!(get(&one, &second).await, 409);
    assert_eq!(get(&other, &second).await, 409);
    assert_eq!(get(&format!("/api/v1/files/{}/converted", shelf.child.file), &second).await, 409);
    assert_eq!(beat(&shelf.child.edition, &second, true).await, 409);
    for path in [
        format!("/api/items/{}/play", shelf.child.edition),
        format!("/api/items/{}/play", shelf.grown.edition),
    ] {
        assert_eq!(status(server, Method::POST, &path, &second, Some(play_request())).await, 409, "{path}");
    }
    let track = format!("/api/items/{}/file/{}", shelf.child.edition, shelf.child.file);
    assert_eq!(get(&track, &second).await, 409);
    server
        .send(Method::GET, &format!("/files/{}/stream", shelf.child.file), &second, None)
        .await
        .fails(409, "stream_limit");

    // The one playing carries on, and may seek.
    assert_eq!(get(&one, &first).await, 200);
    assert_eq!(beat(&shelf.grown.edition, &first, true).await, 204);

    // Paused, its place may be taken, and what it was being sent ends.
    assert_eq!(beat(&shelf.grown.edition, &first, false).await, 204);
    assert_eq!(beat(&shelf.child.edition, &second, true).await, 204);
    assert!(sending.collect().await.is_err(), "the stream taken over goes on");
    assert_eq!(get(&one, &first).await, 409);

    // Closing gives the place up; nobody else can close it.
    let release = format!("/api/v1/streams/{}", shelf.child.edition);
    assert_eq!(status(server, Method::DELETE, &release, &first, None).await, 204);
    assert_eq!(get(&one, &first).await, 409);
    assert_eq!(status(server, Method::DELETE, &release, &second, None).await, 204);
    let (again, sending) = open(server, &one, &first).await;
    assert_eq!(again, 200);
    assert_eq!(
        status(
            server,
            Method::DELETE,
            &release.replace(&shelf.child.edition, &shelf.grown.edition),
            &first,
            None
        )
        .await,
        204
    );
    assert!(sending.collect().await.is_err(), "released, but still sending");

    // An app's session: playing another thing ends the first, closing ends it.
    let play = format!("/api/items/{}/play", shelf.child.edition);
    let session = server.app(Method::POST, &play, &first, Some(play_request())).await.ok();
    let session = session["id"].as_str().unwrap().to_owned();
    let track = format!("/public/session/{session}/track/1");
    assert_eq!(status(server, Method::GET, &track, "", None).await, 200);
    assert_eq!(get(&one, &second).await, 409);
    let close = format!("/api/session/{session}/close");
    assert_eq!(status(server, Method::POST, &close, &first, None).await, 200);
    assert_eq!(get(&one, &second).await, 200);

    // Two places are two, and lifting the limit lifts it.
    hold(server, "listener", json!({ "max_streams": 2 })).await;
    assert_eq!(get(&one, &second).await, 200);
    assert_eq!(get(&other, &first).await, 200);
    assert_eq!(beat(&shelf.text.edition, &first, true).await, 409);
    hold(server, "listener", json!({ "max_streams": null })).await;
    assert_eq!(beat(&shelf.text.edition, &first, true).await, 204);
}

#[tokio::test]
async fn nothing_held_back_arrives_by_the_socket_or_as_an_answered_request() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let shelf = shelf().await;
    let server = &shelf.server;
    let reader = server.user("reader", &[&shelf.library], false).await;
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
    // Held back after the socket was opened.
    hold(server, "reader", json!({ "max_age_rating": 12 })).await;
    let collection = json!({ "kind": "collection", "library_id": shelf.library, "name": "Winter",
                             "edition_ids": [shelf.grown.edition, shelf.child.edition] });
    server.post("/lists", collection).await.ok();
    let news = tokio::time::timeout(Duration::from_secs(30), socket.next()).await;
    let news = news.expect("nothing arrived").unwrap().unwrap().into_text().unwrap();
    assert!(news.contains("collection_added") && news.contains("Child"), "{news}");
    shelf.silent("socket", news.as_bytes());

    // An account that runs out is hung up on rather than told more.
    hold(server, "reader", json!({ "expires_at": now() - 1 })).await;
    let collection = json!({ "kind": "collection", "library_id": shelf.library, "name": "Spring",
                             "edition_ids": [shelf.child.edition] });
    server.post("/lists", collection).await.ok();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(30), socket.next()).await;
        match next.expect("still connected") {
            Some(Ok(Message::Text(text))) => assert!(!text.contains("Spring"), "{text}"),
            Some(Ok(Message::Close(_)) | Err(_)) | None => break,
            Some(Ok(_)) => {}
        }
    }

    hold(server, "reader", json!({ "expires_at": null })).await;
    let reader = server.login("reader", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let wanted = json!({ "title": "Grown", "author": "Adela Adult", "kind": "audiobook" });
    let asked = server.send(Method::POST, "/requests", &reader, Some(wanted)).await.ok();
    let fulfil = format!("/requests/{}/fulfil", asked["id"].as_str().unwrap());
    server.post(&fulfil, json!({ "work_id": shelf.grown.work })).await.fails(422, "book_not_visible");
    server.post(&fulfil, json!({ "work_id": shelf.child.work })).await.ok();
}
