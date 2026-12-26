use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::json;
use shelfphonic_server::db::{self, now_ms};

use crate::support::{PASSWORD, Server, epub};

#[tokio::test]
async fn setup_succeeds_exactly_once() {
    let server = Server::fresh(|_| {}).await;
    assert_eq!(server.get("/setup").await.ok()["needs_setup"], true);
    let attempt = |name: &'static str| {
        let body = json!({ "username": name, "password": PASSWORD });
        server.send(Method::POST, "/setup", "", Some(body))
    };
    let (a, b, c) = tokio::join!(attempt("one"), attempt("two"), attempt("three"));
    let winners = [a, b, c].iter().filter(|r| r.status == StatusCode::OK).count();
    assert_eq!(winners, 1);
    attempt("four").await.fails(409, "already_set_up");
    assert_eq!(server.get("/setup").await.ok()["needs_setup"], false);
}

#[tokio::test]
async fn a_setup_token_is_enforced_when_configured() {
    let server = Server::fresh(|c| c.setup_token = Some("letmein".into())).await;
    let mut body = json!({ "username": "admin", "password": PASSWORD });
    server.send(Method::POST, "/setup", "", Some(body.clone())).await.fails(422, "wrong_setup_token");
    body["setup_token"] = "letmein".into();
    server.send(Method::POST, "/setup", "", Some(body)).await.ok();
}

#[tokio::test]
async fn guessing_passwords_is_limited() {
    let server = Server::new().await;
    server.login("nobody", "whatever-it-is").await.fails(401, "bad_credentials");
    for _ in 0..10 {
        server.login("admin", "wrong-password").await.fails(401, "bad_credentials");
    }
    server.login("admin", PASSWORD).await.fails(429, "too_many_attempts");
}

#[tokio::test]
async fn a_look_alike_name_reaches_no_account() {
    let server = Server::new().await;
    // A soft hyphen, and a fullwidth letter: PostgreSQL's collation reads both as "admin".
    for name in ["ad\u{ad}min", "\u{ff41}dmin"] {
        server.login(name, PASSWORD).await.fails(401, "bad_credentials");
    }
    server.login("AdMin", PASSWORD).await.ok();
}

#[tokio::test]
async fn refresh_tokens_rotate_and_replay_ends_the_session() {
    let server = Server::new().await;
    let refresh = |token: String| {
        server.send(Method::POST, "/auth/refresh", "", Some(json!({ "refresh_token": token })))
    };
    let first = server.login("ADMIN", PASSWORD).await.ok();
    let token = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap().to_owned();
    let old = token(&first, "refresh_token");

    let second = refresh(old.clone()).await.ok();
    assert_ne!(old, token(&second, "refresh_token"));
    // A client that never received the reply may try again right away.
    let third = refresh(old.clone()).await.ok();
    let access = token(&third, "access_token");
    assert_eq!(server.send(Method::GET, "/auth/me", &access, None).await.ok()["username"], "admin");

    // Later, the same thing means the token was stolen.
    db::query("UPDATE sessions SET rotated_at = ?")
        .bind(now_ms() - 60_000)
        .execute(&server.inner.db.write)
        .await
        .unwrap();
    refresh(old).await.fails(401, "unauthorized");
    refresh(token(&third, "refresh_token")).await.fails(401, "unauthorized");
    server.send(Method::GET, "/auth/me", &access, None).await.fails(401, "unauthorized");
}

#[tokio::test]
async fn cookies_can_read_but_never_change_anything() {
    let server = Server::new().await;
    let login = Request::post("/api/v1/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "username": "admin", "password": PASSWORD }).to_string()))
        .unwrap();
    let reply = server.raw(login).await;
    assert!(reply.json().get("refresh_token").is_none(), "browsers get it in a cookie only");
    let cookies: Vec<&str> =
        reply.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap()).collect();
    assert_eq!(cookies.len(), 2);
    assert!(cookies.iter().all(|c| c.contains("HttpOnly") && c.contains("SameSite=Strict")));
    let jar = cookies.iter().map(|c| c.split(';').next().unwrap()).collect::<Vec<_>>().join("; ");

    let with_cookie = |method: Method, path: &str| {
        Request::builder().method(method).uri(path).header("cookie", &jar).body(Body::empty()).unwrap()
    };
    assert_eq!(server.raw(with_cookie(Method::GET, "/api/v1/auth/me")).await.status, StatusCode::OK);
    let users = server.get("/users").await.ok();
    let path = format!("/api/v1/users/{}", users[0]["id"].as_str().unwrap());
    server.raw(with_cookie(Method::DELETE, &path)).await.fails(401, "unauthorized");
}

