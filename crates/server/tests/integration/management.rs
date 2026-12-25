//! What whoever hosts the server can set, and that it holds: limits on every way of adding
//! or sending, suspension, branding and backups.

use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use shelfphonic_server::config::Config;
use tower::ServiceExt;

use super::support::{PASSWORD, Reply, Server, audio, config, epub, png};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// A set-up server that answers the management API.
async fn hosted() -> Server {
    let mut server = Server::fresh(|config| config.management_token = Some(TOKEN.into())).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    server
}

async fn manage(server: &Server, method: Method, path: &str, body: Option<Value>) -> Reply {
    server.app(method, &format!("/management/v1{path}"), TOKEN, body).await
}

async fn limit(server: &Server, limits: Value) {
    manage(server, Method::PUT, "/limits", Some(limits)).await.ok();
}

async fn status(server: &Server) -> Value {
    manage(server, Method::GET, "/status", None).await.ok()
}

async fn upload(server: &Server, path: &str, token: &str, method: Method, bytes: Vec<u8>) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/octet-stream");
    server.raw(request.body(Body::from(bytes)).unwrap()).await
}

fn account(name: &str) -> Value {
    json!({ "username": name, "password": PASSWORD, "role": "user", "can_download": true,
            "can_edit": false, "all_libraries": true })
}

/// A library with one audiobook, and the address its file plays at.
async fn with_audio(server: &Server, seconds: u32) -> String {
    audio(&server.media("lib/Ann Author/One/1.mp3"), seconds, &[]);
    server.library("Books", "lib").await;
    let work = server.only_work().await;
    format!("/files/{}/stream", work["editions"][0]["files"][0]["id"].as_str().unwrap())
}

