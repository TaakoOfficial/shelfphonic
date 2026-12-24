//! The Prometheus endpoint: off unless configured, closed without its token, and saying
//! nothing about anyone.

use axum::http::{Method, StatusCode};

use crate::support::{PASSWORD, Server};

const TOKEN: &str = "a-long-random-metrics-token";

#[tokio::test]
async fn there_is_none_unless_a_token_is_set() {
    let server = Server::new().await;
    for token in ["", TOKEN, &server.admin] {
        let reply = server.app(Method::GET, "/metrics", token, None).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn it_answers_only_its_token_and_names_nobody() {
    let server = Server::fresh(|config| config.metrics_token = Some(TOKEN.into())).await;
    let body = serde_json::json!({ "username": "quillfeather", "password": PASSWORD });
    let session = server.send(Method::POST, "/setup", "", Some(body)).await.ok();
    server.login("quillfeather", "wrong password here").await.fails(401, "bad_credentials");
    server.app(Method::GET, "/api/v1/works/some-secret-id", "", None).await.fails(401, "unauthorized");

    // An administrator's sign-in is not the metrics token.
    for token in ["", "wrong-token-wrong-token", session["access_token"].as_str().unwrap()] {
        let reply = server.app(Method::GET, "/metrics", token, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{token}");
        assert!(reply.bytes.is_empty());
    }

    let reply = server.app(Method::GET, "/metrics", TOKEN, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.headers["content-type"].to_str().unwrap().starts_with("text/plain; version=0.0.4"));
    let text = String::from_utf8(reply.bytes).unwrap();
    for line in [
        "shelfphonic_accounts 1",
        "shelfphonic_libraries 0",
        "shelfphonic_sign_ins_total{result=\"refused\"} 1",
        "shelfphonic_http_requests_total{method=\"POST\",status=\"4xx\"} 1",
        "shelfphonic_scans{state=\"running\"} 0",
        "shelfphonic_conversions 0",
        "shelfphonic_backup_interval_seconds 0",
        "shelfphonic_backup_last_success_timestamp_seconds 0",
        "shelfphonic_backup_failures_total 0",
    ] {
        assert!(text.lines().any(|l| l == line), "no line {line} in:\n{text}");
    }
    for private in ["quillfeather", "some-secret-id", "/api/", "127.0.0.1", TOKEN] {
        assert!(!text.contains(private), "{private} in:\n{text}");
    }
    // Every line is a comment or a name and a number.
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let value = line.rsplit_once(' ').map(|(_, v)| v.parse::<f64>());
        assert!(matches!(value, Some(Ok(_))), "{line}");
    }
}
