//! What plugins can do beyond being asked for something: hold a library, keep their events
//! across a restart, ask for more than a scan, and answer for many books at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use shelfphonic_server::db;
use tower::ServiceExt;

use crate::plugins::{Example, id_of, install, server, wait_for};
use crate::support::{Server, audio, epub, png};

async fn library(server: &Server) -> Value {
    server.get("/libraries").await.ok()[0].clone()
}

async fn scanned(server: &Server) -> Value {
    let job = server.jobs().await[0]["id"].as_str().unwrap().to_owned();
    server.wait_for_job(&job).await
}

/// The first file of the only audiobook.
async fn track(server: &Server) -> String {
    let works = server.works("").await;
    let tides = works.iter().find(|w| w["title"] == "Tides").unwrap_or_else(|| panic!("{works:?}"));
    let work = server.get(&format!("/works/{}", tides["id"].as_str().unwrap())).await.ok();
    work["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned()
}

/// The answer to a request for part of a file, and its bytes if they all arrived.
async fn stream(server: &Server, file: &str, range: &str) -> (StatusCode, Option<Vec<u8>>) {
    let request = Request::get(format!("/api/v1/files/{file}/stream"))
        .header("authorization", format!("Bearer {}", server.admin))
        .header(header::RANGE, range)
        .body(Body::empty())
        .unwrap();
    let response = server.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.ok().map(|body| body.to_bytes().to_vec());
    (status, bytes)
}

#[tokio::test]
async fn a_library_can_be_read_through_a_storage_plugin() {
    let server = server().await;
    // Two files to a page, so that the listing takes several.
    let mut example = Example::start_with(&[("PLUGIN_PAGE", "2")]);
    let book = example.path("shelf/books/Ann/Tides");
    let tags = [("album", "Tides"), ("artist", "Ann")];
    audio(&book.join("01.mp3"), 1, &tags);
    audio(&book.join("02.mp3"), 1, &tags);
    epub(&example.path("shelf/books/Bo/Reeds.epub"), "Reeds", "Bo");
    epub(&example.path("shelf/books/.hidden/Secret.epub"), "Secret", "Nobody");
    epub(&example.path("shelf/elsewhere/Other.epub"), "Other", "Nobody");
    let original = std::fs::read(book.join("01.mp3")).unwrap();

    let (plugin, secret) = install(&server, &example.address).await;
    std::fs::write(example.path("secret"), secret).unwrap();
    let id = id_of(&plugin);

    let new = |folder: &str| json!({ "name": "Shelf", "plugin": { "plugin": id, "folder": folder } });
    for folder in ["../books", "books/..", "books/../..", "books\\Ann"] {
        server.post("/libraries", new(folder)).await.fails(422, "invalid_folder");
    }
    server.post("/libraries", new("nothing")).await.fails(422, "plugin_folder_unreachable");

    let made = server.post("/libraries", new("books")).await.ok();
    let location = made["locations"][0].clone();
    assert_eq!(location["kind"], "plugin");
    assert_eq!(location["path"], format!("plugin://{}/books", plugin["plugin_key"].as_str().unwrap()));
    let job = scanned(&server).await;
    assert_eq!(job["state"], "completed", "{job}");
    // Nothing hidden, and nothing outside the folder.
    assert_eq!(job["progress"]["added"], 2, "{job}");
    assert_eq!(server.works("").await.len(), 2);
    let library_id = made["id"].as_str().unwrap().to_owned();
    let again = json!({ "plugin": id, "folder": "books" });
    server
        .post(&format!("/libraries/{library_id}/plugin-folder"), again)
        .await
        .fails(409, "plugin_folder_added");

    let file = track(&server).await;
    let (status, bytes) = stream(&server, &file, "bytes=10-19").await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes.unwrap(), original[10..20]);

    server.delete(&format!("/plugins/{id}")).await.fails(409, "plugin_in_use");

    // Turned off, or gone, it takes nothing from the library.
    server.patch(&format!("/plugins/{id}"), json!({ "enabled": false })).await.ok();
    let job = server.scan(&library_id).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(library(&server).await["missing_count"], 0);
    server.patch(&format!("/plugins/{id}"), json!({ "enabled": true })).await.ok();
    let job = server.scan(&library_id).await;
    assert_eq!(job["progress"]["unchanged"], 2, "{job}");

    // A file taken away while it answers is noticed.
    std::fs::remove_file(example.path("shelf/books/Bo/Reeds.epub")).unwrap();
    let job = server.scan(&library_id).await;
    assert_eq!(job["progress"]["missing"], 1, "{job}");

    example.stop();
    let job = server.scan(&library_id).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(library(&server).await["missing_count"], 1);
    assert_eq!(library(&server).await["locations"][0]["status"], "offline");

    let location = location["id"].as_str().unwrap();
    server.delete(&format!("/libraries/{library_id}/locations/{location}")).await.ok();
    assert_eq!(server.delete(&format!("/plugins/{id}")).await.status, StatusCode::NO_CONTENT);
}

