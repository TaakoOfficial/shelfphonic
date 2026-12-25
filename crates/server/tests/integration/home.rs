use axum::http::Method;
use serde_json::{Value, json};
use shelfphonic_server::db::{self, now_ms};

use super::podcasts::{Host, server_with, subscribe};
use super::support::{Server, audio, epub};

/// A book's edition of the given title, and the book.
async fn book(server: &Server, title: &str) -> (String, String) {
    let found = server.works("page_size=200").await;
    let work = found.iter().find(|w| w["title"] == title).unwrap()["id"].as_str().unwrap().to_owned();
    let full = server.get(&format!("/works/{work}")).await.ok();
    (work, full["editions"][0]["id"].as_str().unwrap().to_owned())
}

async fn place(server: &Server, title: &str, series: &str, sequence: &str) {
    let work = book(server, title).await.0;
    let body = json!({ "series": [{ "name": series, "sequence": sequence }] });
    server.patch(&format!("/works/{work}"), body).await.ok();
}

async fn read(server: &Server, token: &str, title: &str, fraction: f64) {
    let edition = book(server, title).await.1;
    let body = json!({ "location": "a", "fraction": fraction, "finished": fraction >= 1.0 });
    let path = format!("/editions/{edition}/reading");
    server.send(Method::PUT, &path, token, Some(body)).await.ok();
}

async fn get(server: &Server, token: &str, path: &str) -> Value {
    server.send(Method::GET, path, token, None).await.ok()
}

fn titles(found: &Value) -> Vec<&str> {
    found.as_array().unwrap().iter().map(|r| r["work"]["title"].as_str().unwrap()).collect()
}

/// Two libraries. "Ann" has books in both, and each has a series called Saga.
async fn shelves() -> (Server, String, String) {
    let server = Server::new().await;
    for (title, author) in
        [("One", "Ann"), ("Two", "Ann"), ("Three", "Bea"), ("Alone", "Ann"), ("Other", "Cas")]
    {
        epub(&server.media(&format!("open/{title}.epub")), title, author);
    }
    for (title, author) in [("Hidden", "Ann"), ("Hidden Two", "Ann")] {
        epub(&server.media(&format!("secret/{title}.epub")), title, author);
    }
    let open = server.library("Open", "open").await;
    let secret = server.library("Secret", "secret").await;
    for (title, sequence) in [("One", "1"), ("Two", "2"), ("Three", "3")] {
        place(&server, title, "Saga", sequence).await;
    }
    (server, open, secret)
}

#[tokio::test]
async fn nothing_is_suggested_before_you_have_read_anything() {
    let (server, open, _) = shelves().await;
    let token = server.user("reader", &[&open], false).await;
    for path in ["/home/recommendations", "/home/next-in-series", "/home/new-episodes"] {
        assert_eq!(get(&server, &token, path).await, json!([]), "{path}");
    }
    assert_eq!(get(&server, &token, "/home/favourites").await, json!({ "authors": [], "narrators": [] }));
}

#[tokio::test]
async fn suggestions_come_from_your_books_and_say_why() {
    let (server, open, _) = shelves().await;
    let token = server.user("reader", &[&open], false).await;
    read(&server, &token, "One", 1.0).await;

    let next = get(&server, &token, "/home/next-in-series").await;
    assert_eq!(titles(&next), ["Two"]);
    assert_eq!(next[0]["series"]["name"], "Saga");
    assert_eq!(next[0]["series"]["sequence"], "2");
    assert_eq!(next[0]["after"], "One");

    let found = get(&server, &token, "/home/recommendations").await;
    // The series counts for more than the author, and both for more than nothing in common.
    assert_eq!(titles(&found), ["Two", "Three", "Alone"], "{found}");
    let reason = |n: usize| (found[n]["reason"]["kind"].as_str(), found[n]["reason"]["name"].as_str());
    assert_eq!(reason(0), (Some("series"), Some("Saga")));
    assert_eq!(reason(2), (Some("author"), Some("Ann")));
    assert!(found.as_array().unwrap().iter().all(|r| r["reason"]["title"] == "One"));

    let favourites = get(&server, &token, "/home/favourites").await;
    assert_eq!(favourites["authors"][0]["name"], "Ann");
    assert_eq!(favourites["authors"][0]["yours"], 1);
    // "Two" and "Alone": the books in the other library are not counted.
    assert_eq!(favourites["authors"][0]["more"], 2);

    // In the middle of the next book, there is no other "next".
    read(&server, &token, "Two", 0.5).await;
    assert_eq!(get(&server, &token, "/home/next-in-series").await, json!([]));
    assert_eq!(titles(&get(&server, &token, "/home/recommendations").await), ["Three", "Alone"]);
    read(&server, &token, "Two", 1.0).await;
    assert_eq!(titles(&get(&server, &token, "/home/next-in-series").await), ["Three"]);

    // Another person's reading is theirs alone.
    let other = server.user("other", &[&open], false).await;
    assert_eq!(get(&server, &other, "/home/recommendations").await, json!([]));
}

