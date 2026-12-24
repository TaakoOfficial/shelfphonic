//! Looking up many books at once, against a stand-in for Open Library on this computer.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::support::{Server, epub, png};

#[derive(Clone, Default)]
struct StandIn {
    asked: Arc<Mutex<Vec<String>>>,
    /// Answer every search with "too many requests".
    limited: Arc<AtomicBool>,
}

impl StandIn {
    fn searches(&self) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| a.starts_with("/search.json")).count()
    }
}

/// Frankenstein and Persuasion have certain matches, Emma's author is written differently,
/// and nothing else is known.
async fn answer(State(stand_in): State<StandIn>, request: HttpRequest) -> Response {
    let asked = request.uri().to_string();
    stand_in.asked.lock().unwrap().push(asked.clone());
    let path = request.uri().path();
    if path == "/search.json" && stand_in.limited.load(Ordering::Relaxed) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let doc = |key: &str, title: &str, author: &str| {
        json!({ "key": format!("/works/{key}"), "title": title, "author_name": [author],
                "first_publish_year": 1800, "cover_i": 42, "subject": ["Novels"] })
    };
    match path {
        "/search.json" => {
            let docs = if asked.contains("title=Frankenstein") {
                vec![doc("OL1W", "Frankenstein", "Mary Shelley")]
            } else if asked.contains("title=Persuasion") {
                vec![doc("OL2W", "Persuasion", "Jane Austen")]
            } else if asked.contains("title=Emma") {
                vec![doc("OL3W", "Emma", "J. Austen")]
            } else {
                vec![]
            };
            axum::Json(json!({ "docs": docs })).into_response()
        }
        "/works/OL1W.json" | "/works/OL2W.json" | "/works/OL3W.json" => {
            axum::Json(json!({ "description": "A story." })).into_response()
        }
        "/b/id/42-L.jpg" | "/b/id/42-M.jpg" => png(700, 1000).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn pdf(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "%PDF-1.4 nothing").unwrap();
}

/// A server with four books, pointed at a stand-in, with looking up turned on.
async fn server() -> (Server, StandIn, String) {
    let stand_in = StandIn::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().fallback(answer).with_state(stand_in.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let server = Server::new()
        .await
        .restart(|c| {
            c.outbound_allow = vec!["127.0.0.1".into()];
            c.openlibrary_url = address.clone();
            c.openlibrary_covers_url = address.clone();
        })
        .await;
    epub(&server.media("books/Mary Shelley/Frankenstein.epub"), "Frankenstein", "Mary Shelley");
    epub(&server.media("books/Jane Austen/Emma.epub"), "Emma", "Jane Austen");
    // A PDF has only the names it is filed under, so no cover.
    pdf(&server.media("books/Jane Austen/Persuasion.pdf"));
    pdf(&server.media("books/Nobody/Unheard Of.pdf"));
    let library = server.library("Books", "books").await;
    server.put("/metadata", json!({ "enabled": true })).await.ok();
    (server, stand_in, library)
}

async fn book(server: &Server, title: &str) -> Value {
    let works = server.works("").await;
    let id = works.iter().find(|w| w["title"] == title).unwrap_or_else(|| panic!("{title}"))["id"].clone();
    server.get(&format!("/works/{}", id.as_str().unwrap())).await.ok()
}

fn id(work: &Value) -> &str {
    work["id"].as_str().unwrap()
}

async fn run(server: &Server) -> Value {
    server.get("/matching").await.ok()["run"].clone()
}

async fn until(server: &Server, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..1200 {
        let run = run(server).await;
        if ready(&run) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("waited too long for {what}: {:?}", run(server).await);
}

async fn finished(server: &Server) -> Value {
    until(server, "the run", |r| r["state"] != "looking" && r["counts"]["covers_waiting"] == 0).await
}

async fn listed(server: &Server, show: &str) -> Vec<Value> {
    server.get(&format!("/matching/items?show={show}")).await.ok()["items"].as_array().unwrap().clone()
}

#[tokio::test]
async fn proposes_and_applies_only_what_is_chosen() {
    let (server, stand_in, library) = server().await;
    // Somebody cleared Emma's description, which is an edit like any other.
    let emma = book(&server, "Emma").await;
    server.patch(&format!("/works/{}", id(&emma)), json!({ "description": null })).await.ok();

    server.post("/matching", json!({ "missing_in": library })).await.ok();
    let done = finished(&server).await;
    assert_eq!(done["state"], "done");
    assert_eq!(done["counts"]["total"], 4);
    assert_eq!(done["counts"]["proposed"], 3, "{done}");
    assert_eq!(done["counts"]["unmatched"], 1);
    // Nothing is written until somebody says so.
    assert_eq!(book(&server, "Frankenstein").await["description"], Value::Null);
    assert_eq!(book(&server, "Persuasion").await["cover"], Value::Null);

    let proposals = listed(&server, "review").await;
    let of = |title: &str| proposals.iter().find(|p| p["title"] == title).unwrap().clone();
    assert_eq!(of("Frankenstein")["confident"], true);
    assert_eq!(of("Emma")["confident"], false);
    let change = |item: &Value, field: &str| {
        item["changes"].as_array().unwrap().iter().find(|c| c["field"] == field).cloned()
    };
    assert_eq!(change(&of("Emma"), "description"), None, "no description is asked for one cleared by hand");
    assert_eq!(change(&of("Emma"), "authors").unwrap()["current"], "Jane Austen");

    // A choice may replace what a scan found, and the book keeps it.
    let emma_id = of("Emma")["work_id"].as_str().unwrap().to_owned();
    let accept = json!({ "fields": ["authors", "published_year"] });
    server.post(&format!("/matching/items/{emma_id}/accept"), accept.clone()).await.ok();
    let emma = book(&server, "Emma").await;
    assert_eq!(emma["authors"][0]["name"], "J. Austen");
    assert_eq!(emma["published_year"], 1800);
    server.post(&format!("/matching/items/{emma_id}/accept"), accept).await.fails(409, "not_proposed");

    // Accepting several fills gaps only, and leaves what was edited by hand meanwhile.
    let frankenstein = book(&server, "Frankenstein").await;
    server.patch(&format!("/works/{}", id(&frankenstein)), json!({ "genres": ["Mine"] })).await.ok();
    let persuasion = book(&server, "Persuasion").await;
    let several = json!({ "work_ids": [id(&frankenstein), id(&persuasion), "unknown"] });
    assert_eq!(server.post("/matching/accept", several).await.ok()["accepted"], 2);
    finished(&server).await;
    let frankenstein = book(&server, "Frankenstein").await;
    assert_eq!(frankenstein["description"], "A story.");
    assert_eq!(frankenstein["genres"][0]["name"], "Mine");
    assert_eq!(frankenstein["title"], "Frankenstein");
    assert_eq!(frankenstein["cover"]["width"], 300, "its own cover is kept");
    let persuasion = book(&server, "Persuasion").await;
    assert_eq!(persuasion["cover"]["width"], 700);
    assert_eq!(persuasion["genres"][0]["name"], "Novels");
    assert!(persuasion["locked_fields"].as_array().unwrap().contains(&json!("cover")));
    assert!(stand_in.asked.lock().unwrap().iter().all(|a| !a.contains("admin")));
}

#[tokio::test]
async fn uses_only_certain_matches_without_asking_and_never_touches_files() {
    let (server, _, _) = server().await;
    let files = ["books/Mary Shelley/Frankenstein.epub", "books/Jane Austen/Persuasion.pdf"];
    let before: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(server.media(f)).unwrap()).collect();
    let works: Vec<String> = server.works("").await.iter().map(|w| id(w).to_owned()).collect();

    server.post("/matching", json!({ "work_ids": works, "apply_confident": true })).await.ok();
    let done = finished(&server).await;
    assert_eq!(done["counts"]["applied"], 2, "{done}");
    assert_eq!(done["counts"]["proposed"], 1);
    assert_eq!(book(&server, "Frankenstein").await["description"], "A story.");
    assert_eq!(book(&server, "Persuasion").await["cover"]["width"], 700);
    let emma = book(&server, "Emma").await;
    assert_eq!((&emma["description"], &emma["authors"][0]["name"]), (&Value::Null, &json!("Jane Austen")));
    for (file, was) in files.iter().zip(before) {
        assert_eq!(std::fs::read(server.media(file)).unwrap(), was, "{file}");
    }

    // A run with proposals left is not thrown away by starting another.
    server.post("/matching", json!({ "work_ids": works })).await.fails(409, "run_unfinished");
    let emma_id = id(&emma);
    server.post(&format!("/matching/items/{emma_id}/skip"), json!({})).await.ok();
    assert_eq!(listed(&server, "review").await.len(), 0);
    server.post("/matching", json!({ "work_ids": [emma_id] })).await.ok();
    assert_eq!(run(&server).await["counts"]["total"], 1);
    assert_eq!(server.delete("/matching").await.ok()["run"], Value::Null);
}

#[tokio::test]
async fn carries_on_after_a_restart_and_can_be_stopped() {
    let (server, stand_in, library) = server().await;
    let address = server.inner.config.openlibrary_url.clone();
    server.post("/matching", json!({ "missing_in": library })).await.ok();
    until(&server, "a first book", |r| r["counts"]["waiting"].as_i64() < Some(4)).await;
    let server = server
        .restart(|c| {
            c.outbound_allow = vec!["127.0.0.1".into()];
            c.openlibrary_url = address.clone();
            c.openlibrary_covers_url = address.clone();
        })
        .await;
    assert_eq!(finished(&server).await["counts"]["waiting"], 0);

    // Stopped while Open Library says to slow down: the books stay, and nothing more is asked.
    server.delete("/matching").await.ok();
    stand_in.limited.store(true, Ordering::Relaxed);
    let persuasion = book(&server, "Persuasion").await;
    let emma = book(&server, "Emma").await;
    // New names, so that nothing is answered from memory.
    for (work, title) in [(&persuasion, "Asked afresh"), (&emma, "Also afresh")] {
        server.patch(&format!("/works/{}", id(work)), json!({ "title": title })).await.ok();
    }
    server.post("/matching", json!({ "work_ids": [id(&persuasion), id(&emma), "OL", id(&emma)] })).await.ok();
    let held = until(&server, "the limit", |r| r["note"] != Value::Null).await;
    assert!(held["note"].as_str().unwrap().contains("limiting"), "{held}");
    assert_eq!((&held["state"], &held["counts"]["waiting"]), (&json!("looking"), &json!(2)));
    server.post("/matching", json!({ "work_ids": [id(&emma)] })).await.fails(409, "run_unfinished");
    let stopped = server.post("/matching/cancel", json!({})).await.ok()["run"].clone();
    assert_eq!((&stopped["state"], &stopped["note"]), (&json!("cancelled"), &Value::Null));
    let asked = stand_in.searches();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(stand_in.searches(), asked);
}

#[tokio::test]
async fn leaves_single_lookups_usable_while_it_runs() {
    let (server, _, library) = server().await;
    server.post("/matching", json!({ "missing_in": library })).await.ok();
    let emma = book(&server, "Emma").await;
    for title in ["Emma", "Something else", "A third"] {
        let title = title.replace(' ', "%20");
        let reply = server.get(&format!("/works/{}/matches?title={title}", id(&emma))).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", String::from_utf8_lossy(&reply.bytes));
    }
    finished(&server).await;
}

#[tokio::test]
async fn is_only_for_those_who_may_edit_and_only_their_libraries() {
    let (server, stand_in, library) = server().await;
    let reader = server.user("reader", &[&library], true).await;
    for (method, path) in [
        (Method::GET, "/matching"),
        (Method::GET, "/matching/items"),
        (Method::POST, "/matching/cancel"),
        (Method::DELETE, "/matching"),
    ] {
        server.send(method, path, &reader, None).await.fails(403, "forbidden");
    }
    let start = json!({ "missing_in": library });
    server.send(Method::POST, "/matching", &reader, Some(start.clone())).await.fails(403, "forbidden");

    // An editor without the library finds nothing there to look up.
    server
        .post(
            "/users",
            json!({ "username": "editor", "password": crate::support::PASSWORD, "role": "user",
                    "can_download": false, "can_edit": true, "all_libraries": false, "library_ids": [] }),
        )
        .await
        .ok();
    let editor = server.login("editor", crate::support::PASSWORD).await.ok()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let emma = book(&server, "Emma").await;
    server.send(Method::POST, "/matching", &editor, Some(start)).await.fails(422, "no_books");
    let theirs = json!({ "work_ids": [id(&emma)] });
    server.send(Method::POST, "/matching", &editor, Some(theirs)).await.fails(422, "no_books");

    server.put("/metadata", json!({ "enabled": false })).await.ok();
    server.post("/matching", json!({ "work_ids": [id(&emma)] })).await.fails(409, "lookup_off");
    assert_eq!(stand_in.searches(), 0);
    let too_many: Vec<String> = (0..501).map(|n| n.to_string()).collect();
    server.put("/metadata", json!({ "enabled": true })).await.ok();
    server.post("/matching", json!({ "work_ids": too_many })).await.fails(422, "invalid_books");
}

#[tokio::test]
async fn stops_when_the_person_may_no_longer_edit() {
    let (server, stand_in, library) = server().await;
    let account = json!({ "username": "editor", "password": crate::support::PASSWORD, "role": "user",
                          "can_download": false, "can_edit": true, "all_libraries": true, "library_ids": [] });
    let user = server.post("/users", account).await.ok();
    let editor = server.login("editor", crate::support::PASSWORD).await.ok()["access_token"]
        .as_str()
        .unwrap()
        .to_owned();
    stand_in.limited.store(true, Ordering::Relaxed);
    let start = json!({ "missing_in": library, "apply_confident": true });
    server.send(Method::POST, "/matching", &editor, Some(start)).await.ok();
    // The administrator's own page shows nothing of another person's run.
    assert_eq!(run(&server).await, Value::Null);
    server.patch(&format!("/users/{}", id(&user)), json!({ "can_edit": false })).await.ok();
    // The worker looks at least every five seconds, though the run is waiting out a limit.
    tokio::time::sleep(Duration::from_secs(7)).await;
    server.patch(&format!("/users/{}", id(&user)), json!({ "can_edit": true })).await.ok();
    let theirs = server.send(Method::GET, "/matching", &editor, None).await.ok();
    assert_eq!(theirs["run"]["state"], "cancelled");
}
