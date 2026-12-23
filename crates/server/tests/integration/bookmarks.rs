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
