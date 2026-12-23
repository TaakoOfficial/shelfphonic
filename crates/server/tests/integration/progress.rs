use axum::http::Method;
use serde_json::{Value, json};

use crate::support::{Server, audio, epub};

/// A server with one ten-second audiobook of two files. Returns the progress path too.
async fn with_book() -> (Server, String, String) {
    let server = Server::new().await;
    audio(&server.media("lib/A/Book/1.mp3"), 4, &[]);
    audio(&server.media("lib/A/Book/2.mp3"), 6, &[]);
    let library = server.library("Books", "lib").await;
    let edition = server.only_work().await["editions"][0]["id"].as_str().unwrap().to_owned();
    (server, library, format!("/editions/{edition}/progress"))
}

#[tokio::test]
async fn remembers_a_position_and_lists_it() {
    let (server, _, path) = with_book().await;
    assert_eq!(server.get(&path).await.ok(), Value::Null);
    assert!(server.works("progress=started").await.is_empty());
    let saved = server.put(&path, json!({ "position_ms": 5000 })).await.ok();
    assert_eq!((&saved["position_ms"], &saved["finished"]), (&json!(5000), &json!(false)));
    let started = server.works("progress=started&sort=listened&order=desc").await;
    assert_eq!(started[0]["progress"]["position_ms"], 5000);
    assert!(started[0]["progress"]["duration_ms"].as_i64().unwrap() >= 10_000);
    assert_eq!(server.only_work().await["editions"][0]["progress"], saved);

    // Reaching the end finishes a book; going back opens it again.
    let end = server.put(&path, json!({ "position_ms": 99_000_000 })).await.ok();
    assert_eq!(end["finished"], true);
    assert!(end["position_ms"].as_i64().unwrap() < 11_000, "{end}");
    assert!(server.works("progress=started").await.is_empty());
    assert_eq!(server.works("progress=finished").await.len(), 1);
    assert_eq!(server.put(&path, json!({ "position_ms": 10 })).await.ok()["finished"], false);
    let marked = server.put(&path, json!({ "position_ms": 10, "finished": true })).await.ok();
    assert_eq!(marked["finished"], true);

    assert_eq!(server.delete(&path).await.status, 204);
    assert_eq!(server.get(&path).await.ok(), Value::Null);
}

#[tokio::test]
async fn the_newest_action_wins_not_the_furthest_position() {
    let (server, _, path) = with_book().await;
    server.put(&path, json!({ "position_ms": 8000 })).await.ok();
    let rewound = server.put(&path, json!({ "position_ms": 2000 })).await.ok();
    assert_eq!(rewound["position_ms"], 2000);
    // A phone that was offline reports an hour late.
    let late = json!({ "position_ms": 9000, "finished": true, "age_ms": 3_600_000 });
    assert_eq!(server.put(&path, late).await.ok(), rewound);

    let (server, _, path) = with_book().await;
    server.put(&path, json!({ "position_ms": 1000, "age_ms": 7_200_000 })).await.ok();
    let newer = json!({ "position_ms": 3000, "age_ms": 3_600_000 });
    assert_eq!(server.put(&path, newer).await.ok()["position_ms"], 3000);
}

#[tokio::test]
async fn progress_is_personal_and_survives_moving_files() {
    let (server, library, path) = with_book().await;
    let reader = server.user("reader", &[&library], false).await;
    server.put(&path, json!({ "position_ms": 5000 })).await.ok();
    assert_eq!(server.send(Method::GET, &path, &reader, None).await.ok(), Value::Null);
    let theirs = server.send(Method::GET, "/works?progress=started", &reader, None).await.ok();
    assert_eq!(theirs["total"], 0);

    std::fs::rename(server.media("lib/A/Book"), server.media("lib/A/Renamed")).unwrap();
    server.scan(&library).await;
    assert_eq!(server.get(&path).await.ok()["position_ms"], 5000);
}

#[tokio::test]
async fn listening_needs_no_download_permission() {
    let (server, library, _) = with_book().await;
    epub(&server.media("lib/B/Text.epub"), "Text", "Ann");
    server.scan(&library).await;
    let reader = server.user("reader", &[&library], false).await;
    let get = async |path: String| server.send(Method::GET, &path, &reader, None).await;
    let detail = async |kind: &str| {
        let id = server.works(&format!("kind={kind}")).await[0]["id"].as_str().unwrap().to_owned();
        server.get(&format!("/works/{id}")).await.ok()["editions"][0].clone()
    };
    let audio = detail("audiobook").await;
    let file = audio["files"][0]["id"].as_str().unwrap();
    let played = get(format!("/files/{file}/stream")).await;
    assert_eq!(played.status, 200);
    assert_eq!(played.headers["content-type"], "audio/mpeg");
    assert!(played.headers["content-disposition"].to_str().unwrap().starts_with("inline"));
    get(format!("/files/{file}/content")).await.fails(403, "forbidden");

    let text = detail("ebook").await;
    get(format!("/files/{}/stream", text["files"][0]["id"].as_str().unwrap())).await.fails(422, "not_audio");
    let path = format!("/editions/{}/progress", text["id"].as_str().unwrap());
    server.put(&path, json!({ "position_ms": 1 })).await.fails(422, "not_an_audiobook");
    let path = format!("/editions/{}/progress", audio["id"].as_str().unwrap());
    server.put(&path, json!({ "position_ms": -1 })).await.fails(422, "invalid_progress");
}
