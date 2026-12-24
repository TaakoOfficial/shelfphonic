//! Looking up details of books, against a stand-in for Open Library on this computer.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request as HttpRequest, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::support::{Server, epub, png};

#[derive(Clone, Default)]
struct StandIn {
    /// Each request: what was asked for, and as whom.
    asked: Arc<Mutex<Vec<(String, String)>>>,
    /// Where covers are sent on to, if anywhere.
    elsewhere: Arc<Mutex<Option<String>>>,
}

impl StandIn {
    fn asked(&self) -> Vec<(String, String)> {
        self.asked.lock().unwrap().clone()
    }
}

async fn answer(State(stand_in): State<StandIn>, request: HttpRequest) -> Response {
    let asked = request.uri().to_string();
    let agent = request.headers().get(header::USER_AGENT).map_or("", |v| v.to_str().unwrap()).to_owned();
    stand_in.asked.lock().unwrap().push((asked, agent));
    match request.uri().path() {
        "/search.json" => axum::Json(json!({ "numFound": 1, "docs": [{
            "key": "/works/OL1W", "title": "Frankenstein", "subtitle": "The Modern Prometheus",
            "author_name": ["Mary Wollstonecraft Shelley"], "first_publish_year": 1818, "cover_i": 42,
            "subject": ["Gothic fiction", "nyt:list=2010"],
        }]}))
        .into_response(),
        "/works/OL1W.json" => axum::Json(json!({
            "description": { "type": "/type/text", "value": "A creature.\r\n\r\nIts maker." },
        }))
        .into_response(),
        "/b/id/42-L.jpg" | "/b/id/42-M.jpg" => match stand_in.elsewhere.lock().unwrap().clone() {
            Some(to) => (StatusCode::FOUND, [(header::LOCATION, to)]).into_response(),
            None => png(700, 1000).into_response(),
        },
        "/b/id/7-L.jpg" => "<html>not a picture</html>".into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A server with one book, pointed at a stand-in.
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
    server.library("Books", "books").await;
    let id = server.only_work().await["id"].as_str().unwrap().to_owned();
    (server, stand_in, id)
}

fn search(id: &str) -> String {
    format!("/works/{id}/matches?title=Frankenstein&author=Mary%20Shelley")
}

#[tokio::test]
async fn says_nothing_to_anyone_until_an_administrator_allows_it() {
    let (server, stand_in, id) = server().await;
    assert_eq!(server.get("/metadata").await.ok()["enabled"], false);
    server.get(&search(&id)).await.fails(409, "lookup_off");
    server.get(&format!("/works/{id}/matches/OL1W")).await.fails(409, "lookup_off");
    server.get("/metadata/covers/42").await.fails(409, "lookup_off");
    server.put(&format!("/works/{id}/cover"), json!({ "cover_id": 42 })).await.fails(409, "lookup_off");
    assert_eq!(stand_in.asked(), []);

    // Someone who can't edit can't look anything up, and only an administrator decides.
    let libraries = server.get("/libraries").await.ok();
    let library = libraries[0]["id"].as_str().unwrap();
    let reader = server.user("reader", &[library], true).await;
    server.send(Method::GET, "/metadata", &reader, None).await.fails(403, "forbidden");
    server.send(Method::GET, &search(&id), &reader, None).await.fails(403, "forbidden");
    let on = json!({ "enabled": true });
    server.send(Method::PUT, "/metadata", &reader, Some(on.clone())).await.fails(403, "forbidden");
    assert_eq!(server.put("/metadata", on).await.ok()["enabled"], true);
    assert_eq!(stand_in.asked(), [], "turning it on sends nothing either");
}

#[tokio::test]
async fn finds_matches_and_takes_a_cover() {
    let (server, stand_in, id) = server().await;
    server.put("/metadata", json!({ "enabled": true })).await.ok();

    let found = server.get(&search(&id)).await.ok();
    assert_eq!(found[0]["id"], "OL1W");
    assert_eq!(found[0]["subtitle"], "The Modern Prometheus");
    assert_eq!(found[0]["published_year"], 1818);
    assert_eq!(found[0]["genres"], json!(["Gothic fiction"]));
    assert_eq!(found[0]["cover_id"], 42);
    let detail = server.get(&format!("/works/{id}/matches/OL1W")).await.ok();
    assert_eq!(detail["description"], "A creature.\n\nIts maker.");
    server.get(&format!("/works/{id}/matches/..%2Fsecrets")).await.fails(404, "match_not_found");

    // Only what was searched for is sent, and only the application is named.
    let asked = stand_in.asked();
    assert!(asked[0].0.contains("title=Frankenstein&author=Mary+Shelley"), "{asked:?}");
    for (request, agent) in &asked {
        assert!(agent.starts_with("Shelfphonic/") && !agent.contains(['@', ' ']), "{agent}");
        assert!(!request.contains("admin") && !request.contains(&id), "{request}");
    }
    // A repeated search is answered from memory.
    server.get(&search(&id)).await.ok();
    assert_eq!(stand_in.asked().len(), asked.len());

    let preview = server.get("/metadata/covers/42").await;
    assert_eq!(preview.status, StatusCode::OK);
    assert_eq!(preview.headers["content-type"], "image/jpeg");
    assert!(preview.bytes.starts_with(&[0xff, 0xd8]), "made into a JPEG of our own");

    let work = server.put(&format!("/works/{id}/cover"), json!({ "cover_id": 42 })).await.ok();
    assert_eq!(work["cover"]["width"], 700);
    assert_eq!(work["locked_fields"], json!(["cover"]));
    let version = work["cover"]["version"].clone();
    let libraries = server.get("/libraries").await.ok();
    server.scan_with(libraries[0]["id"].as_str().unwrap(), json!({ "full": true })).await;
    assert_eq!(server.only_work().await["cover"]["version"], version, "a scan keeps the chosen cover");

    server.put(&format!("/works/{id}/cover"), json!({ "cover_id": 7 })).await.fails(502, "lookup_failed");
    server.put(&format!("/works/{id}/cover"), json!({ "cover_id": 8 })).await.fails(404, "match_not_found");
    assert_eq!(server.only_work().await["cover"]["version"], version);
}

#[tokio::test]
async fn is_not_led_to_other_places() {
    let (server, stand_in, id) = server().await;
    server.put("/metadata", json!({ "enabled": true })).await.ok();
    for elsewhere in ["http://169.254.169.254/latest", "http://example.com/x.jpg", "file:///etc/passwd"] {
        *stand_in.elsewhere.lock().unwrap() = Some(elsewhere.into());
        server
            .put(&format!("/works/{id}/cover"), json!({ "cover_id": 42 }))
            .await
            .fails(502, "lookup_unreachable");
    }
    assert_eq!(server.only_work().await["locked_fields"], Value::Array(Vec::new()));
}