#[tokio::test]
async fn a_library_taken_away_leaves_no_trace_on_the_home_page() {
    let (server, open, secret) = shelves().await;
    let token = server.user("reader", &[&open, &secret], false).await;
    read(&server, &token, "Hidden", 1.0).await;
    let before = get(&server, &token, "/home/recommendations").await;
    assert!(titles(&before).contains(&"Hidden Two"), "{before}");

    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "reader").unwrap()["id"].clone();
    let path = format!("/users/{}", id.as_str().unwrap());
    server.patch(&path, json!({ "library_ids": [open] })).await.ok();
    for path in ["/home/recommendations", "/home/next-in-series"] {
        assert_eq!(get(&server, &token, path).await, json!([]), "{path}");
    }
    assert_eq!(get(&server, &token, "/home/favourites").await["authors"], json!([]));

    // Reading an open book by the same author brings back open books only.
    read(&server, &token, "Alone", 0.4).await;
    let text = get(&server, &token, "/home/recommendations").await.to_string();
    assert!(!text.contains("Hidden"), "{text}");
}

#[tokio::test]
async fn narrators_are_the_ones_you_heard() {
    let server = Server::new().await;
    for (album, narrator) in [("Heard", "Nina"), ("Also Nina", "Nina"), ("Ned Only", "Ned")] {
        let tags = [("album", album), ("artist", album), ("composer", narrator)];
        audio(&server.media(&format!("lib/{album}/1.mp3")), 2, &tags);
    }
    server.library("Books", "lib").await;
    let edition = book(&server, "Heard").await.1;
    server.put(&format!("/editions/{edition}/progress"), json!({ "position_ms": 500 })).await.ok();

    let found = server.get("/home/recommendations").await.ok();
    assert_eq!(titles(&found), ["Also Nina"], "{found}");
    assert_eq!(found[0]["reason"]["kind"], "narrator");
    assert_eq!(found[0]["reason"]["title"], "Heard");
    let favourites = server.get("/home/favourites").await.ok();
    assert_eq!(favourites["narrators"][0]["name"], "Nina");
    assert_eq!(favourites["narrators"][0]["more"], 1);
}

#[tokio::test]
async fn each_person_arranges_their_own_home_page() {
    let server = Server::new().await;
    let token = server.user("reader", &[], false).await;
    let usual = get(&server, &token, "/home/layout").await;
    assert_eq!(usual["sections"].as_array().unwrap().len(), 10);
    assert_eq!(usual["sections"][0], json!({ "id": "continue", "hidden": false }));

    let body =
        json!({ "sections": [{ "id": "lists", "hidden": false }, { "id": "continue", "hidden": true }] });
    let saved = server.send(Method::PUT, "/home/layout", &token, Some(body)).await.ok();
    assert_eq!(saved["sections"][0]["id"], "lists");
    assert_eq!(saved["sections"][1], json!({ "id": "continue", "hidden": true }));
    assert_eq!(saved["sections"].as_array().unwrap().len(), 10);
    assert_eq!(get(&server, &token, "/home/layout").await, saved);
    assert_eq!(server.get("/home/layout").await.ok(), usual, "the administrator's is as it was");

    for body in [
        json!({ "sections": [{ "id": "lists", "hidden": false }, { "id": "lists", "hidden": true }] }),
        json!({ "sections": [{ "id": "nonsense", "hidden": false }] }),
        json!({}),
    ] {
        let reply = server.send(Method::PUT, "/home/layout", &token, Some(body)).await;
        assert_eq!(reply.status, 422);
    }
    assert_eq!(get(&server, &token, "/home/layout").await, saved);
    assert_eq!(server.send(Method::DELETE, "/home/layout", &token, None).await.ok(), usual);
    server.send(Method::GET, "/home/layout", "", None).await.fails(401, "unauthorized");
    server
        .send(Method::PUT, "/home/layout", "", Some(json!({ "sections": [] })))
        .await
        .fails(401, "unauthorized");
}

