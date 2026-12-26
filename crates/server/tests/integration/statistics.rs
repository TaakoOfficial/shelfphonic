use axum::http::Method;
use serde_json::{Value, json};

use super::support::{Server, audio};

fn report(edition: &str, day: &str, listened_ms: i64) -> Value {
    json!({ "edition_id": edition, "day": day, "start_ms": 0, "position_ms": 500,
            "listened_ms": listened_ms, "began_age_ms": 0, "age_ms": 0 })
}

#[tokio::test]
async fn statistics_are_each_persons_own() {
    let server = Server::new().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 1, &[("composer", "Nina Narrator")]);
    audio(&server.media("lib/Bob Writer/Two/1.mp3"), 1, &[("composer", "Nina Narrator")]);
    let library = server.library("Books", "lib").await;
    let reader = server.user("reader", &[&library], false).await;
    let mut editions = Vec::new();
    for work in server.works("sort=title").await {
        let full = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        editions.push(full["editions"][0]["id"].as_str().unwrap().to_owned());
    }

    let empty = server.send(Method::GET, "/statistics?today=2026-03-10", &reader, None).await.ok();
    assert_eq!(
        empty,
        json!({ "days": [], "read_days": [], "streaks": { "current": 0, "longest": 0 }, "finished_at": [], "finished": [],
                "authors": [], "narrators": [] })
    );

    for (n, (edition, day, ms)) in [
        (0, "2026-03-01", 120_000),
        (0, "2026-03-08", 600_000),
        (1, "2026-03-09", 60_000),
        (1, "2026-03-10", 90_000),
        // Too little to keep a streak going.
        (1, "2026-03-07", 1_000),
    ]
    .into_iter()
    .enumerate()
    {
        let path = format!("/listening/4f9f0a0e-2f0e-4c11-9a5e-00000000000{n}");
        let sent = server.send(Method::PUT, &path, &reader, Some(report(&editions[edition], day, ms))).await;
        assert_eq!(sent.status, 204);
    }
    let finished = json!({ "position_ms": 500, "finished": true });
    server
        .send(Method::PUT, &format!("/editions/{}/progress", editions[0]), &reader, Some(finished))
        .await
        .ok();

    let mine = server.send(Method::GET, "/statistics?today=2026-03-10", &reader, None).await.ok();
    assert_eq!(mine["days"].as_array().unwrap().len(), 5);
    assert_eq!(mine["days"][0], json!({ "day": "2026-03-01", "listened_ms": 120_000 }));
    assert_eq!(mine["streaks"], json!({ "current": 3, "longest": 3 }));
    assert_eq!(mine["finished_at"].as_array().unwrap().len(), 1);
    assert_eq!(mine["finished"][0]["work"]["title"], "One");
    let ranked = |list: &str| -> Vec<(String, i64, i64)> {
        mine[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                let number = |key: &str| a[key].as_i64().unwrap();
                (a["name"].as_str().unwrap().to_owned(), number("listened_ms"), number("books"))
            })
            .collect()
    };
    assert_eq!(ranked("authors"), [("Ann Author".into(), 720_000, 1), ("Bob Writer".into(), 151_000, 1)]);
    assert_eq!(ranked("narrators"), [("Nina Narrator".into(), 871_000, 2)]);

    // Someone else, administrator or not, sees only their own, and there is no way to ask.
    let theirs = server.get("/statistics?today=2026-03-10").await.ok();
    assert_eq!(
        (&theirs["days"], &theirs["finished_at"], &theirs["authors"]),
        (&json!([]), &json!([]), &json!([]))
    );
    server.get("/statistics?user=reader").await.fails(400, "invalid_request");
    assert_eq!(server.send(Method::GET, "/statistics", "", None).await.status, 401);
}