/// What a scripted plugin answers: a status, a `content-range` and a body.
pub(super) type Answer = (u16, Option<String>, Vec<u8>);

pub(super) fn ok(value: Value) -> Answer {
    (200, None, value.to_string().into_bytes())
}

type Script = Box<dyn FnMut(&str, &Value) -> Answer + Send>;

/// A plugin whose every answer a test writes.
#[derive(Clone)]
pub(super) struct Scripted {
    manifest: Value,
    answer: Arc<Mutex<Script>>,
    calls: Arc<Mutex<Vec<Value>>>,
}

async fn scripted_answer(State(this): State<Scripted>, request: axum::extract::Request) -> Response {
    let path = request.uri().path().to_owned();
    if path == "/manifest" {
        return this.manifest.to_string().into_response();
    }
    let body = axum::body::to_bytes(request.into_body(), 1024 * 1024).await.unwrap_or_else(|_| Bytes::new());
    let call: Value = serde_json::from_slice(&body).unwrap();
    this.calls.lock().unwrap().push(call.clone());
    let operation = call["operation"].as_str().unwrap().to_owned();
    let (status, range, body) = (this.answer.lock().unwrap())(&operation, &call["input"]);
    let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
    if let Some(range) = range {
        response.headers_mut().insert(header::CONTENT_RANGE, range.parse().unwrap());
    }
    response
}