#[tokio::test]
async fn new_episodes_are_recent_and_not_started() {
    let host = Host::start().await;
    host.feed("/feed", &[("one", 1), ("two", 2), ("three", 3)]);
    let server = server_with(|_| {}).await;
    let podcast = subscribe(&server, &host.url("/feed"), json!({})).await;
    let episodes = super::podcasts::episodes(&server, &podcast).await;
    let id = |title: &str| episodes.iter().find(|e| e["title"] == title).unwrap()["id"].as_str().unwrap();
    // The feed's dates are long past.
    assert_eq!(server.get("/home/new-episodes").await.ok(), json!([]));
    for (title, ago) in [("Episode one", 40), ("Episode two", 2), ("Episode three", 1)] {
        db::query("UPDATE episodes SET published_at = ? WHERE id = ?")
            .bind(now_ms() - ago * 86_400_000)
            .bind(id(title))
            .execute(&server.inner.db.write)
            .await
            .unwrap();
    }
    let new = async |token: &str| -> Vec<String> {
        let found = get(&server, token, "/home/new-episodes").await;
        found.as_array().unwrap().iter().map(|e| e["episode"]["title"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(new(&server.admin).await, ["Episode three", "Episode two"]);
    let progress = format!("/episodes/{}/progress", id("Episode three"));
    server.put(&progress, json!({ "position_ms": 5000 })).await.ok();
    assert_eq!(new(&server.admin).await, ["Episode two"]);
    let reader = server.user("reader", &[], false).await;
    assert_eq!(new(&reader).await, ["Episode three", "Episode two"]);
}

#[tokio::test]
async fn a_book_above_the_age_limit_is_not_suggested_or_counted() {
    let (server, open, _) = shelves().await;
    let token = server.user("child", &[&open], false).await;
    read(&server, &token, "One", 1.0).await;
    let two = book(&server, "Two").await.0;
    server.patch(&format!("/works/{two}"), json!({ "age_rating": 18 })).await.ok();
    let users = server.get("/users").await.ok();
    let child = users.as_array().unwrap().iter().find(|u| u["username"] == "child").unwrap();
    let held = json!({ "max_age_rating": 12, "allow_unrated": true });
    server.patch(&format!("/users/{}", child["id"].as_str().unwrap()), held).await.ok();

    // The next one you may see, as if the rated one were not there.
    assert_eq!(titles(&get(&server, &token, "/home/next-in-series").await), ["Three"]);
    assert_eq!(titles(&get(&server, &token, "/home/recommendations").await), ["Three", "Alone"]);
    // "Alone" only: the rated book is not among what more there is by this author.
    assert_eq!(get(&server, &token, "/home/favourites").await["authors"][0]["more"], 1);
}

#[tokio::test]
async fn a_dismissed_book_is_not_recommended_until_that_is_undone() {
    let (server, open, _) = shelves().await;
    let reader = server.user("reader", &[&open], false).await;
    let other = server.user("other", &[&open], false).await;
    for token in [&reader, &other] {
        read(&server, token, "One", 1.0).await;
    }
    let two = book(&server, "Two").await.0;
    let path = format!("/home/dismissed/{two}");

    for _ in 0..2 {
        let done = server.send(Method::PUT, &path, &reader, None).await;
        assert_eq!(done.status, 204);
    }
    let found = get(&server, &reader, "/home/recommendations").await;
    assert_eq!(titles(&found), ["Three", "Alone"], "{found}");
    // It is still the next of its series, and others are told of it as before.
    assert_eq!(titles(&get(&server, &reader, "/home/next-in-series").await), ["Two"]);
    assert_eq!(titles(&get(&server, &other, "/home/recommendations").await), ["Two", "Three", "Alone"]);
    let listed = get(&server, &reader, "/home/dismissed").await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["title"], "Two");
    assert_eq!(get(&server, &other, "/home/dismissed").await, json!([]));

    assert_eq!(server.send(Method::DELETE, &path, &reader, None).await.status, 204);
    assert_eq!(server.send(Method::DELETE, &path, &reader, None).await.status, 204);
    assert_eq!(get(&server, &reader, "/home/dismissed").await, json!([]));
    assert_eq!(titles(&get(&server, &reader, "/home/recommendations").await), ["Two", "Three", "Alone"]);
}

#[tokio::test]
async fn only_books_you_can_see_can_be_dismissed_and_a_merge_keeps_it() {
    let (server, open, secret) = shelves().await;
    let reader = server.user("reader", &[&open], false).await;
    let hidden = book(&server, "Hidden").await.0;
    let path = format!("/home/dismissed/{hidden}");
    server.send(Method::PUT, &path, &reader, None).await.fails(404, "work_not_found");
    server.send(Method::PUT, "/home/dismissed/nothing", &reader, None).await.fails(404, "work_not_found");

    // Dismissed, then its library is taken away: it is not listed either.
    let both = server.user("both", &[&open, &secret], false).await;
    assert_eq!(server.send(Method::PUT, &path, &both, None).await.status, 204);
    assert_eq!(get(&server, &both, "/home/dismissed").await[0]["title"], "Hidden");

    let second = book(&server, "Hidden Two").await.0;
    server.post(&format!("/works/{second}/merge"), json!({ "work_ids": [hidden] })).await;
    let listed = get(&server, &both, "/home/dismissed").await;
    assert_eq!(listed[0]["id"], second.as_str(), "{listed}");
}
