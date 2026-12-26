use axum::http::Method;
use serde_json::{Value, json};

use super::support::{Server, audio};

#[tokio::test]
async fn bookmarks_belong_to_the_person_and_the_recording() {
    let server = Server::new().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 6, &[]);
    let library = server.library("Books", "lib").await;
    let reader = server.user("reader", &[&library], false).await;
    let outsider = server.user("outsider", &[], false).await;
    let work = server.only_work().await;
    let all = format!("/editions/{}/bookmarks", work["editions"][0]["id"].as_str().unwrap());

    let title = |text: &str| Some(json!({ "title": text }));
    for (second, name) in [(4, "Later"), (1, " First ")] {
        server.send(Method::PUT, &format!("{all}/{second}"), &reader, title(name)).await.ok();
    }
    server.send(Method::PUT, &format!("{all}/4"), &reader, title("Renamed")).await.ok();
    let marks = server.send(Method::GET, &all, &reader, None).await.ok();
    let seen: Vec<(&Value, &Value)> =
        marks.as_array().unwrap().iter().map(|m| (&m["seconds"], &m["title"])).collect();
    assert_eq!(seen, [(&json!(1), &json!("First")), (&json!(4), &json!("Renamed"))]);

    // Nobody else's, not even an administrator's.
    assert_eq!(server.get(&all).await.ok(), json!([]));
    server.delete(&format!("{all}/1")).await.fails(404, "bookmark_not_found");
    server.send(Method::GET, &all, &outsider, None).await.fails(404, "edition_not_found");
    server
        .send(Method::PUT, &format!("{all}/1"), &outsider, title("x"))
        .await
        .fails(404, "edition_not_found");
    server.send(Method::PUT, &format!("{all}/-1"), &reader, title("x")).await.fails(422, "invalid_bookmark");

    let removed = server.send(Method::DELETE, &format!("{all}/1"), &reader, None).await;
    assert_eq!(removed.status, 204);
    assert_eq!(server.send(Method::GET, &all, &reader, None).await.ok().as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn late_changes_do_not_undo_a_removal_or_lose_a_name() {
    let server = Server::new().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 6, &[]);
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    let all = format!("/editions/{}/bookmarks", work["editions"][0]["id"].as_str().unwrap());
    let at = |second: i64| format!("{all}/{second}");

    // Made an hour ago without a connection, and sent twice.
    let made = json!({ "title": "Here", "age_ms": 3_600_000 });
    server.put(&at(2), made.clone()).await.ok();
    assert_eq!(server.put(&at(2), made.clone()).await.ok()["title"], "Here");
    // Another device's name for the same second is kept beside it, once.
    for _ in 0..2 {
        let both = server.put(&at(2), json!({ "title": "There", "age_ms": 0 })).await.ok();
        assert_eq!(both["title"], "Here / There");
    }
    // A rename over the name that is there replaces it.
    let rename = json!({ "title": "Chapter", "base": "Here / There", "age_ms": 0 });
    assert_eq!(server.put(&at(2), rename).await.ok()["title"], "Chapter");

    server.delete(&format!("{}?seen=Here", at(2))).await.fails(409, "bookmark_changed");
    assert_eq!(server.delete(&format!("{}?seen=Chapter", at(2))).await.status, 204);
    // What was done before the removal stays gone; a rename of what is gone does too.
    server.put(&at(2), made).await.fails(409, "bookmark_removed");
    let rename = json!({ "title": "Again", "base": "Chapter", "age_ms": 0 });
    server.put(&at(2), rename).await.fails(409, "bookmark_removed");
    assert_eq!(server.get(&all).await.ok(), json!([]));
    // Made after it, or here and now, it is a new one.
    server.put(&at(2), json!({ "title": "New" })).await.ok();
    server.delete(&format!("{}?age_ms=60000", at(2))).await;
    assert_eq!(server.put(&at(2), json!({ "title": "Since", "age_ms": 1000 })).await.ok()["title"], "Since");
}