impl Scripted {
    pub(super) async fn start(
        kinds: &[&str],
        permissions: &[&str],
        answer: impl FnMut(&str, &Value) -> Answer + Send + 'static,
    ) -> (Self, String) {
        let this = Self {
            manifest: json!({
                "manifest": 1, "id": "org.example.scripted", "name": "Scripted", "version": "1",
                "protocols": [1], "kinds": kinds, "permissions": permissions
            }),
            answer: Arc::new(Mutex::new(Box::new(answer))),
            calls: Arc::default(),
        };
        let router = Router::new().fallback(scripted_answer).with_state(this.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (this, address)
    }

    fn answer(&self, answer: impl FnMut(&str, &Value) -> Answer + Send + 'static) {
        *self.answer.lock().unwrap() = Box::new(answer);
    }

    pub(super) fn calls(&self) -> Vec<Value> {
        self.calls.lock().unwrap().clone()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    SecondPage,
    Everything,
    Short,
    Long,
}

/// Storage holding the given files, two to a page, going wrong as asked. It also names
/// files that would be outside its folder.
fn storage(files: Arc<HashMap<String, Vec<u8>>>, fault: Fault) -> impl FnMut(&str, &Value) -> Answer + Send {
    move |operation, input| {
        if fault == Fault::Everything {
            return (500, None, Vec::new());
        }
        let path = input["path"].as_str().unwrap_or_default();
        match operation {
            "storage.stat" if path.is_empty() => ok(json!({ "folder": true })),
            "storage.stat" => match files.get(path) {
                Some(bytes) => ok(json!({ "size": bytes.len(), "modified_ms": 1 })),
                None => (404, None, Vec::new()),
            },
            "storage.list" => {
                let mut names: Vec<&String> = files.keys().collect();
                names.sort();
                let after = input["cursor"].as_str().unwrap_or_default();
                if fault == Fault::SecondPage && !after.is_empty() {
                    return (500, None, Vec::new());
                }
                let rest: Vec<&String> = names.into_iter().filter(|n| n.as_str() > after).collect();
                let page = &rest[..rest.len().min(2)];
                let mut listed: Vec<Value> = page
                    .iter()
                    .map(|n| json!({ "path": n, "size": files[*n].len(), "modified_ms": 1 }))
                    .collect();
                if after.is_empty() {
                    for path in ["../outside.epub", "/etc/passwd", "Ann/../../x.epub", "C:\\x.epub"] {
                        listed.push(json!({ "path": path, "size": 4, "modified_ms": 1 }));
                    }
                }
                let cursor = (rest.len() > page.len()).then(|| page.last().unwrap());
                ok(json!({ "files": listed, "cursor": cursor }))
            }
            "storage.read" => {
                let Some(bytes) = files.get(path) else { return (404, None, Vec::new()) };
                let (Some(start), Some(end)) = (input["start"].as_u64(), input["end"].as_u64()) else {
                    return (200, None, bytes.clone());
                };
                let (start, end) = (start as usize, end as usize);
                let mut part = bytes[start..end].to_vec();
                match fault {
                    Fault::Short => part.truncate(part.len() / 2),
                    Fault::Long => part.extend_from_slice(&bytes[..]),
                    _ => {}
                }
                (206, Some(format!("bytes {start}-{}/{}", end - 1, bytes.len())), part)
            }
            _ => (400, None, Vec::new()),
        }
    }
}

#[tokio::test]
async fn a_storage_plugin_that_goes_wrong_loses_no_books_and_gives_no_wrong_bytes() {
    let server = server().await;
    let made = tempfile::tempdir().unwrap();
    let tags = [("album", "Tides"), ("artist", "Ann")];
    let mut files = HashMap::new();
    for name in ["01.mp3", "02.mp3", "03.mp3"] {
        audio(&made.path().join(name), 1, &tags);
        files.insert(format!("Ann/Tides/{name}"), std::fs::read(made.path().join(name)).unwrap());
    }
    let original = files["Ann/Tides/01.mp3"].clone();
    let files = Arc::new(files);
    let (scripted, address) =
        Scripted::start(&["storage"], &["storage.read"], storage(files.clone(), Fault::None)).await;
    let id = id_of(&install(&server, &address).await.0);
    let new = json!({ "name": "Shelf", "plugin": { "plugin": id } });
    let library_id = server.post("/libraries", new).await.ok()["id"].as_str().unwrap().to_owned();
    let job = scanned(&server).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(library(&server).await["missing_count"], 0);
    let before = server.works("").await;
    assert_eq!(before.len(), 1, "{before:?}");
    // What would have been outside was never asked for.
    let asked = scripted.calls();
    assert!(
        asked.iter().all(|c| {
            let path = c["input"]["path"].as_str().unwrap_or_default();
            !path.contains("..") && !path.starts_with('/') && !path.contains('\\')
        }),
        "{asked:?}"
    );

    let file = track(&server).await;
    scripted.answer(storage(files.clone(), Fault::Short));
    let (status, bytes) = stream(&server, &file, "bytes=10-19").await;
    assert!(status != StatusCode::PARTIAL_CONTENT || bytes.is_none(), "{status} {bytes:?}");
    scripted.answer(storage(files.clone(), Fault::Long));
    let (_, bytes) = stream(&server, &file, "bytes=20-29").await;
    assert!(bytes.as_ref().is_none_or(|b| b == &original[20..30]), "{bytes:?}");

    for fault in [Fault::SecondPage, Fault::Everything] {
        scripted.answer(storage(files.clone(), fault));
        let job = server.scan(&library_id).await;
        assert_eq!(job["progress"]["missing"], 0, "{job}");
        assert_eq!(library(&server).await["missing_count"], 0);
        assert_eq!(server.works("").await, before);
    }
}

#[tokio::test]
async fn events_waiting_for_a_plugin_are_kept_through_a_restart() {
    let server = server().await;
    let (scripted, address) =
        Scripted::start(&["notifications"], &["events.request.created"], |_, _| (500, None, Vec::new()))
            .await;
    install(&server, &address).await;
    let body = json!({ "title": "Dune", "author": "A", "kind": "ebook" });
    server.post("/requests", body).await.ok();
    wait_for("the first attempt", async || !scripted.calls().is_empty()).await;
    let waiting = async |server: &Server| -> i64 {
        db::query_scalar("SELECT COUNT(*) FROM plugin_deliveries")
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap()
    };
    server.inner.jobs.shutdown().await;
    assert_eq!(waiting(&server).await, 1);
    let first = scripted.calls()[0]["input"]["id"].clone();
    let sent = scripted.calls().len();

    scripted.answer(|_, _| ok(json!({})));
    let server = server.restart(|config| config.plugin_allow = vec!["127.0.0.1/32".into()]).await;
    wait_for("delivery", async || waiting(&server).await == 0).await;
    let calls = scripted.calls();
    assert!(calls.len() > sent);
    let last = calls.last().unwrap();
    assert_eq!((&last["input"]["event"], &last["input"]["id"]), (&json!("request.created"), &first));
}

#[tokio::test]
async fn actions_are_done_only_as_approved_and_only_so_often() {
    let server = server().await;
    let asks = json!({ "actions": [
        { "type": "create_backup" }, { "type": "refresh_podcasts" },
        { "type": "scan_library", "library_id": "x" }, { "type": "delete_everything" }
    ] });
    let reply = asks.clone();
    let (_, address) =
        Scripted::start(&["automation"], &["backups.create", "podcasts.refresh"], move |_, _| {
            ok(reply.clone())
        })
        .await;
    let id = id_of(&install(&server, &address).await.0);
    let run = format!("/plugins/{id}/run");
    let report = server.post(&run, json!({})).await.ok();
    assert_eq!(report["done"], json!(["A backup of the database was taken."]), "{report}");
    let refused = report["refused"].to_string();
    for said in ["no podcasts", "not approved", "does not do"] {
        assert!(refused.contains(said), "{said}: {refused}");
    }
    let taken = || {
        std::fs::read_dir(server.data().join("backups"))
            .unwrap()
            .filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with("plugin-"))
            .count()
    };
    assert_eq!(taken(), 1);

    // A restart does not give it another turn.
    let server = server.restart(|config| config.plugin_allow = vec!["127.0.0.1/32".into()]).await;
    let report = server.post(&run, json!({})).await.ok();
    assert_eq!(report["done"], json!([]));
    assert!(report["refused"].to_string().contains("less than a day ago"), "{report}");
    let audit: Vec<String> = db::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'plugin.%'")
        .fetch_all(&server.inner.db.read)
        .await
        .unwrap();
    assert_eq!(audit.iter().filter(|a| *a == "plugin.backup_created").count(), 1, "{audit:?}");
}

#[tokio::test]
async fn many_books_can_be_looked_up_through_a_plugin() {
    let server = server().await;
    let example = Example::start();
    std::fs::create_dir(example.path("covers")).unwrap();
    std::fs::write(example.path("covers/e.png"), png(700, 1000)).unwrap();
    let records = json!([{
        "id": "persuasion", "title": "Persuasion", "authors": ["Jane Austen"], "published_year": 1817,
        "genres": ["Romance"], "description": "Second chances.", "cover": "e.png"
    }]);
    std::fs::write(example.path("records.json"), records.to_string()).unwrap();
    // A PDF has only the names it is filed under, so no cover.
    let pdf = server.media("books/Jane Austen/Persuasion.pdf");
    std::fs::create_dir_all(pdf.parent().unwrap()).unwrap();
    std::fs::write(&pdf, "%PDF-1.4 nothing").unwrap();
    epub(&server.media("books/Nobody/Unheard.epub"), "Unheard", "Nobody");
    let library = server.library("Books", "books").await;
    let (plugin, secret) = install(&server, &example.address).await;
    std::fs::write(example.path("secret"), secret).unwrap();
    let id = id_of(&plugin);

    let start = |extra: Value| {
        let mut body = json!({ "missing_in": library, "source": id });
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        body
    };
    server.post("/matching", start(json!({ "apply_confident": true }))).await.fails(422, "review_required");
    server.post("/matching", start(json!({ "source": "nobody" }))).await.fails(422, "not_a_source");
    let reader = server.user("reader", &[], false).await;
    server.send(Method::POST, "/matching", &reader, Some(start(json!({})))).await.fails(403, "forbidden");

    // Open Library is off, and is not needed.
    let started = server.post("/matching", start(json!({}))).await.ok();
    assert_eq!(started["enabled"], false);
    assert_eq!(started["run"]["source_name"], "Shelf folder");
    let run = async || server.get("/matching").await.ok()["run"].clone();
    wait_for("the run", async || run().await["state"] == "done").await;
    let done = run().await;
    assert_eq!(done["counts"]["proposed"], 1, "{done}");
    assert_eq!(done["counts"]["unmatched"], 1, "{done}");
    let item = server.get("/matching/items?show=review").await.ok()["items"][0].clone();
    let cover = item["match_cover_url"].as_str().unwrap().strip_prefix("/api/v1").unwrap().to_owned();
    let picture = server.get(&cover).await;
    assert_eq!(picture.status, StatusCode::OK);
    assert!(picture.bytes.starts_with(&[0xff, 0xd8]));

    let work = item["work_id"].as_str().unwrap().to_owned();
    let fields = json!({ "fields": ["description", "cover", "genres"] });
    server.post(&format!("/matching/items/{work}/accept"), fields).await.ok();
    wait_for("the cover", async || run().await["counts"]["covers_waiting"] == 0).await;
    let applied = server.get(&format!("/works/{work}")).await.ok();
    assert_eq!(applied["description"], "Second chances.");
    assert_eq!(applied["genres"][0]["name"], "Romance");
    assert_eq!(applied["cover"]["width"], 700, "{applied}");
    // The book's file was not touched.
    assert_eq!(std::fs::read(&pdf).unwrap(), b"%PDF-1.4 nothing");
}

#[tokio::test]
async fn a_lookup_waits_for_its_plugin_and_stops_when_the_plugin_is_gone() {
    let server = server().await;
    epub(&server.media("books/A/One.epub"), "One", "A");
    let library = server.library("Books", "books").await;
    let (_, address) = Scripted::start(&["metadata"], &["metadata.search", "metadata.match_many"], |_, _| {
        (500, None, Vec::new())
    })
    .await;
    let id = id_of(&install(&server, &address).await.0);
    server.post("/matching", json!({ "missing_in": library, "source": id })).await.ok();
    let run = async || server.get("/matching").await.ok()["run"].clone();
    wait_for("the note", async || run().await["note"] != Value::Null).await;
    assert_eq!(run().await["state"], "looking");
    assert_eq!(server.delete(&format!("/plugins/{id}")).await.status, StatusCode::NO_CONTENT);
    tokio::time::sleep(Duration::from_millis(10)).await;
    wait_for("the run to stop", async || run().await["state"] != "looking").await;
}
