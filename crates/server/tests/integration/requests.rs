//! Asking for books the server doesn't have, and answering.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{Server, epub};

fn wanted(title: &str) -> Value {
    json!({ "title": title, "author": "Jane Austen", "kind": "ebook" })
}

async fn ask(server: &Server, token: &str, body: Value) -> crate::support::Reply {
    server.send(Method::POST, "/requests", token, Some(body)).await
}

async fn listed(server: &Server, token: &str, open: bool) -> Vec<Value> {
    let page = server.send(Method::GET, &format!("/requests?open={open}"), token, None).await.ok();
    page["items"].as_array().unwrap().clone()
}

fn id(request: &Value) -> &str {
    request["id"].as_str().unwrap()
}

async fn waiting(server: &Server) -> i64 {
    server.get("/requests/waiting").await.ok()["open"].as_i64().unwrap()
}

#[tokio::test]
async fn people_see_and_withdraw_only_their_own() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let bob = server.user("bob", &[], false).await;

    server.send(Method::GET, "/requests", "", None).await.fails(401, "unauthorized");
    let mut body = wanted("  Sanditon \u{0007} ");
    body["note"] = json!("Any edition.\nNo hurry.\u{0000}");
    let asked = ask(&server, &ada, body).await.ok();
    assert_eq!(asked["title"], "Sanditon");
    assert_eq!(asked["note"], "Any edition.\nNo hurry.");
    assert_eq!(asked["state"], "open");
    assert_eq!(asked["mine"], true);
    // Only administrators are told who asked.
    assert_eq!(asked["requested_by"], Value::Null);

    assert_eq!(listed(&server, &ada, true).await.len(), 1);
    assert!(listed(&server, &bob, true).await.is_empty());
    let all = listed(&server, &server.admin, true).await;
    assert_eq!(all[0]["requested_by"], "ada");
    assert_eq!(all[0]["mine"], false);
    assert_eq!(waiting(&server).await, 1);

    for (method, path, body) in [
        (Method::GET, "/requests/waiting".to_owned(), None),
        (Method::POST, format!("/requests/{}/decline", id(&asked)), Some(json!({ "reason": "No" }))),
        (Method::POST, format!("/requests/{}/fulfil", id(&asked)), Some(json!({}))),
        (Method::GET, format!("/requests/{}/books?q=a", id(&asked)), None),
    ] {
        server.send(method, &path, &ada, body).await.fails(403, "forbidden");
    }

    let path = format!("/requests/{}", id(&asked));
    server.send(Method::DELETE, &path, &bob, None).await.fails(404, "request_not_found");
    // An administrator answers; withdrawing is for the person who asked.
    server.delete(&path).await.fails(404, "request_not_found");
    assert_eq!(server.send(Method::DELETE, &path, &ada, None).await.status, StatusCode::NO_CONTENT);
    assert!(listed(&server, &ada, true).await.is_empty());
    assert_eq!(waiting(&server).await, 0);
}

#[tokio::test]
async fn requests_are_bounded() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;

    for body in [
        wanted(""),
        wanted(" \u{0001} "),
        wanted(&"é".repeat(201)),
        json!({ "title": "Emma", "author": "", "kind": "ebook" }),
        json!({ "title": "Emma", "author": "a".repeat(201), "kind": "ebook" }),
        json!({ "title": "Emma", "author": "Jane Austen", "kind": "ebook", "note": "n".repeat(1001) }),
    ] {
        ask(&server, &ada, body).await.fails(422, "invalid_request_text");
    }
    ask(&server, &ada, json!({ "title": "Emma", "author": "Jane Austen", "kind": "comic" }))
        .await
        .fails(422, "invalid_request");
    ask(&server, &ada, wanted(&"é".repeat(200))).await.ok();
    ask(&server, &ada, wanted("Emma")).await.ok();
    ask(&server, &ada, wanted("EMMA")).await.fails(409, "already_requested");
    let mut heard = wanted("Emma");
    heard["kind"] = json!("audiobook");
    ask(&server, &ada, heard).await.ok();

    for n in 3..19 {
        ask(&server, &ada, wanted(&format!("Book {n}"))).await.ok();
    }
    // Sent together, only as many as there is room for get in.
    let (a, b, c) = tokio::join!(
        ask(&server, &ada, wanted("One")),
        ask(&server, &ada, wanted("Two")),
        ask(&server, &ada, wanted("Three")),
    );
    let refused: Vec<_> = [a, b, c].into_iter().filter(|r| r.status != StatusCode::OK).collect();
    assert_eq!(refused.len(), 2);
    for reply in refused {
        reply.fails(409, "too_many_requests_open");
    }
    assert_eq!(listed(&server, &ada, true).await.len(), 20);
    // Someone else still has their own room.
    ask(&server, &server.admin, wanted("Emma")).await.ok();

    // An answer makes room.
    let first = listed(&server, &ada, true).await[0].clone();
    server
        .post(&format!("/requests/{}/decline", id(&first)), json!({ "reason": "Not this one." }))
        .await
        .ok();
    ask(&server, &ada, wanted("Persuasion")).await.ok();
}