#[tokio::test]
async fn management_is_off_without_a_token_and_takes_nothing_else() {
    let off = Server::new().await;
    for token in ["", TOKEN, off.admin.as_str()] {
        let reply = off.app(Method::GET, "/management/v1/status", token, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
    // Nothing to manage: the administrator is told so.
    assert_eq!(off.get("/dashboard/limits").await.ok()["managed"], false);

    let server = hosted().await;
    let key = json!({ "name": "script", "read_only": false, "current_password": PASSWORD });
    let key = server.post("/auth/api-keys", key).await.ok()["key"].as_str().unwrap().to_owned();
    for token in ["", "0123456789abcdef0123456789abcdeX", server.admin.as_str(), key.as_str()] {
        let reply = server.app(Method::GET, "/management/v1/status", token, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{token}");
        let reply =
            server.app(Method::PUT, "/management/v1/limits", token, Some(json!({ "max_users": 100 }))).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{token}");
    }
    // And the token is nothing to the server's own API.
    server.send(Method::GET, "/users", TOKEN, None).await.fails(401, "unauthorized");

    let report = status(&server).await;
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!((&report["healthy"], &report["checks"]["database"]), (&json!(true), &json!(true)));
    assert_eq!(report["usage"]["users"], 1);
    assert_eq!(report["suspension"], Value::Null);
}

#[test]
fn a_short_management_token_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings: Config = config(dir.path());
    settings.management_token = Some("too short".into());
    assert!(settings.validate().unwrap_err().to_string().contains("MANAGEMENT_TOKEN"));
    // As Compose passes a variable that isn't set.
    settings.management_token = Some(String::new());
    settings.validate().unwrap();
    assert_eq!(settings.management_token, None);
}

#[tokio::test]
async fn accounts_and_libraries_stop_at_their_limits_and_administrators_cannot_raise_them() {
    let server = hosted().await;
    limit(&server, json!({ "max_users": 3, "max_libraries": 1 })).await;

    // Sent at once, so that checking before adding would let too many in.
    let (a, b, c, d) = tokio::join!(
        server.post("/users", account("ann")),
        server.post("/users", account("ben")),
        server.post("/users", account("cat")),
        server.post("/users", account("dee")),
    );
    let replies = [a, b, c, d];
    assert_eq!(replies.iter().filter(|r| r.status == StatusCode::OK).count(), 2);
    for reply in replies.into_iter().filter(|r| r.status != StatusCode::OK) {
        reply.fails(409, "user_limit");
    }
    assert_eq!(server.get("/users").await.ok().as_array().unwrap().len(), 3);

    server.library("First", "one").await;
    std::fs::create_dir_all(server.media("two")).unwrap();
    let second = json!({ "name": "Second", "paths": [server.media("two")] });
    server.post("/libraries", second.clone()).await.fails(409, "library_limit");
    assert_eq!(server.get("/libraries").await.ok().as_array().unwrap().len(), 1);

    // Shown to the administrator, with nothing to change it by.
    let shown = server.get("/dashboard/limits").await.ok();
    assert_eq!((&shown["managed"], &shown["limits"]["max_users"]), (&json!(true), &json!(3)));
    assert_eq!((&shown["usage"]["users"], &shown["usage"]["libraries"]), (&json!(3), &json!(1)));
    for method in [Method::PUT, Method::POST, Method::PATCH, Method::DELETE] {
        let reply = server.send(method, "/dashboard/limits", &server.admin, Some(json!({}))).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    }
    let made = server.get("/users").await.ok();
    let name = made.as_array().unwrap().iter().find(|u| u["role"] == "user").unwrap()["username"].clone();
    let session = server.login(name.as_str().unwrap(), PASSWORD).await.ok();
    let token = session["access_token"].as_str().unwrap();
    server.send(Method::GET, "/dashboard/limits", token, None).await.fails(403, "forbidden");

    // A restart keeps them, and so does a lower limit keep what is there.
    let server = server.restart(|config| config.management_token = Some(TOKEN.into())).await;
    server.post("/libraries", second.clone()).await.fails(409, "library_limit");
    limit(&server, json!({ "max_users": 1, "max_libraries": 0 })).await;
    server.post("/users", account("eve")).await.fails(409, "user_limit");
    assert_eq!(server.get("/users").await.ok().as_array().unwrap().len(), 3);

    // Left out is no limit.
    limit(&server, json!({})).await;
    server.post("/users", account("eve")).await.ok();
    server.post("/libraries", second).await.ok();

    for bad in [json!({ "max_users": 0 }), json!({ "max_bytes_per_second": 1 }), json!({ "typo": 1 })] {
        let reply = manage(&server, Method::PUT, "/limits", Some(bad.clone())).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

#[tokio::test]
async fn nothing_is_stored_past_the_storage_limit() {
    let server = hosted().await;
    epub(&server.media("lib/Ann Author/One/One.epub"), "One", "Ann Author");
    let first = std::fs::metadata(server.media("lib/Ann Author/One/One.epub")).unwrap().len();
    let library = server.library("Books", "lib").await;
    assert_eq!(status(&server).await["usage"]["storage_bytes"], first);

    // Room for half of another book.
    limit(&server, json!({ "max_storage_bytes": first + first / 2 })).await;
    epub(&server.media("lib/Ann Author/Two/Two.epub"), "Two", "Ann Author");
    let job = server.scan(&library).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert!(job["error"].as_str().unwrap().contains("storage limit"), "{job}");
    assert_eq!(server.works("").await.len(), 1);

    // A book that goes makes room for the one that replaces it, in the same scan.
    std::fs::remove_dir_all(server.media("lib/Ann Author/One")).unwrap();
    let job = server.scan(&library).await;
    assert_eq!(job["state"], "completed", "{job}");
    assert_eq!(job["progress"]["added"], 1);
    let used = status(&server).await["usage"]["storage_bytes"].as_u64().unwrap();
    assert!(used > 0 && used <= first + first / 2, "{used}");

    // Other ways of storing things are held to the same number.
    limit(&server, json!({ "max_storage_bytes": used })).await;
    let font = super::fonts::font();
    upload(&server, "/api/v1/fonts?name=Mine", &server.admin, Method::POST, font.clone())
        .await
        .fails(409, "storage_limit");
    upload(&server, "/api/v1/imports/audiobookshelf", &server.admin, Method::POST, vec![0; 64])
        .await
        .fails(409, "storage_limit");
    limit(&server, json!({ "max_storage_bytes": used + font.len() as u64 })).await;
    upload(&server, "/api/v1/fonts?name=Mine", &server.admin, Method::POST, font.clone()).await.ok();
    let usage = status(&server).await["usage"].clone();
    assert_eq!(usage["font_bytes"], font.len());
    assert_eq!(usage["storage_bytes"], used + font.len() as u64);
}

#[tokio::test]
async fn audio_tools_make_nothing_without_room() {
    let server = hosted().await;
    audio(&server.media("lib/Ann Author/One/1.mp3"), 2, &[]);
    audio(&server.media("lib/Ann Author/One/2.mp3"), 2, &[]);
    server.library("Books", "lib").await;
    let edition = server.only_work().await["editions"][0]["id"].as_str().unwrap().to_owned();
    let used = status(&server).await["usage"]["storage_bytes"].as_u64().unwrap();
    limit(&server, json!({ "max_storage_bytes": used + 1000 })).await;
    let path = format!("/editions/{edition}/audio-jobs");
    server.post(&path, json!({ "kind": "combine" })).await.fails(409, "storage_limit");
    // Jobs that only read are not held up.
    server.post(&path, json!({ "kind": "check" })).await.ok();
}

#[tokio::test]
async fn no_books_are_sent_past_the_monthly_transfer_limit() {
    let server = hosted().await;
    let stream = with_audio(&server, 5).await;
    let work = server.only_work().await;
    assert_eq!(server.get(&stream).await.status, StatusCode::OK);
    let sent = status(&server).await["usage"]["transfer_bytes"].as_u64().unwrap();
    assert!(sent > 10_000, "{sent}");

    // Health checks and the management API are not counted.
    for _ in 0..3 {
        status(&server).await;
        server.app(Method::GET, "/health/ready", "", None).await;
    }
    assert_eq!(status(&server).await["usage"]["transfer_bytes"], sent);

    limit(&server, json!({ "monthly_transfer_bytes": sent })).await;
    let content = stream.replace("/stream", "/content");
    let converted = stream.replace("/stream", "/converted");
    for path in [&stream, &content, &converted] {
        server.get(path).await.fails(403, "transfer_limit");
    }
    let edition = work["editions"][0]["id"].as_str().unwrap();
    server.get(&format!("/editions/{edition}/download")).await.fails(403, "transfer_limit");
    // Lists, settings and the way to find out why still answer.
    assert_eq!(server.works("").await.len(), 1);
    server.get("/dashboard/limits").await.ok();
    let public = server.send(Method::GET, "/instance", "", None).await.ok();
    assert_eq!(public["transfer_exceeded"], true);

    // Counted over a restart.
    server.inner.save_counts().await;
    let server = server.restart(|config| config.management_token = Some(TOKEN.into())).await;
    server.get(&stream).await.fails(403, "transfer_limit");
    limit(&server, json!({ "monthly_transfer_bytes": sent * 100 })).await;
    assert_eq!(server.get(&stream).await.status, StatusCode::OK);
}

/// Asks for something and leaves its body unread.
async fn begin(server: &Server, path: &str) -> Body {
    let request = Request::builder()
        .uri(format!("/api/v1{path}"))
        .header("authorization", format!("Bearer {}", server.admin))
        .body(Body::empty())
        .unwrap();
    let response = server.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body()
}

#[tokio::test]
async fn what_is_being_sent_ends_when_the_server_is_suspended_or_runs_out() {
    let server = hosted().await;
    // Longer than one piece read from the disk.
    let stream = with_audio(&server, 120).await;
    let mut body = begin(&server, &stream).await;
    assert!(body.frame().await.unwrap().is_ok());
    manage(&server, Method::POST, "/suspend", Some(json!({}))).await.ok();
    assert!(body.frame().await.unwrap().is_err(), "it went on");
    manage(&server, Method::POST, "/reactivate", None).await.ok();

    let mut body = begin(&server, &stream).await;
    assert!(body.frame().await.unwrap().is_ok());
    limit(&server, json!({ "monthly_transfer_bytes": 1 })).await;
    assert!(body.frame().await.unwrap().is_err(), "it went on");
}

#[tokio::test]
async fn a_bandwidth_limit_spaces_out_what_is_sent() {
    let server = hosted().await;
    let stream = with_audio(&server, 60).await;
    let whole = server.get(&stream).await;
    let length = whole.bytes.len();
    // About two seconds' worth.
    limit(&server, json!({ "max_bytes_per_second": length / 2 })).await;
    let started = Instant::now();
    let paced = server.get(&stream).await;
    let took = started.elapsed();
    assert_eq!(paced.bytes, whole.bytes);
    assert_eq!(paced.headers["content-length"], length.to_string().as_str());
    assert!(took > Duration::from_millis(1500), "{took:?}");
    // Lists are not slowed.
    let started = Instant::now();
    server.works("").await;
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[tokio::test]
async fn conversions_for_listeners_are_limited() {
    let server = hosted().await;
    let converted = with_audio(&server, 30).await.replace("/stream", "/converted");
    limit(&server, json!({ "max_conversions": 0 })).await;
    server.get(&converted).await.fails(404, "conversion_off");
    let playlist = converted.replace("/converted", "/hls/output.m3u8");
    server.get(&playlist).await.fails(404, "conversion_off");
    limit(&server, json!({ "max_conversions": 1 })).await;
    // Unread, so it goes on converting.
    let held = begin(&server, &converted).await;
    server.get(&converted).await.fails(503, "busy");
    drop(held);
    for attempt in 0.. {
        let reply = server.get(&converted).await;
        if reply.status == StatusCode::OK {
            break;
        }
        assert!(attempt < 200, "the place was not given back");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn a_suspended_server_answers_only_health_management_and_why() {
    let server = hosted().await;
    let stream = with_audio(&server, 2).await;
    let reader = server.user("reader", &[], true).await;
    let body = json!({ "message": "Payment is overdue." });
    let suspended = manage(&server, Method::POST, "/suspend", Some(body)).await.ok();
    let since = suspended["suspension"]["since"].as_i64().unwrap();

    for token in [server.admin.as_str(), reader.as_str()] {
        server.send(Method::GET, "/works", token, None).await.fails(403, "instance_suspended");
        server.send(Method::GET, &stream, token, None).await.fails(403, "instance_suspended");
    }
    server.login("admin", PASSWORD).await.fails(403, "instance_suspended");
    server.send(Method::GET, "/setup", "", None).await.fails(403, "instance_suspended");
    for path in ["/status", "/opds/v1.2/", "/socket.io/?EIO=4&transport=polling", "/api/libraries"] {
        let reply = server.app(Method::GET, path, &server.admin, None).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
    }
    let public = server.send(Method::GET, "/instance", "", None).await.ok();
    assert_eq!(public["suspended"], true);
    assert_eq!(public["suspension_message"], "Payment is overdue.");
    for path in ["/health/live", "/health/ready"] {
        assert_eq!(server.app(Method::GET, path, "", None).await.status, StatusCode::OK);
    }
    assert_eq!(status(&server).await["suspension"]["message"], "Payment is overdue.");

    // It stays so over a restart, and asking again keeps when it began.
    let server = server.restart(|config| config.management_token = Some(TOKEN.into())).await;
    server.get("/works").await.fails(403, "instance_suspended");
    let again = manage(&server, Method::POST, "/suspend", Some(json!({}))).await.ok();
    assert_eq!(again["suspension"]["since"], since);

    manage(&server, Method::POST, "/reactivate", None).await.ok();
    assert_eq!(server.works("").await.len(), 1);
    // Nothing was thrown away: the same sign-in still works.
    server.send(Method::GET, "/works", &reader, None).await.ok();
}

#[tokio::test]
async fn branding_is_set_from_outside_and_read_by_anyone() {
    let server = hosted().await;
    let public = server.send(Method::GET, "/instance", "", None).await.ok();
    assert_eq!((&public["name"], &public["logo_version"]), (&Value::Null, &Value::Null));
    server.send(Method::GET, "/instance/logo", "", None).await.fails(404, "logo_not_found");

    let body = json!({ "name": " Harbour Audio ", "accent_color": "#2F6F4F",
                       "support_url": "mailto:help@example.com" });
    manage(&server, Method::PUT, "/branding", Some(body)).await.ok();
    for bad in [
        json!({ "accent_color": "red; background: url(x)" }),
        json!({ "accent_color": "#12345" }),
        json!({ "support_url": "javascript:alert(1)" }),
        json!({ "name": "x".repeat(61) }),
    ] {
        let reply = manage(&server, Method::PUT, "/branding", Some(bad)).await;
        reply.fails(422, "invalid_setting");
    }
    let logo = "/management/v1/branding/logo";
    upload(&server, logo, TOKEN, Method::PUT, b"<svg onload=alert(1)>".to_vec())
        .await
        .fails(422, "invalid_logo");
    upload(&server, logo, &server.admin, Method::PUT, png(64, 64)).await.fails(401, "unauthorized");
    let set = upload(&server, logo, TOKEN, Method::PUT, png(900, 300)).await.ok();

    let public = server.send(Method::GET, "/instance", "", None).await.ok();
    assert_eq!(public["name"], "Harbour Audio");
    assert_eq!(public["accent_color"], "#2f6f4f");
    assert_eq!(public["support_url"], "mailto:help@example.com");
    assert_eq!(public["logo_version"], set["logo_version"]);
    let served = server.send(Method::GET, "/instance/logo", "", None).await;
    assert_eq!(served.headers["content-type"], "image/png");
    let picture = image::load_from_memory(&served.bytes).unwrap();
    assert_eq!((picture.width(), picture.height()), (512, 171));

    assert_eq!(manage(&server, Method::DELETE, "/branding/logo", None).await.status, StatusCode::NO_CONTENT);
    server.send(Method::GET, "/instance/logo", "", None).await.fails(404, "logo_not_found");
    manage(&server, Method::PUT, "/branding", Some(json!({}))).await.ok();
    let public = server.send(Method::GET, "/instance", "", None).await.ok();
    assert_eq!(public["name"], Value::Null);
}

#[tokio::test]
async fn backups_are_taken_listed_and_fetched_on_request() {
    let server = hosted().await;
    assert_eq!(manage(&server, Method::GET, "/backups", None).await.ok(), json!([]));
    let taken = manage(&server, Method::POST, "/backups", None).await.ok();
    let name = taken["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("manual-") && name.ends_with(".db"), "{name}");
    let listed = manage(&server, Method::GET, "/backups", None).await.ok();
    assert_eq!(listed[0]["name"], name.as_str());
    assert_eq!(status(&server).await["checks"]["last_backup_at"], taken["created_at"]);

    let fetched = manage(&server, Method::GET, &format!("/backups/{name}"), None).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.headers["content-length"], fetched.bytes.len().to_string().as_str());
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("fetched.db");
    std::fs::write(&copy, &fetched.bytes).unwrap();
    shelfphonic_server::db::check(&copy).await.unwrap();

    for name in ["..%2Fshelfphonic.db", "..%2F..%2Fsecrets.key", "shelfphonic.db", "manual-1-x.db"] {
        let reply = manage(&server, Method::GET, &format!("/backups/{name}"), None).await;
        reply.fails(404, "backup_not_found");
    }
    let reply = server.app(Method::GET, &format!("/management/v1/backups/{name}"), &server.admin, None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);

    // Only as many are kept as of scheduled ones.
    for _ in 0..9 {
        manage(&server, Method::POST, "/backups", None).await.ok();
    }
    assert_eq!(manage(&server, Method::GET, "/backups", None).await.ok().as_array().unwrap().len(), 7);
}
