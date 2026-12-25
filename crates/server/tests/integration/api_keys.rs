//! Keys for scripts: what they reach, and everything that ends them.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use shelfphonic_server::db;

use crate::support::{PASSWORD, Server};
use crate::two_factor::{code, enrol, settle};

async fn make(server: &Server, token: &str, extra: Value) -> crate::support::Reply {
    let mut body = json!({ "name": "nightly script", "current_password": PASSWORD });
    for (name, value) in extra.as_object().unwrap() {
        body[name] = value.clone();
    }
    server.send(Method::POST, "/auth/api-keys", token, Some(body)).await
}

async fn key(server: &Server, token: &str, extra: Value) -> String {
    make(server, token, extra).await.ok()["key"].as_str().unwrap().to_owned()
}

async fn get(server: &Server, key: &str, path: &str) -> crate::support::Reply {
    server.send(Method::GET, path, key, None).await
}

async fn user_id(server: &Server, name: &str) -> String {
    let users = server.get("/users").await.ok();
    let found = users.as_array().unwrap().iter().find(|u| u["username"] == name).unwrap();
    found["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_key_is_shown_once_stored_hashed_and_revocable() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let bob = server.user("bob", &[], false).await;

    make(&server, &ada, json!({ "current_password": "not it at all" })).await.fails(422, "wrong_password");
    make(&server, &ada, json!({ "name": "  " })).await.fails(422, "invalid_name");
    for days in [0, 3651] {
        make(&server, &ada, json!({ "expires_in_days": days })).await.fails(422, "invalid_expiry");
    }
    let made = make(&server, &ada, json!({ "expires_in_days": 30 })).await.ok();
    let secret = made["key"].as_str().unwrap();
    assert!(secret.starts_with("shp_") && secret.len() == 68);
    assert_eq!(made["expires_at"].as_i64().unwrap() - made["created_at"].as_i64().unwrap(), 30 * 86_400_000);
    assert_eq!(made["last_used_at"], Value::Null);

    assert_eq!(get(&server, secret, "/auth/me").await.ok()["username"], "ada");
    let listed = get(&server, &ada, "/auth/api-keys").await.ok();
    assert!(listed[0]["last_used_at"].is_i64());
    assert!(listed[0].get("key").is_none() && !listed.to_string().contains(secret));
    assert_eq!(get(&server, &bob, "/auth/api-keys").await.ok(), json!([]));

    let stored: String =
        db::query_scalar("SELECT hash FROM api_keys").fetch_one(&server.inner.db.read).await.unwrap();
    assert!(!secret.contains(&stored) && !stored.contains(&secret[4..]));

    let path = format!("/auth/api-keys/{}", made["id"].as_str().unwrap());
    server.send(Method::DELETE, &path, &bob, None).await.fails(404, "api_key_not_found");
    assert_eq!(server.send(Method::DELETE, &path, &ada, None).await.status, StatusCode::NO_CONTENT);
    get(&server, secret, "/auth/me").await.fails(401, "unauthorized");
    get(&server, "shp_0000", "/auth/me").await.fails(401, "unauthorized");

    let actions: Vec<String> =
        db::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'api_key.%' ORDER BY at, id")
            .fetch_all(&server.inner.db.read)
            .await
            .unwrap();
    assert_eq!(actions, ["api_key.created", "api_key.revoked"]);
}

#[tokio::test]
async fn a_key_does_no_more_than_its_owner_and_nothing_with_accounts() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let plain = key(&server, &ada, json!({})).await;
    get(&server, &plain, "/works").await.ok();
    get(&server, &plain, "/system").await.fails(403, "forbidden");

    let admin = key(&server, &server.admin, json!({})).await;
    get(&server, &admin, "/system").await.ok();
    let body = json!({ "title": "Emma", "author": "Jane Austen", "kind": "ebook" });
    server.send(Method::POST, "/requests", &admin, Some(body.clone())).await.ok();

    // Even an administrator's key, which may change the library.
    for (method, path) in [
        (Method::GET, "/users"),
        (Method::POST, "/users"),
        (Method::GET, "/auth/sessions"),
        (Method::POST, "/auth/password"),
        (Method::GET, "/auth/api-keys"),
        (Method::POST, "/auth/api-keys"),
        (Method::GET, "/auth/app-passwords"),
        (Method::POST, "/auth/app-passwords"),
        (Method::GET, "/auth/two-factor"),
        (Method::POST, "/auth/two-factor/setup"),
        (Method::POST, "/auth/passkeys/start"),
        (Method::PUT, "/oidc/provider"),
        (Method::DELETE, "/users/someone/two-factor"),
        (Method::POST, "/imports/audiobookshelf"),
        (Method::GET, "/webhooks"),
        (Method::POST, "/webhooks"),
    ] {
        server.send(method, path, &admin, None).await.fails(403, "api_key_not_allowed");
    }

    let reading = key(&server, &server.admin, json!({ "read_only": true })).await;
    get(&server, &reading, "/system").await.ok();
    server.send(Method::POST, "/requests", &reading, Some(body)).await.fails(403, "api_key_read_only");

    // Only the native API takes one: not the apps' routes, their addresses or a cookie.
    server.app(Method::GET, "/api/libraries", &admin, None).await.fails_plain(403);
    server.app(Method::GET, &format!("/api/items/x/cover?token={admin}"), "", None).await.fails_plain(401);
    let request = axum::http::Request::builder()
        .uri("/api/v1/auth/me")
        .header("cookie", format!("shelfphonic_access={admin}"))
        .body(axum::body::Body::empty())
        .unwrap();
    server.raw(request).await.fails(401, "unauthorized");

    // Permissions are read at each request.
    let id = user_id(&server, "ada").await;
    server.patch(&format!("/users/{id}"), json!({ "role": "admin" })).await.ok();
    get(&server, &plain, "/system").await.ok();
    server.patch(&format!("/users/{id}"), json!({ "role": "user" })).await.ok();
    get(&server, &plain, "/system").await.fails(403, "forbidden");
}