#[tokio::test]
async fn administrators_decline_with_a_reason() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let asked = ask(&server, &ada, wanted("Sanditon")).await.ok();
    let decline = format!("/requests/{}/decline", id(&asked));

    server.post(&decline, json!({ "reason": "  " })).await.fails(422, "invalid_request_text");
    server.post(&decline, json!({ "reason": "r".repeat(501) })).await.fails(422, "invalid_request_text");
    server.post("/requests/nothing/decline", json!({ "reason": "No" })).await.fails(404, "request_not_found");
    let declined = server.post(&decline, json!({ "reason": "It was never finished." })).await.ok();
    assert_eq!(declined["state"], "declined");
    server.post(&decline, json!({ "reason": "Again" })).await.fails(409, "request_closed");
    server.post(&format!("/requests/{}/fulfil", id(&asked)), json!({})).await.fails(409, "request_closed");

    assert!(listed(&server, &ada, true).await.is_empty());
    let answered = listed(&server, &ada, false).await;
    assert_eq!(answered[0]["reason"], "It was never finished.");
    assert!(answered[0]["closed_at"].is_i64());
    assert_eq!(waiting(&server).await, 0);
    // It can be asked for again, and the answered one cleared.
    ask(&server, &ada, wanted("Sanditon")).await.ok();
    let cleared = server.send(Method::DELETE, &format!("/requests/{}", id(&asked)), &ada, None).await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_linked_book_must_be_one_the_requester_can_see() {
    let server = Server::new().await;
    epub(&server.media("shared/Emma.epub"), "Emma", "Jane Austen");
    epub(&server.media("private/Emma.epub"), "Emma Annotated", "Jane Austen");
    epub(&server.media("private/Persuasion.epub"), "Persuasion", "Jane Austen");
    let shared = server.library("Shared", "shared").await;
    let hidden = server.library("Private", "private").await;
    let ada = server.user("ada", &[&shared], false).await;
    let work =
        |works: &[Value], title: &str| id(works.iter().find(|w| w["title"] == title).unwrap()).to_owned();
    let works = server.works("sort=title").await;
    let (seen, unseen) = (work(&works, "Emma"), work(&works, "Emma Annotated"));

    let asked = ask(&server, &ada, wanted("Emma")).await.ok();
    let fulfil = format!("/requests/{}/fulfil", id(&asked));
    let found = server.get(&format!("/requests/{}/books?q=Emma", id(&asked))).await.ok();
    assert_eq!(found, json!([{ "id": seen, "title": "Emma", "authors": ["Jane Austen"] }]));

    for missing in [unseen.as_str(), "nothing"] {
        server.post(&fulfil, json!({ "work_id": missing })).await.fails(422, "book_not_visible");
    }
    let mut heard = wanted("Emma");
    heard["kind"] = json!("audiobook");
    let heard = ask(&server, &ada, heard).await.ok();
    server
        .post(&format!("/requests/{}/fulfil", id(&heard)), json!({ "work_id": seen }))
        .await
        .fails(422, "wrong_format");
    let done = server.post(&fulfil, json!({ "work_id": seen })).await.ok();
    assert_eq!(done["state"], "fulfilled");
    assert_eq!(done["book"], json!({ "id": seen, "title": "Emma" }));
    assert_eq!(listed(&server, &ada, false).await[0]["book"]["id"], seen.as_str());

    // Once the library is taken away, the book is no longer named.
    let users = server.get("/users").await.ok();
    let account = users.as_array().unwrap().iter().find(|u| u["username"] == "ada").unwrap().clone();
    server.patch(&format!("/users/{}", id(&account)), json!({ "library_ids": [] })).await.ok();
    assert_eq!(listed(&server, &ada, false).await[0]["book"], Value::Null);
    assert_eq!(listed(&server, &server.admin, false).await[0]["book"]["title"], "Emma");
    server.patch(&format!("/users/{}", id(&account)), json!({ "library_ids": [shared, hidden] })).await.ok();

    // Merged into another book, the link follows.
    let persuasion = work(&works, "Persuasion");
    let next = ask(&server, &ada, wanted("Persuasion")).await.ok();
    server.post(&format!("/requests/{}/fulfil", id(&next)), json!({ "work_id": persuasion })).await.ok();
    server.post(&format!("/works/{unseen}/merge"), json!({ "work_ids": [persuasion] })).await.ok();
    let answered = listed(&server, &ada, false).await;
    let linked = answered.iter().find(|r| r["id"] == next["id"]).unwrap();
    assert_eq!(linked["book"]["id"], unseen.as_str());

    // Deleting the account takes its requests with it.
    assert_eq!(server.delete(&format!("/users/{}", id(&account))).await.status, StatusCode::NO_CONTENT);
    assert!(listed(&server, &server.admin, true).await.is_empty());
    assert!(listed(&server, &server.admin, false).await.is_empty());
}

