//! Plugins: the example one run for real, and stand-ins that misbehave.

use shelfphonic_server::db;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::support::{PASSWORD, Server, epub, png};

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/plugins/shelf-folder/plugin.mjs");

/// The example plugin, running, with its folder.
pub(super) struct Example {
    process: Child,
    pub(super) address: String,
    data: tempfile::TempDir,
}

impl Drop for Example {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Example {
    pub(super) fn start() -> Self {
        Self::start_with(&[])
    }

    pub(super) fn start_with(environment: &[(&str, &str)]) -> Self {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join("books")).unwrap();
        std::fs::create_dir(data.path().join("inbox")).unwrap();
        let mut process = Command::new("node")
            .arg(EXAMPLE)
            .envs(environment.iter().copied())
            .env("PLUGIN_DATA", data.path())
            .env("PLUGIN_PORT", "0")
            .env("PLUGIN_HOST", "127.0.0.1")
            .stdout(Stdio::piped())
            .spawn()
            .expect("these tests need Node");
        let mut line = String::new();
        BufReader::new(process.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let port = line.trim().rsplit(' ').next().unwrap();
        let address = format!("http://127.0.0.1:{port}");
        Self { process, address, data }
    }

    /// Stops it, as if its machine went away.
    pub(super) fn stop(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }

    pub(super) fn path(&self, relative: &str) -> std::path::PathBuf {
        self.data.path().join(relative)
    }