#[tokio::test]
async fn keys_end_with_expiry_passwords_disabling_and_the_account() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let id = user_id(&server, "ada").await;

    let expired = key(&server, &ada, json!({ "expires_in_days": 1 })).await;
    db::query("UPDATE api_keys SET expires_at = 1").execute(&server.inner.db.write).await.unwrap();
    get(&server, &expired, "/auth/me").await.fails(401, "unauthorized");

    let own_change = key(&server, &ada, json!({})).await;
    let change = json!({ "current_password": PASSWORD, "new_password": PASSWORD });
    let reply = server.send(Method::POST, "/auth/password", &ada, Some(change)).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    get(&server, &own_change, "/auth/me").await.fails(401, "unauthorized");

    let reset = key(&server, &ada, json!({})).await;
    server.patch(&format!("/users/{id}"), json!({ "password": PASSWORD })).await.ok();
    get(&server, &reset, "/auth/me").await.fails(401, "unauthorized");

    let ada = server.login("ada", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let off = key(&server, &ada, json!({})).await;
    server.patch(&format!("/users/{id}"), json!({ "is_active": false })).await.ok();
    server.patch(&format!("/users/{id}"), json!({ "is_active": true })).await.ok();
    get(&server, &off, "/auth/me").await.fails(401, "unauthorized");

    let ada = server.login("ada", PASSWORD).await.ok()["access_token"].as_str().unwrap().to_owned();
    let before_second_step = key(&server, &ada, json!({})).await;
    let account = enrol(&server, &ada).await;
    get(&server, &before_second_step, "/auth/me").await.fails(401, "unauthorized");
    // With a second step on, making a key asks for it.
    make(&server, &ada, json!({})).await.fails(422, "code_needed");
    settle().await;
    let with_code = key(&server, &ada, json!({ "code": code(&account.secret, 1) })).await;

    assert_eq!(server.delete(&format!("/users/{id}")).await.status, StatusCode::NO_CONTENT);
    get(&server, &with_code, "/auth/me").await.fails(401, "unauthorized");
    let left: i64 =
        db::query_scalar("SELECT COUNT(*) FROM api_keys").fetch_one(&server.inner.db.read).await.unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_key_of_an_administrator_without_a_second_step_is_held_back() {
    let server = Server::new().await;
    let admin = key(&server, &server.admin, json!({})).await;
    get(&server, &admin, "/system").await.ok();
    let server = server.restart(|config| config.require_admin_two_factor = true).await;
    get(&server, &admin, "/system").await.fails(403, "two_factor_needed");
    get(&server, &admin, "/works").await.ok();
}

#[tokio::test]
async fn removing_a_passkey_revokes_keys_that_may_have_come_from_it() {
    let server = Server::new().await;
    let ada = server.user("ada", &[], false).await;
    let made = key(&server, &ada, json!({})).await;
    let id = user_id(&server, "ada").await;
    db::query(
        "INSERT INTO passkeys (id, user_id, name, credential_id, credential, created_at)
         VALUES ('p', ?, 'Phone', ?, '{}', 1)",
    )
    .bind(&id)
    .bind(vec![1_u8])
    .execute(&server.inner.db.write)
    .await
    .unwrap();
    get(&server, &made, "/auth/me").await.ok();
    let removed = server.send(Method::DELETE, "/auth/passkeys/p", &ada, None).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    get(&server, &made, "/auth/me").await.fails(401, "unauthorized");
}
