//! The administrator's dashboard: who may see it, that what it says is what happened, and
//! how long any of it is kept.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use shelfphonic_server::db;

use crate::support::{PASSWORD, Server, audio};

/// A server with one audiobook. Returns its edition and its file.
async fn shelf(server: &Server) -> (String, String) {
    audio(&server.media("books/Author/Tides/01.mp3"), 3, &[]);
    server.library("Books", "books").await;
    let work = server.only_work().await;
    let edition = &work["editions"][0];
    (edition["id"].as_str().unwrap().to_owned(), edition["files"][0]["id"].as_str().unwrap().to_owned())
}

async fn dashboard(server: &Server) -> Value {
    server.get("/dashboard").await.ok()
}

async fn start(server: &Server, path: &str, token: &str, agent: &str) -> (u16, Body) {
    let request = Request::get(path)
        .header("authorization", format!("Bearer {token}"))
        .header("user-agent", agent)
        .body(Body::empty())
        .unwrap();
    let response = server.router.clone().oneshot(request).await.unwrap();
    (response.status().as_u16(), response.into_body())
}

use tower::ServiceExt;

#[tokio::test]
async fn only_an_administrator_sees_it() {
    let server = Server::new().await;
    let reader = server.user("reader", &[], true).await;
    server.send(Method::GET, "/dashboard", "", None).await.fails(401, "unauthorized");
    server.send(Method::GET, "/dashboard", &reader, None).await.fails(403, "forbidden");

    // Not even an administrator's own key: keys don't reach accounts.
    let body = json!({ "name": "script", "current_password": PASSWORD });
    let key = server.post("/auth/api-keys", body).await.ok()["key"].as_str().unwrap().to_owned();
    assert_eq!(server.send(Method::GET, "/dashboard", &key, None).await.status, StatusCode::FORBIDDEN);

    let reply = server.get("/dashboard").await;
    assert_eq!(reply.headers["cache-control"], "no-store");
    reply.ok();
}

