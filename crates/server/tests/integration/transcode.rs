use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use tower::ServiceExt;

use super::support::{PASSWORD, Server, audio, epub};

/// A book whose one file is Apple Lossless, which most browsers can't play.
async fn with_lossless(server: &Server, seconds: u32) -> String {
    let path = server.media("lib/Ann Author/One/1.m4a");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=300:sample_rate=22050:duration={seconds}"))
        .args(["-c:a", "alac"])
        .arg(&path)
        .status()
        .expect("these tests need FFmpeg");
    assert!(status.success());
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    work["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn converts_from_any_point_to_mp3() {
    let server = Server::new().await;
    let file = with_lossless(&server, 6).await;
    let path = format!("/files/{file}/converted");

    let whole = server.get(&path).await;
    assert_eq!(whole.status, StatusCode::OK);
    assert_eq!(whole.headers["content-type"], "audio/mpeg");
    let rest = server.get(&format!("{path}?start_ms=4000")).await;
    // Two of the six seconds, at 96 kbit/s.
    assert!((20_000..30_000).contains(&rest.bytes.len()), "{}", rest.bytes.len());
    assert!(whole.bytes.len() > rest.bytes.len() * 2);
    server.get(&format!("{path}?start_ms=60000")).await.fails(422, "cannot_convert");

    let outsider = server.user("outsider", &[], true).await;
    server.send(Method::GET, &path, &outsider, None).await.fails(404, "file_not_found");
    server.send(Method::GET, &path, "", None).await.fails(401, "unauthorized");
}

#[tokio::test]
async fn only_so_many_run_at_once() {
    let mut server = Server::fresh(|config| config.max_transcodes = 1).await;
    let body = serde_json::json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    epub(&server.media("lib/Bo/Text.epub"), "Text", "Bo");
    audio(&server.media("lib/Ann Author/Long/1.mp3"), 600, &[]);
    server.library("Books", "lib").await;
    let works = server.works("sort=title").await;
    let mut files = Vec::new();
    for work in &works {
        let full = server.get(&format!("/works/{}", work["id"].as_str().unwrap())).await.ok();
        files.push(full["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned());
    }
    server.get(&format!("/files/{}/converted", files[1])).await.fails(422, "not_audio");

    let path = format!("/files/{}/converted", files[0]);
    let request = || {
        Request::get(format!("/api/v1{path}"))
            .header("authorization", format!("Bearer {}", server.admin))
            .body(Body::empty())
            .unwrap()
    };
    // Nobody reads this one, so its FFmpeg stays.
    let held = server.router.clone().oneshot(request()).await.unwrap();
    assert_eq!(held.status(), StatusCode::OK);
    server.get(&path).await.fails(503, "busy");
    // Leaving gives the place back.
    drop(held);
    for _ in 0..100 {
        let next = server.router.clone().oneshot(request()).await.unwrap();
        if next.status() == StatusCode::OK {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the place was not given back");
}

#[tokio::test]
async fn can_be_turned_off() {
    let server = Server::new().await;
    let file = with_lossless(&server, 1).await;
    let server = server.restart(|config| config.max_transcodes = 0).await;
    server.get(&format!("/files/{file}/converted")).await.fails(404, "conversion_off");
}
