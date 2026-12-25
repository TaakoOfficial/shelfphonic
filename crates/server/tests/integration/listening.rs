use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};

use super::support::{PASSWORD, Server, audio};

#[tokio::test]
async fn the_web_players_listening_is_one_entry_per_stretch() {
    let server = Server::new().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 6, &[]);
    let library = server.library("Books", "lib").await;
    server.user("reader", &[&library], false).await;
    let reader = server.login("reader", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let outsider = server.user("outsider", &[], false).await;
    let work = server.only_work().await;
    let edition = work["editions"][0]["id"].as_str().unwrap();

    let path = "/listening/4f9f0a0e-2f0e-4c11-9a5e-000000000001";
    let report = |listened: i64, age: i64| {
        Some(json!({ "edition_id": edition, "day": "2026-05-04", "start_ms": 0, "position_ms": listened,
                     "listened_ms": listened, "began_age_ms": 60_000, "age_ms": age }))
    };
    for (listened, age) in [(2000, 100), (5000, 2000), (3000, 5000)] {
        let sent = server.send(Method::PUT, path, &reader, report(listened, age)).await;
        assert_eq!(sent.status, 204);
    }
    let history = server.send(Method::GET, "/listening", &reader, None).await.ok();
    // The most listened copy wins, even if it looks a little older; an old one changes nothing.
    assert_eq!(history["days"], json!([{ "day": "2026-05-04", "listened_ms": 5000 }]));
    assert_eq!(history["sessions"].as_array().unwrap().len(), 1);
    let one = &history["sessions"][0];
    assert_eq!((&one["client"], &one["work"]["id"]), (&json!("Shelfphonic web"), &work["id"]));
    assert_eq!(history["more"], false);

    // Saying what was heard does not move anyone, and apps see it too.
    let progress = format!("/editions/{edition}/progress");
    assert_eq!(server.send(Method::GET, &progress, &reader, None).await.ok(), Value::Null);
    let stats = server.app(Method::GET, "/api/me/listening-stats", &reader, None).await.ok();
    assert_eq!(stats["days"], json!({ "2026-05-04": 5 }));

    // Only your own.
    assert_eq!(server.get("/listening").await.ok()["sessions"], json!([]));
    server.send(Method::PUT, path, &outsider, report(1000, 0)).await.fails(404, "edition_not_found");
    server
        .send(Method::PUT, "/listening/nonsense", &reader, report(1000, 0))
        .await
        .fails(422, "invalid_session");

    // The mobile app is named as itself.
    let from_the_app = Request::put("/api/v1/listening/4f9f0a0e-2f0e-4c11-9a5e-000000000009")
        .header("authorization", format!("Bearer {reader}"))
        .header("user-agent", "Shelfphonic mobile (android)")
        .header("content-type", "application/json")
        .body(Body::from(report(9000, 0).unwrap().to_string()))
        .unwrap();
    assert_eq!(server.raw(from_the_app).await.status, 204);
    let history = server.send(Method::GET, "/listening", &reader, None).await.ok();
    let mobile = &history["sessions"][0];
    assert_eq!((&mobile["client"], &mobile["device"]), (&json!("Shelfphonic mobile"), &json!("Android")));
}