async fn unread(server: &Server, token: &str) -> i64 {
    server.send(Method::GET, "/requests/unread", token, None).await.ok()["unread"].as_i64().unwrap()
}

#[tokio::test]
async fn an_answer_is_news_until_the_person_who_asked_has_seen_it() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let bob = server.user("bob", &[], false).await;
    let first = ask(&server, &ada, wanted("Sanditon")).await.ok();
    let second = ask(&server, &ada, wanted("Persuasion")).await.ok();
    assert_eq!(first["unread"], false);
    assert_eq!(unread(&server, &ada).await, 0);

    server.post(&format!("/requests/{}/decline", id(&first)), json!({ "reason": "No" })).await.ok();
    let answered = server.post(&format!("/requests/{}/fulfil", id(&second)), json!({})).await.ok();
    // Not news to the administrator who gave it, nor to anyone who didn't ask.
    assert_eq!(answered["unread"], false);
    assert_eq!(unread(&server, &server.admin).await, 0);
    assert_eq!(unread(&server, &bob).await, 0);
    assert_eq!(unread(&server, &ada).await, 2);
    assert!(listed(&server, &ada, false).await.iter().all(|r| r["unread"] == true));

    let seen = async |token: &str, ids: Value| {
        server.send(Method::POST, "/requests/seen", token, Some(json!({ "ids": ids }))).await
    };
    // Someone else can't mark them.
    assert_eq!(seen(&bob, json!([id(&first)])).await.status, StatusCode::NO_CONTENT);
    assert_eq!(unread(&server, &ada).await, 2);
    // Only those named are marked.
    assert_eq!(seen(&ada, json!([id(&first), "nothing"])).await.status, StatusCode::NO_CONTENT);
    assert_eq!(unread(&server, &ada).await, 1);
    assert_eq!(seen(&ada, json!([])).await.status, StatusCode::NO_CONTENT);
    seen(&ada, json!(vec!["x"; 51])).await.fails(422, "too_many_requests_named");
    server.send(Method::GET, "/requests/unread", "", None).await.fails(401, "unauthorized");

    // Answering one's own request is not news either.
    let own = ask(&server, &server.admin, wanted("Emma")).await.ok();
    server.post(&format!("/requests/{}/fulfil", id(&own)), json!({})).await.ok();
    assert_eq!(unread(&server, &server.admin).await, 0);
}