#[tokio::test]
async fn changing_a_password_signs_out_other_devices() {
    let server = Server::new().await;
    let other = server.login("admin", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let body = json!({ "current_password": "not-the-password", "new_password": "another long one" });
    server.post("/auth/password", body).await.fails(422, "wrong_password");
    let body = json!({ "current_password": PASSWORD, "new_password": "another long one" });
    assert_eq!(server.post("/auth/password", body).await.status, StatusCode::NO_CONTENT);
    server.send(Method::GET, "/auth/me", &other, None).await.fails(401, "unauthorized");
    server.get("/auth/me").await.ok();
    server.login("admin", "another long one").await.ok();
}

#[tokio::test]
async fn permission_changes_apply_immediately() {
    let server = Server::new().await;
    let token = server.user("reader", &[], true).await;
    server.send(Method::GET, "/users", &token, None).await.fails(403, "forbidden");
    let users = server.get("/users").await.ok();
    let id = |name: &str| {
        let user = users.as_array().unwrap().iter().find(|u| u["username"] == name).unwrap();
        user["id"].as_str().unwrap().to_owned()
    };
    server.patch(&format!("/users/{}", id("reader")), json!({ "is_active": false })).await.ok();
    server.send(Method::GET, "/auth/me", &token, None).await.fails(401, "unauthorized");
    server.login("reader", PASSWORD).await.fails(401, "bad_credentials");

    let admin = id("admin");
    server.patch(&format!("/users/{admin}"), json!({ "role": "user" })).await.fails(409, "last_admin");
    server.delete(&format!("/users/{admin}")).await.fails(409, "last_admin");
    server.get("/auth/me").await.ok();
}

#[tokio::test]
async fn other_libraries_are_invisible() {
    let server = Server::new().await;
    epub(&server.media("open/a.epub"), "Open Book", "Ann");
    epub(&server.media("secret/b.epub"), "Secret Book", "Bob");
    let open = server.library("Open", "open").await;
    let secret = server.library("Secret", "secret").await;
    let found = server.works("q=secret").await;
    let hidden = found[0]["id"].as_str().unwrap().to_owned();
    let book = server.get(&format!("/works/{hidden}")).await.ok();
    let file = book["editions"][0]["files"][0]["id"].as_str().unwrap().to_owned();

    let token = server.user("reader", &[&open], true).await;
    let get = async |path: String| server.send(Method::GET, &path, &token, None).await;
    for list in ["/works", "/authors", "/narrators", "/genres", "/series", "/libraries", "/annotations"] {
        let text = get(list.into()).await.ok().to_string();
        assert!(!text.contains("Secret") && !text.contains("Bob") && !text.contains(&secret), "{text}");
    }
    assert_eq!(get(format!("/works?library={secret}")).await.ok()["total"], 0);
    assert_eq!(get("/works?q=secret".into()).await.ok()["total"], 0);
    get(format!("/works/{hidden}")).await.fails(404, "work_not_found");
    get(format!("/works/{hidden}/cover")).await.fails(404, "cover_not_found");
    get(format!("/files/{file}/content")).await.fails(404, "file_not_found");
    get(format!("/files/{file}/stream")).await.fails(404, "file_not_found");
    for part in ["narration", "audio"] {
        let path =
            format!("/editions/{}/book/{part}?path=x.mp3", book["editions"][0]["id"].as_str().unwrap());
        get(path).await.fails(404, "edition_not_found");
    }
    let edition = format!("/editions/{}/progress", book["editions"][0]["id"].as_str().unwrap());
    get(edition.clone()).await.fails(404, "edition_not_found");
    let report = Some(json!({ "position_ms": 1 }));
    server.send(Method::PUT, &edition, &token, report).await.fails(404, "edition_not_found");
    server.send(Method::DELETE, &edition, &token, None).await.fails(404, "edition_not_found");
    let libraries = get("/libraries".into()).await.ok();
    assert_eq!(libraries[0]["locations"], json!([]), "server paths are for administrators");
    server.send(Method::GET, &format!("/works/{hidden}/cover"), "", None).await.fails(401, "unauthorized");

    // Editing needs permission even in a library one can see.
    let visible = get("/works".into()).await.ok()["items"][0]["id"].as_str().unwrap().to_owned();
    let path = format!("/works/{visible}");
    let edit = server.send(Method::PATCH, &path, &token, Some(json!({ "title": "x" })));
    edit.await.fails(403, "forbidden");
}

#[tokio::test]
async fn libraries_cannot_point_anywhere() {
    let allowed = tempfile::tempdir().unwrap();
    let root = allowed.path().to_owned();
    let mut server = Server::fresh(|c| c.media_roots = vec![root]).await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.admin = session["access_token"].as_str().unwrap().to_owned();
    let create = |path: serde_json::Value| server.post("/libraries", json!({ "name": "L", "paths": [path] }));
    create(json!(server.media(""))).await.fails(422, "folder_not_allowed");
    create(json!("relative/path")).await.fails(422, "relative_path");
    create(json!(allowed.path().join("missing"))).await.fails(422, "folder_unreadable");
    create(json!(allowed.path())).await.ok();

    let open = Server::new().await;
    let body = json!({ "name": "L", "paths": [open.data()] });
    open.post("/libraries", body).await.fails(422, "folder_holds_data");
}
