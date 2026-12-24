use axum::http::Method;
use serde_json::{Value, json};

use super::support::{Server, audio, epub};

/// Two audiobooks with a genre, year and narrator, and an ebook.
async fn shelf() -> (Server, String) {
    let server = Server::new().await;
    let tags = |genre, date, narrator| [("genre", genre), ("date", date), ("composer", narrator)];
    audio(&server.media("lib/Ann Author/Old/1.mp3"), 1, &tags("Fantasy", "1950", "Nina Narrator"));
    audio(&server.media("lib/Bob Writer/New/1.mp3"), 1, &tags("Horror", "2001", "Ned Narrator"));
    epub(&server.media("lib/c/Paper.epub"), "Paper", "Ann Author");
    let library = server.library("Books", "lib").await;
    (server, library)
}

fn when(field: &str, op: &str, value: &str) -> Value {
    json!({ "field": field, "op": op, "value": value })
}

fn all(conditions: Vec<Value>) -> Value {
    json!({ "match": "all", "conditions": conditions })
}

async fn found(server: &Server, token: &str, path: &str) -> Vec<String> {
    let page = server.send(Method::GET, path, token, None).await.ok();
    page["items"].as_array().unwrap().iter().map(|w| w["title"].as_str().unwrap().to_owned()).collect()
}

async fn preview(server: &Server, library: &str, rules: Value) -> Vec<String> {
    let body = json!({ "library_id": library, "rules": rules });
    let page = server.post("/smart-collections/preview", body).await.ok();
    page["items"].as_array().unwrap().iter().map(|w| w["title"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn every_kind_of_rule_picks_the_right_books() {
    let (server, library) = shelf().await;
    for (condition, expected) in [
        (when("author", "is", "ann author"), vec!["Old", "Paper"]),
        (when("author", "is_not", "Ann Author"), vec!["New"]),
        (when("narrator", "is", "Nina Narrator"), vec!["Old"]),
        (when("genre", "is", "fantasy"), vec!["Old"]),
        (when("format", "is", "ebook"), vec!["Paper"]),
        (when("format", "is_not", "ebook"), vec!["New", "Old"]),
        (when("language", "is", "EN"), vec!["Paper"]),
        (when("year", "before", "1960"), vec!["Old"]),
        (when("year", "after", "1960"), vec!["New"]),
        (when("added", "within_days", "1"), vec!["New", "Old", "Paper"]),
        (when("added", "before", "2000-01-01"), vec![]),
        (when("series", "is", "Nothing"), vec![]),
        (when("progress", "is", "not_started"), vec!["New", "Old", "Paper"]),
        (when("progress", "is", "finished"), vec![]),
    ] {
        assert_eq!(preview(&server, &library, all(vec![condition.clone()])).await, expected, "{condition}");
    }

    // Any of, and a group that counts as one.
    let rules = json!({ "match": "any", "conditions": [when("genre", "is", "Horror")],
        "groups": [{ "match": "all", "conditions": [when("author", "is", "Ann Author"), when("format", "is", "ebook")] }] });
    assert_eq!(preview(&server, &library, rules).await, ["New", "Paper"]);

    for rules in [all(vec![]), all(vec![when("year", "is", "later")]), all(vec![when("title", "is", "x")])] {
        let body = json!({ "library_id": library, "rules": rules });
        let reply = server.post("/smart-collections/preview", body).await;
        assert!(reply.status.is_client_error(), "{}", reply.status);
    }
}

#[tokio::test]
async fn membership_follows_the_library_and_each_viewers_own_progress() {
    let (server, library) = shelf().await;
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], false).await;

    let new = json!({ "library_id": library, "name": " Unfinished by Ann ", "shared": true,
        "rules": all(vec![when("author", "is", "Ann Author"), when("progress", "is_not", "finished")]) });
    server.send(Method::POST, "/smart-collections", &reader, Some(new.clone())).await.fails(403, "forbidden");
    let made = server.post("/smart-collections", new).await.ok();
    assert_eq!(made["name"], "Unfinished by Ann");
    let path = format!("/smart-collections/{}", made["id"].as_str().unwrap());
    let works = format!("{path}/works");
    assert_eq!(found(&server, &reader, &works).await, ["Old", "Paper"]);

    // Finishing a book takes it out for that person only.
    let old = server.works("sort=title").await[1]["id"].as_str().unwrap().to_owned();
    let full = server.get(&format!("/works/{old}")).await.ok();
    let edition = full["editions"][0]["id"].as_str().unwrap();
    let report = json!({ "position_ms": 500, "finished": true });
    server.send(Method::PUT, &format!("/editions/{edition}/progress"), &reader, Some(report)).await.ok();
    assert_eq!(found(&server, &reader, &works).await, ["Paper"]);
    assert_eq!(found(&server, &server.admin, &works).await, ["Old", "Paper"]);

    // A new book by the same author joins without anyone touching the rules.
    audio(&server.media("lib/Ann Author/Later/1.mp3"), 1, &[]);
    server.scan(&library).await;
    assert_eq!(found(&server, &reader, &works).await, ["Later", "Paper"]);

    // Without the library there is nothing to see or try.
    for target in [&path, &works] {
        server.send(Method::GET, target, &outsider, None).await.fails(404, "smart_collection_not_found");
    }
    assert_eq!(server.send(Method::GET, "/smart-collections", &outsider, None).await.ok(), json!([]));
    let probe = json!({ "library_id": library, "rules": all(vec![when("format", "is", "ebook")]) });
    server
        .send(Method::POST, "/smart-collections/preview", &outsider, Some(probe))
        .await
        .fails(404, "library_not_found");

    // A private one is its owner's alone, administrators included.
    let mine =
        json!({ "library_id": library, "name": "Mine", "rules": all(vec![when("format", "is", "ebook")]) });
    let mine = server.send(Method::POST, "/smart-collections", &reader, Some(mine)).await.ok();
    let mine = format!("/smart-collections/{}", mine["id"].as_str().unwrap());
    server.get(&mine).await.fails(404, "smart_collection_not_found");
    let change = json!({ "name": "Ebooks", "description": "To read" });
    let changed = server.send(Method::PATCH, &mine, &reader, Some(change)).await.ok();
    assert_eq!((&changed["name"], &changed["shared"]), (&json!("Ebooks"), &json!(false)));
    assert_eq!(server.send(Method::DELETE, &mine, &reader, None).await.status, 204);

    server.send(Method::PATCH, &path, &reader, Some(json!({ "name": "x" }))).await.fails(403, "forbidden");
    assert_eq!(server.delete(&path).await.status, 204);
    server.get(&path).await.fails(404, "smart_collection_not_found");
    // Phone apps see the ordinary collections, as before.
    let collections = server.app(Method::GET, "/api/collections", &server.admin, None).await.ok();
    assert_eq!(collections, json!({ "collections": [] }));
}