#[tokio::test]
async fn it_shows_what_is_playing_and_how_it_is_sent() {
    let server = Server::new().await;
    let (edition, file) = shelf(&server).await;
    let listener = server.user("listener", &[], false).await;
    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "listener").unwrap()["id"].clone();
    let path = format!("/users/{}", id.as_str().unwrap());
    server.patch(&path, json!({ "all_libraries": true })).await.ok();

    assert_eq!(dashboard(&server).await["playing"], json!([]));

    let (status, body) =
        start(&server, &format!("/api/v1/files/{file}/stream"), &listener, "TestBrowser/1").await;
    assert_eq!(status, 200);
    let sent = body.collect().await.unwrap().to_bytes().len();
    let report = dashboard(&server).await;
    let playing = &report["playing"][0];
    assert_eq!(playing["account"], "listener");
    assert_eq!(playing["format"], "mp3");
    assert_eq!(playing["converted"], false);
    assert_eq!(playing["converted_bitrate"], Value::Null);
    assert!(playing["file_bitrate"].as_i64().unwrap() > 0, "{playing}");
    assert_eq!(playing["source"], json!({ "kind": "local", "library": "Books" }));
    assert_eq!(playing["sent_bytes"], sent);
    assert_eq!(playing["device"], Value::Null);
    assert_eq!(playing["paused"], false);
    assert!(report["bandwidth"]["sent_bytes"].as_u64().unwrap() >= sent as u64);

    // Paused, then stopped.
    let streams = format!("/streams/{edition}");
    let put = server.send(Method::PUT, &streams, &listener, Some(json!({ "playing": false }))).await;
    assert_eq!(put.status, StatusCode::NO_CONTENT);
    assert_eq!(dashboard(&server).await["playing"][0]["paused"], true);
    server.send(Method::DELETE, &streams, &listener, None).await;
    assert_eq!(dashboard(&server).await["playing"], json!([]));

    // Converted, by an account with no limit, which is not cut off by stopping.
    let converted = format!("/api/v1/files/{file}/converted");
    let (status, body) = start(&server, &converted, &listener, "TestBrowser/1").await;
    assert_eq!(status, 200);
    server.send(Method::DELETE, &streams, &listener, None).await;
    assert!(body.collect().await.is_ok());
    let (_, body) = start(&server, &converted, &listener, "TestBrowser/1").await;
    body.collect().await.unwrap();
    let playing = dashboard(&server).await["playing"][0].clone();
    assert_eq!((&playing["converted"], &playing["converted_bitrate"]), (&json!(true), &json!(96_000)));

    // An app says what it is and what it runs on.
    server.send(Method::DELETE, &streams, &listener, None).await;
    let play = format!("/api/items/{edition}/play");
    let request = json!({ "deviceInfo": { "deviceId": "d", "clientName": "Shelf App", "clientVersion": "2",
                          "manufacturer": "Acme", "model": "Phone 3" }, "mediaPlayer": "exo" });
    server.app(Method::POST, &play, &server.admin, Some(request)).await.ok();
    // Direct play in an app reads the file, which takes no place for one who may download.
    let track = format!("/api/items/{edition}/file/{file}");
    let (status, body) = start(&server, &track, &server.admin, "okhttp").await;
    assert_eq!(status, 200);
    body.collect().await.unwrap();
    let playing = dashboard(&server).await["playing"][0].clone();
    assert_eq!(playing["account"], "admin");
    assert_eq!(playing["client"], "Shelf App 2");
    assert_eq!(playing["device"], "Acme Phone 3");
    assert_eq!(playing["format"], "mp3");
    assert!(playing["sent_bytes"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn failures_are_listed_without_saying_who_or_what() {
    let server = Server::new().await;
    let (edition, file) = shelf(&server).await;
    server.get("/works/a-secret-looking-id").await.fails(404, "work_not_found");
    server.send(Method::GET, "/works", "", None).await.fails(401, "unauthorized");

    // A stream that breaks off, here because it was stopped by a limited account.
    let listener = server.user("quillfeather", &[], false).await;
    let users = server.get("/users").await.ok();
    let id =
        users.as_array().unwrap().iter().find(|u| u["username"] == "quillfeather").unwrap()["id"].clone();
    let path = format!("/users/{}", id.as_str().unwrap());
    server.patch(&path, json!({ "all_libraries": true, "max_streams": 1 })).await.ok();
    let address = format!("/api/v1/files/{file}/stream");
    let (status, body) = start(&server, &address, &listener, "x").await;
    assert_eq!(status, 200);
    server.send(Method::DELETE, &format!("/streams/{edition}"), &listener, None).await;
    assert!(body.collect().await.is_err());

    std::fs::remove_file(server.media("books/Author/Tides/01.mp3")).unwrap();
    server.get(&format!("/files/{file}/stream")).await.fails(404, "file_missing");

    let report = dashboard(&server).await;
    let listed = |list: &Value| {
        list.as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (f["route"].as_str().unwrap().to_owned(), f["status"].as_u64().unwrap(), f["code"].clone())
            })
            .collect::<Vec<_>>()
    };
    let stream = "/api/v1/files/{id}/stream".to_owned();
    assert_eq!(
        listed(&report["stream_errors"]),
        [(stream.clone(), 404, json!("file_missing")), (stream.clone(), 200, json!("interrupted"))]
    );
    assert_eq!(
        listed(&report["requests"]["recent"])[2],
        ("/api/v1/works/{id}".into(), 404, json!("work_not_found"))
    );
    assert_eq!(listed(&report["requests"]["recent"]).len(), 3, "a lapsed sign-in is not a failure");
    let text = format!("{}{}", report["stream_errors"], report["requests"]);
    for private in ["quillfeather", "a-secret-looking-id", &file, &edition] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    assert!(report["requests"]["refused"].as_u64().unwrap() >= 3);
    assert_eq!(report["requests"]["failed"], 0);
}

