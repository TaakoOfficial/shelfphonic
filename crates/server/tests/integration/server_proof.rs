//! A server showing a device that it is the one that signed it in (ADR 0047).

use aws_lc_rs::hmac;
use axum::http::Method;
use serde_json::{Value, json};

use crate::support::{PASSWORD, Server};

const NONCE: &str = "0123456789abcdef0123456789abcdef";

fn expected(key: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hmac::sign(&key, NONCE.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

async fn proof(server: &Server, session_id: &str) -> Value {
    let body = json!({ "session_id": session_id, "nonce": NONCE });
    server.send(Method::POST, "/auth/prove", "", Some(body)).await.ok()["proof"].clone()
}

#[tokio::test]
async fn a_device_can_check_that_it_is_talking_to_the_server_that_signed_it_in() {
    let server = Server::new().await;
    let grant = server.login("admin", PASSWORD).await.ok();
    let session = grant["server_proof"]["session_id"].as_str().unwrap();
    let key = grant["server_proof"]["key"].as_str().unwrap();
    assert_eq!(proof(&server, session).await, expected(key));

    // Given once, at signing in, and not again with each new token.
    let body = json!({ "refresh_token": grant["refresh_token"] });
    let renewed = server.send(Method::POST, "/auth/refresh", "", Some(body.clone())).await.ok();
    assert!(renewed.get("server_proof").is_none());

    // It outlives the sign-in, so that the refusal can be known to come from this server.
    let body = json!({ "refresh_token": renewed["refresh_token"] });
    assert_eq!(server.send(Method::POST, "/auth/logout", "", Some(body)).await.status, 204);
    assert_eq!(proof(&server, session).await, expected(key));

    // Another sign-in's key does not answer for this one, and nor does another server.
    let other = server.login("admin", PASSWORD).await.ok();
    assert_ne!(other["server_proof"]["key"], grant["server_proof"]["key"]);
    let stranger = Server::new().await;
    assert_ne!(proof(&stranger, session).await, expected(key));

    let short = json!({ "session_id": session, "nonce": "short" });
    server.send(Method::POST, "/auth/prove", "", Some(short)).await.fails(422, "invalid_challenge");
}

#[tokio::test]
async fn a_browser_is_not_given_the_key() {
    let server = Server::new().await;
    let body = json!({ "username": "admin", "password": PASSWORD });
    let answer = server.send(Method::POST, "/auth/login", "", Some(body)).await.ok();
    assert!(answer.get("server_proof").is_none());
}