    fn events(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path("events.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

pub(super) async fn server() -> Server {
    let server = Server::new().await;
    server.restart(|config| config.plugin_allow = vec!["127.0.0.1/32".into()]).await
}

/// Adds and approves a plugin. Returns it and its secret.
pub(super) async fn install(server: &Server, address: &str) -> (Value, String) {
    let added = server.post("/plugins", json!({ "address": address })).await.ok();
    let id = added["id"].as_str().unwrap();
    let approval = json!({ "digest": added["digest"] });
    let approved = server.post(&format!("/plugins/{id}/approve"), approval).await.ok();
    (approved["plugin"].clone(), approved["secret"].as_str().unwrap().to_owned())
}

pub(super) fn id_of(plugin: &Value) -> String {
    plugin["id"].as_str().unwrap().to_owned()
}

pub(super) async fn wait_for(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..1000 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{what} did not happen");
}

#[tokio::test]
async fn the_example_plugin_works_once_approved_and_not_before() {
    let server = server().await;
    let example = Example::start();
    std::fs::create_dir(example.path("covers")).unwrap();
    std::fs::write(example.path("covers/e.png"), png(300, 450)).unwrap();
    let records = json!([{
        "id": "emma", "title": "Emma", "authors": ["Jane Austen"], "published_year": 1815,
        "genres": ["Romance"], "description": "<p>Matchmaking.</p>", "cover": "e.png"
    }]);
    std::fs::write(example.path("records.json"), records.to_string()).unwrap();
    epub(&example.path("books/Mary Shelley - Frankenstein.epub"), "Frankenstein", "Mary Shelley");

    let added = server.post("/plugins", json!({ "address": example.address })).await.ok();
    assert_eq!(added["status"], "pending");
    assert_eq!(added["name"], "Shelf folder");
    let permissions = added["permissions"].as_array().unwrap();
    assert!(permissions.contains(&json!("catalog.read")), "{added}");
    let id = id_of(&added);

    // Waiting for approval, it is nowhere and can be asked nothing.
    assert_eq!(server.get("/metadata/plugins").await.ok(), json!([]));
    let sources = server.get("/content/providers").await.ok();
    assert!(!sources.to_string().contains("plugin:"), "{sources}");
    server.post(&format!("/plugins/{id}/test"), json!({})).await.fails(409, "plugin_off");
    server.post(&format!("/plugins/{id}/run"), json!({})).await.fails(409, "plugin_off");
    server.post("/plugins", json!({ "address": example.address })).await.fails(409, "plugin_installed");
    let approve = format!("/plugins/{id}/approve");
    server.post(&approve, json!({ "digest": "something else" })).await.fails(409, "plugin_changed");

    let approved = server.post(&approve, json!({ "digest": added["digest"] })).await.ok();
    assert_eq!(approved["plugin"]["status"], "on");
    let secret = approved["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("plsec_"));
    // Shown once, and sealed where it is kept.
    let again = server.post(&approve, json!({ "digest": added["digest"] })).await.ok();
    assert_eq!(again["secret"], Value::Null);
    assert!(!server.get("/plugins").await.ok().to_string().contains(&secret));
    let stored: (Vec<u8>, Vec<u8>) =
        db::query_as("SELECT secret, address FROM plugins").fetch_one(&server.inner.db.read).await.unwrap();
    assert!(!String::from_utf8_lossy(&stored.0).contains("plsec_"));
    assert!(!String::from_utf8_lossy(&stored.1).contains("127.0.0.1"));

    // Until the plugin has the secret, it refuses, and says why.
    let tested = server.post(&format!("/plugins/{id}/test"), json!({})).await.ok();
    assert_eq!(tested["last_call"]["ok"], false);
    assert!(tested["last_call"]["error"].as_str().unwrap().contains("secret"), "{tested}");
    std::fs::write(example.path("secret"), &secret).unwrap();
    let tested = server.post(&format!("/plugins/{id}/test"), json!({})).await.ok();
    assert_eq!(tested["last_call"]["ok"], true, "{tested}");

    let settings = format!("/plugins/{id}/settings");
    server.put(&settings, json!({ "values": { "nonsense": 1 } })).await.fails(422, "invalid_settings");
    server
        .put(&settings, json!({ "values": { "series_column": "yes" } }))
        .await
        .fails(422, "invalid_settings");
    let configured =
        server.put(&settings, json!({ "values": { "library": "Books", "series_column": false } })).await.ok();
    assert_eq!(configured["values"]["library"], "Books");

    epub(&server.media("books/Emma/Emma.epub"), "Emma", "Jane Austen");
    let library = server.library("Books", "books").await;
    metadata(&server, &id).await;
    content(&server, &id, &library).await;
    notifications(&server, &example).await;
    automation(&server, &example, &id).await;
    export(&server, &id).await;
    import(&server, &id, &library).await;

    // Off, nothing is asked of it; removed, it is gone.
    server.patch(&format!("/plugins/{id}"), json!({ "enabled": false })).await.ok();
    assert_eq!(server.get("/metadata/plugins").await.ok(), json!([]));
    assert!(!server.get("/content/providers").await.ok().to_string().contains("plugin:"));
    server.post(&format!("/plugins/{id}/export"), json!({})).await.fails(409, "plugin_off");
    server.get(&format!("/content/providers/plugin:{id}/search")).await.fails(404, "source_not_found");
    assert_eq!(server.delete(&format!("/plugins/{id}")).await.status, StatusCode::NO_CONTENT);
    assert_eq!(server.get("/plugins").await.ok(), json!([]));
    server.post(&format!("/plugins/{id}/test"), json!({})).await.fails(404, "plugin_not_found");
    let audit: Vec<String> = db::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'plugin.%'")
        .fetch_all(&server.inner.db.read)
        .await
        .unwrap();
    for action in ["plugin.added", "plugin.approved", "plugin.configured", "plugin.export", "plugin.removed"]
    {
        assert!(audit.iter().any(|a| a == action), "{action} {audit:?}");
    }
}

async fn metadata(server: &Server, id: &str) {
    assert_eq!(
        server.get("/metadata/plugins").await.ok(),
        json!([{ "id": id, "name": "Shelf folder", "many": true }])
    );
    let work = server.only_work().await["id"].as_str().unwrap().to_owned();
    let found =
        server.get(&format!("/works/{work}/plugin-matches?plugin={id}&title=emma&author=austen")).await.ok();
    assert_eq!(found[0]["title"], "Emma");
    assert_eq!(found[0]["published_year"], 1815);
    assert_eq!(found[0]["description"], "Matchmaking.");
    assert_eq!(found[0]["has_cover"], true);
    let cover = server.get(&format!("/metadata/plugins/{id}/cover?match_id=emma")).await;
    assert_eq!(cover.status, StatusCode::OK);
    assert!(cover.bytes.starts_with(&[0xff, 0xd8]));
    let changed = server
        .put(&format!("/works/{work}/plugin-cover"), json!({ "plugin": id, "match_id": "emma" }))
        .await
        .ok();
    assert!(changed["locked_fields"].as_array().unwrap().contains(&json!("cover")), "{changed}");
}

async fn content(server: &Server, id: &str, library: &str) {
    let source = format!("plugin:{id}");
    let sources = server.get("/content/providers").await.ok();
    let listed = sources.as_array().unwrap().iter().find(|s| s["id"] == source.as_str()).unwrap();
    assert_eq!((&listed["plugin"], &listed["enabled"]), (&json!(true), &json!(true)));
    let found = server.get(&format!("/content/providers/{source}/search?q=franken")).await.ok();
    assert_eq!(found["items"][0]["title"], "Frankenstein");
    let item = found["items"][0]["id"].clone();

    std::fs::create_dir_all(server.media("added")).unwrap();
    let folder = json!({ "folder": server.media("added") });
    server.put(&format!("/content/destinations/{library}"), folder).await;
    let body = json!({ "provider": source, "item_id": item, "library_id": library });
    server.post("/content/downloads", body).await.ok();
    wait_for("the download", async || {
        let all = server.get("/content/downloads").await.ok();
        assert_ne!(all[0]["state"], "failed", "{all}");
        all[0]["state"] == "done"
    })
    .await;
    assert!(
        server
            .media("added/Mary Shelley/Frankenstein (Shelf folder)/Mary Shelley - Frankenstein.epub")
            .is_file()
    );
    wait_for("the scan", async || server.works("").await.len() == 2).await;
}

async fn notifications(server: &Server, example: &Example) {
    let reader = server.user("zed", &[], false).await;
    let body = json!({ "title": "Dune", "author": "Frank Herbert", "kind": "ebook", "note": "for a friend" });
    server.send(Method::POST, "/requests", &reader, Some(body)).await.ok();
    wait_for("both events", async || {
        let events = example.events();
        events.iter().any(|e| e["event"] == "books.added")
            && events.iter().any(|e| e["event"] == "request.created")
    })
    .await;
    let events = example.events();
    let log = json!(events).to_string();
    // Only what was approved, and never who asked or what they wrote.
    assert!(!log.contains("zed") && !log.contains("friend"), "{log}");
    assert!(events.iter().all(|e| e["event"] != "scan.finished"), "{log}");
}

async fn automation(server: &Server, example: &Example, id: &str) {
    let run = format!("/plugins/{id}/run");
    // Nothing in the inbox yet.
    assert_eq!(server.post(&run, json!({})).await.ok(), json!({ "scanned": [], "done": [], "refused": [] }));
    std::fs::write(example.path("inbox/new.txt"), "new").unwrap();
    let before = server.jobs().await.len();
    assert_eq!(
        server.post(&run, json!({})).await.ok(),
        json!({ "scanned": ["Books"], "done": [], "refused": [] })
    );
    assert_eq!(server.jobs().await.len(), before + 1);
    let job = server.jobs().await[0]["id"].as_str().unwrap().to_owned();
    server.wait_for_job(&job).await;
    // Asked again at once, it is told to wait.
    std::fs::remove_file(example.path("inbox.seen")).unwrap();
    let report = server.post(&run, json!({})).await.ok();
    assert_eq!(report["scanned"], json!([]));
    assert!(report["refused"][0].as_str().unwrap().contains("ten minutes"), "{report}");
}

async fn export(server: &Server, id: &str) {
    let file = server.post(&format!("/plugins/{id}/export"), json!({})).await;
    assert_eq!(file.status, StatusCode::OK, "{}", String::from_utf8_lossy(&file.bytes));
    assert_eq!(file.headers[header::CONTENT_DISPOSITION], "attachment; filename=\"catalogue.csv\"");
    assert_eq!(file.headers[header::CONTENT_TYPE], "application/octet-stream");
    let text = String::from_utf8(file.bytes).unwrap();
    // The series column was turned off in its settings.
    assert!(text.starts_with("Title,Authors,Year,Formats\r\n"), "{text}");
    assert!(text.contains("Emma,Jane Austen,") && text.contains("Frankenstein,Mary Shelley,"), "{text}");
    assert!(!text.contains(&server.media("").to_string_lossy().into_owned()), "{text}");
}

async fn import(server: &Server, id: &str, library: &str) {
    let list = "Title,Author\n\"emma\",\"Austen, Jane\"\nFrankenstein,Somebody Else\nDune,Frank Herbert\n";
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/plugins/{id}/import?file_name=To%20read.csv"))
        .header("authorization", format!("Bearer {}", server.admin))
        .header("content-type", "application/octet-stream")
        .body(Body::from(list))
        .unwrap();
    let preview = server.raw(request).await.ok();
    assert_eq!(preview["name"], "To read");
    let books = preview["books"].as_array().unwrap();
    assert_eq!(books[0]["found"]["title"], "Emma");
    assert_eq!(books[0]["found"]["library_id"], library);
    // The same title by someone else is not the same book, and what isn't here isn't found.
    assert_eq!(books[1]["found"], Value::Null);
    assert_eq!(books[2]["found"], Value::Null);
    // Nothing was made of it until the person does.
    assert_eq!(server.get("/lists").await.ok(), json!([]));
    let body = json!({
        "kind": "playlist", "library_id": library, "name": preview["name"],
        "edition_ids": [books[0]["found"]["edition_id"]]
    });
    let made = server.post("/lists", body).await.ok();
    assert_eq!(made["entries"].as_array().unwrap().len(), 1);
}

/// A plugin that does whatever a test says.
#[derive(Default)]
struct Behaviour {
    manifest: Value,
    status: u16,
    reply: Value,
    /// The operation and body of every call, with its headers.
    calls: Vec<(HeaderMap, Vec<u8>)>,
}

#[derive(Clone, Default)]
struct StandIn(Arc<Mutex<Behaviour>>);

async fn answer(State(this): State<StandIn>, headers: HeaderMap, uri: Uri, body: Bytes) -> Response {
    let mut behaviour = this.0.lock().unwrap();
    match uri.path() {
        "/manifest" => behaviour.manifest.to_string().into_response(),
        "/call" => {
            behaviour.calls.push((headers, body.to_vec()));
            let status = StatusCode::from_u16(behaviour.status).unwrap();
            (status, [(header::LOCATION, "http://127.0.0.1:1/")], behaviour.reply.to_string()).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

impl StandIn {
    async fn start(kinds: &[&str], permissions: &[&str]) -> (Self, String) {
        let stand_in = Self::default();
        stand_in.change(|b| {
            b.manifest = json!({
                "manifest": 1, "id": "org.example.stand-in", "name": "Stand in", "version": "1",
                "protocols": [1], "kinds": kinds, "permissions": permissions
            });
            b.status = 200;
            b.reply = json!({});
        });
        let router = axum::Router::new().fallback(answer).with_state(stand_in.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (stand_in, address)
    }

    fn change(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut self.0.lock().unwrap());
    }

    fn calls(&self) -> Vec<Value> {
        self.0.lock().unwrap().calls.iter().map(|c| serde_json::from_slice(&c.1).unwrap()).collect()
    }
}

async fn request_a_book(server: &Server, title: &str) {
    let body = json!({ "title": title, "author": "A", "kind": "ebook" });
    server.post("/requests", body).await.ok();
}

#[tokio::test]
async fn requests_are_signed_and_carry_only_what_was_approved() {
    let server = server().await;
    let (stand_in, address) = StandIn::start(&["notifications"], &["events.request.created"]).await;
    let (plugin, secret) = install(&server, &address).await;
    let library = server.library("Books", "books").await;
    stand_in.change(|b| b.reply = json!({ "actions": [{ "type": "scan_library", "library_id": library }] }));
    let scans = server.jobs().await.len();

    request_a_book(&server, "One").await;
    wait_for("the event", async || !stand_in.calls().is_empty()).await;
    let calls = stand_in.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["operation"], "event");
    assert_eq!(calls[0]["protocol"], 1);
    assert_eq!(calls[0]["input"]["event"], "request.created");
    let (headers, body) = stand_in.0.lock().unwrap().calls[0].clone();
    let timestamp = headers["x-shelfphonic-timestamp"].to_str().unwrap();
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    let signed = [format!("{timestamp}.").into_bytes(), body].concat();
    let tag = aws_lc_rs::hmac::sign(&key, &signed);
    let expected: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(headers["x-shelfphonic-signature"].to_str().unwrap(), format!("sha256={expected}"));
    assert!(headers.get(header::AUTHORIZATION).is_none() && headers.get(header::COOKIE).is_none());

    // It asked for a scan and may not have one.
    assert_eq!(server.jobs().await.len(), scans);
    let id = id_of(&plugin);
    server.post(&format!("/plugins/{id}/run"), json!({})).await.fails(422, "not_automation");
    server.post(&format!("/plugins/{id}/export"), json!({})).await.fails(422, "not_export");
    let work = format!("/works/none/plugin-matches?plugin={id}&title=x");
    server.get(&work).await.fails(404, "work_not_found");
    server.get(&format!("/metadata/plugins/{id}/cover?match_id=x")).await.fails(409, "plugin_off");
}

#[tokio::test]
async fn asking_for_more_needs_approval_again() {
    let server = server().await;
    let (stand_in, address) = StandIn::start(&["notifications"], &["events.request.created"]).await;
    let (plugin, _) = install(&server, &address).await;
    let id = id_of(&plugin);
    let refresh = format!("/plugins/{id}/refresh");

    // Changing on its own side grants nothing: the server reads the description only when asked.
    stand_in.change(|b| {
        b.manifest["permissions"] = json!(["events.request.created", "events.backup.failed"]);
    });
    assert_eq!(server.get("/plugins").await.ok()[0]["status"], "on");
    let refreshed = server.post(&refresh, json!({})).await.ok();
    assert_eq!(refreshed["status"], "pending");
    request_a_book(&server, "One").await;
    server.patch(&format!("/plugins/{id}"), json!({ "enabled": true })).await.fails(409, "not_approved");

    let approval = json!({ "digest": refreshed["digest"] });
    let approved = server.post(&format!("/plugins/{id}/approve"), approval).await.ok();
    assert_eq!(approved["secret"], Value::Null);
    // Asking for less keeps it.
    stand_in.change(|b| b.manifest["permissions"] = json!(["events.request.created"]));
    assert_eq!(server.post(&refresh, json!({})).await.ok()["status"], "on");
    assert!(stand_in.calls().is_empty());

    // What was stored as a secret is dropped, not shown, if it stops being one.
    let setting = |kind: &str| json!([{ "key": "token", "label": "Token", "type": kind }]);
    stand_in.change(|b| b.manifest["settings"] = setting("secret"));
    server.post(&refresh, json!({})).await.ok();
    let values = json!({ "values": { "token": "hunter2-hunter2" } });
    let saved = server.put(&format!("/plugins/{id}/settings"), values).await.ok();
    assert_eq!(saved["secrets_set"], json!(["token"]));
    assert!(!saved.to_string().contains("hunter2"));
    stand_in.change(|b| b.manifest["settings"] = setting("text"));
    let changed = server.post(&refresh, json!({})).await.ok();
    assert_eq!(changed["values"], json!({}), "{changed}");

    stand_in.change(|b| b.manifest["id"] = json!("org.example.other"));
    server.post(&refresh, json!({})).await.fails(409, "different_plugin");
    stand_in.change(|b| b.manifest["protocols"] = json!([9]));
    server.post(&refresh, json!({})).await.fails(422, "incompatible_plugin");
}

#[tokio::test]
async fn a_failing_plugin_is_contained_and_then_left_alone() {
    let server = server().await;
    let (stand_in, address) = StandIn::start(&["metadata"], &["metadata.search"]).await;
    let (plugin, _) = install(&server, &address).await;
    let id = id_of(&plugin);
    epub(&server.media("books/Emma/Emma.epub"), "Emma", "Jane Austen");
    server.library("Books", "books").await;
    let work = server.only_work().await["id"].as_str().unwrap().to_owned();
    let search = format!("/works/{work}/plugin-matches?plugin={id}&title=emma");

    // Far more than is taken, and something that isn't JSON at all.
    stand_in.change(|b| b.reply = json!({ "matches": [], "padding": "x".repeat(2 * 1024 * 1024) }));
    server.get(&search).await.fails(502, "plugin_failed");
    stand_in.change(|b| b.reply = json!("not an answer"));
    server.get(&search).await.fails(502, "plugin_failed");
    // A redirect is not followed.
    stand_in.change(|b| b.status = 302);
    let reply = server.get(&search).await;
    assert!(String::from_utf8_lossy(&reply.bytes).contains("Redirects"));

    stand_in.change(|b| b.status = 500);
    for _ in 0..5 {
        server.get(&search).await.fails(502, "plugin_failed");
    }
    let sent = stand_in.calls().len();
    let resting = server.get(&search).await;
    assert!(String::from_utf8_lossy(&resting.bytes).contains("left alone"));
    assert_eq!(stand_in.calls().len(), sent, "nothing more is sent while it rests");
    // The server carries on, and a test tries it at once.
    assert_eq!(server.works("").await.len(), 1);
    stand_in.change(|b| {
        b.status = 200;
        b.reply = json!({ "matches": [{ "id": "1", "title": "Emma" }, { "id": "", "title": "No id" }] });
    });
    server.post(&format!("/plugins/{id}/test"), json!({})).await.ok();
    let found = server.get(&search).await.ok();
    assert_eq!(found.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn only_administrators_reach_plugins_and_only_allowed_addresses_are_read() {
    let server = server().await;
    for (address, code) in [
        ("http://192.168.1.5:9000", "address_not_allowed"),
        ("http://169.254.169.254/latest", "address_not_allowed"),
        // Plain http only to listed networks.
        ("http://93.184.216.34", "address_not_allowed"),
        ("file:///etc/passwd", "invalid_address"),
        ("https://user:pw@example.com", "invalid_address"),
    ] {
        server.post("/plugins", json!({ "address": address })).await.fails(422, code);
    }
    let (stand_in, address) = StandIn::start(&["metadata"], &["metadata.search"]).await;
    stand_in.change(|b| b.manifest["permissions"] = json!(["metadata.search", "database.read"]));
    server.post("/plugins", json!({ "address": address })).await.fails(422, "invalid_manifest");
    stand_in.change(|b| b.manifest = json!({ "padding": "x".repeat(100 * 1024) }));
    server.post("/plugins", json!({ "address": address })).await.fails(502, "plugin_failed");

    let reader = server.user("reader", &[], false).await;
    for path in ["/plugins", "/metadata/plugins"] {
        server.send(Method::GET, path, &reader, None).await.fails(403, "forbidden");
    }
    let body = json!({ "name": "k", "current_password": PASSWORD });
    let key = server.post("/auth/api-keys", body).await.ok()["key"].as_str().unwrap().to_owned();
    server.send(Method::GET, "/plugins", &key, None).await.fails(403, "api_key_not_allowed");
}

#[test]
fn the_example_is_where_the_tests_look() {
    assert!(Path::new(EXAMPLE).is_file());
}