#[tokio::test]
async fn history_is_kept_only_as_long_as_the_setting_says() {
    let server = Server::new().await;
    let stored = async |server: &Server| -> (i64, i64) {
        db::query_as("SELECT (SELECT COUNT(*) FROM server_failures), (SELECT COUNT(*) FROM server_traffic)")
            .fetch_one(&server.inner.db.read)
            .await
            .unwrap()
    };
    let eight_days_ago = shelfphonic_server::db::now_ms() - 8 * 24 * 60 * 60 * 1000;
    let hour_ago = shelfphonic_server::db::now_ms() - 60 * 60 * 1000;
    for at in [eight_days_ago, hour_ago] {
        db::query("INSERT INTO server_traffic VALUES (?, 500, 100)")
            .bind(at)
            .execute(&server.inner.db.write)
            .await
            .unwrap();
    }
    server.get("/works/nothing").await.fails(404, "work_not_found");
    let report = dashboard(&server).await;
    assert_eq!(report["history_days"], 7);
    assert_eq!(report["bandwidth"]["kept_sent_bytes"], 500);
    assert_eq!(report["bandwidth"]["kept_peak"], 100);
    assert_eq!(stored(&server).await, (1, 1), "the old row is gone");

    // Kept over a restart.
    let server = server.restart(|_| {}).await;
    assert_eq!(dashboard(&server).await["requests"]["recent"][0]["code"], "work_not_found");

    // Turned off, what was there is removed and nothing more is written.
    let server = server.restart(|config| config.history_days = 0).await;
    server.get("/works/nothing").await.fails(404, "work_not_found");
    let report = dashboard(&server).await;
    assert_eq!(report["requests"]["recent"][0]["code"], "work_not_found");
    assert_eq!(report["bandwidth"]["kept_sent_bytes"], Value::Null);
    for _ in 0..100 {
        if stored(&server).await == (0, 0) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(stored(&server).await, (0, 0));
}

#[tokio::test]
async fn it_reports_storage_the_machine_the_database_and_the_work() {
    let server = Server::new().await;
    shelf(&server).await;
    std::fs::create_dir_all(server.media("gone")).unwrap();
    server.library("Gone", "gone").await;
    std::fs::remove_dir_all(server.media("gone")).unwrap();

    let report = dashboard(&server).await;
    let storage = report["storage"].as_array().unwrap();
    let of = |name: &str| storage.iter().find(|s| s["library"] == name).unwrap();
    assert_eq!(of("Books")["state"], "reachable");
    assert!(of("Books")["latency_ms"].as_f64().unwrap() >= 0.0);
    assert_eq!(of("Gone")["state"], "unreachable");
    assert_eq!(of("Gone")["latency_ms"], Value::Null);

    assert!(report["database"]["read_ms"].is_number() && report["database"]["write_ms"].is_number());
    assert!(report["database"]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(report["database"]["last_backup_at"], Value::Null);
    assert_eq!(report["cache"]["used_bytes"], 0);
    assert_eq!((&report["cache"]["hits"], &report["cache"]["misses"]), (&json!(0), &json!(0)));
    assert_eq!(report["work"]["scans"], json!([]));
    assert_eq!(report["work"]["episode_downloads"], json!({ "waiting": 0, "failed": 0 }));
    assert_eq!(report["work"]["conversions_limit"], 4);
    // Nothing is measured before there has been an interval to measure.
    let bandwidth = &report["bandwidth"];
    assert_eq!(bandwidth["now"].is_null(), bandwidth["interval_seconds"].is_null());
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert!(report["machine"]["memory_total_bytes"].as_u64().unwrap_or(1) > 0);
        assert!(report["disks"].as_array().unwrap()[0]["holds"][0] == "Server data");
    }
}

/// The dashboard shipped for Grafana asks only for what `/metrics` has.
#[tokio::test]
async fn the_grafana_dashboard_uses_only_metrics_that_exist() {
    let token = "a-long-random-metrics-token";
    let server = Server::fresh(|config| config.metrics_token = Some(token.into())).await;
    let text = String::from_utf8(server.app(Method::GET, "/metrics", token, None).await.bytes).unwrap();
    let known: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("# TYPE "))
        .filter_map(|line| line.split_once(' '))
        .flat_map(|(name, kind)| {
            let parts: &[&str] = if kind == "histogram" { &["_bucket", "_sum", "_count"] } else { &[""] };
            parts.iter().map(move |part| (name, *part))
        })
        .map(|(name, part)| Box::leak(format!("{name}{part}").into_boxed_str()) as &str)
        .collect();

    let file = include_str!("../../../../docs/installation/grafana-dashboard.json");
    let dashboard: Value = serde_json::from_str(file).unwrap();
    let mut asked = 0;
    for panel in dashboard["panels"].as_array().unwrap() {
        for target in panel["targets"].as_array().unwrap() {
            let expr = target["expr"].as_str().unwrap();
            let names = expr
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .filter(|word| word.starts_with("shelfphonic_"));
            for name in names {
                assert!(known.contains(&name), "{name} is not a metric, in {expr}");
                asked += 1;
            }
        }
    }
    assert!(asked >= 15);
}
