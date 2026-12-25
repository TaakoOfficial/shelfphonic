//! Telling another address what happened.

use shelfphonic_server::db;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use serde_json::{Value, json};

use crate::support::{Server, epub};

#[derive(Default)]
struct Received {
    requests: Vec<(HeaderMap, Vec<u8>)>,
    /// Answers for the next requests; 200 once they run out.
    answers: Vec<u16>,
    delay: Duration,
}

#[derive(Clone, Default)]
struct Receiver(Arc<Mutex<Received>>);

impl Receiver {
    async fn start() -> (Self, String) {
        let receiver = Self::default();
        let router = axum::Router::new()
            .fallback(|State(this): State<Receiver>, headers: HeaderMap, body: Bytes| async move {
                let (status, delay) = {
                    let mut got = this.0.lock().unwrap();
                    got.requests.push((headers, body.to_vec()));
                    let status = if got.answers.is_empty() { 200 } else { got.answers.remove(0) };
                    (status, got.delay)
                };
                tokio::time::sleep(delay).await;
                (StatusCode::from_u16(status).unwrap(), [("location", "http://127.0.0.1:1/")])
            })
            .with_state(receiver.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/hook?token=s3cret", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (receiver, address)
    }

    fn answers(&self, answers: &[u16]) {
        self.0.lock().unwrap().answers = answers.to_vec();
    }

    fn count(&self) -> usize {
        self.0.lock().unwrap().requests.len()
    }

    async fn wait(&self, count: usize) -> Vec<Value> {
        for _ in 0..1000 {
            if self.count() >= count {
                let got = self.0.lock().unwrap();
                return got.requests.iter().map(|(_, body)| serde_json::from_slice(body).unwrap()).collect();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("expected {count} deliveries, got {}", self.count());
    }
}

async fn server() -> Server {
    let server = Server::new().await;
    server.restart(|config| config.webhook_allow = vec!["127.0.0.1/32".into()]).await
}

async fn add(server: &Server, url: &str, events: &[&str]) -> Value {
    server.post("/webhooks", json!({ "name": "Home", "url": url, "events": events })).await.ok()
}

async fn delivery(server: &Server, attempts: i64) -> Value {
    for _ in 0..1000 {
        let last = server.get("/webhooks").await.ok()[0]["last_delivery"].clone();
        if last["attempts"] == attempts {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no attempt {attempts} was recorded");
}

fn expected_signature(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, secret.as_bytes());
    let mut signed = format!("{timestamp}.").into_bytes();
    signed.extend_from_slice(body);
    let tag = aws_lc_rs::hmac::sign(&key, &signed);
    format!("sha256={}", tag.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

#[tokio::test]
async fn a_test_delivery_is_signed_and_its_result_kept() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    let made = add(&server, &address, &["books.added"]).await;
    let (id, secret) = (made["id"].as_str().unwrap(), made["secret"].as_str().unwrap().to_owned());
    assert!(secret.starts_with("whsec_"));
    // Only where it leads is shown: the rest may be a token.
    assert!(made["address"].as_str().unwrap().ends_with("/…"));
    assert!(!server.get("/webhooks").await.ok().to_string().contains("s3cret"));
    let stored: (Vec<u8>, Vec<u8>) =
        db::query_as("SELECT url, secret FROM webhooks").fetch_one(&server.inner.db.read).await.unwrap();
    for sealed in [stored.0, stored.1] {
        let text = String::from_utf8_lossy(&sealed).into_owned();
        assert!(!text.contains("s3cret") && !text.contains("whsec_"));
    }

    let tested = server.post(&format!("/webhooks/{id}/test"), json!({})).await.ok();
    assert_eq!(tested["last_delivery"]["ok"], true);
    assert_eq!(tested["last_delivery"]["status"], 200);
    assert_eq!(tested["last_delivery"]["event"], "test");
    let (headers, body) = receiver.0.lock().unwrap().requests[0].clone();
    let header = |name: &str| headers[name].to_str().unwrap().to_owned();
    assert_eq!(header("x-shelfphonic-event"), "test");
    assert_eq!(
        header("x-shelfphonic-signature"),
        expected_signature(&secret, &header("x-shelfphonic-timestamp"), &body)
    );
    let sent: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(sent["id"], header("x-shelfphonic-delivery").as_str());

    let renewed = server.post(&format!("/webhooks/{id}/secret"), json!({})).await.ok()["secret"].clone();
    assert_ne!(renewed, secret.as_str());
    server.post(&format!("/webhooks/{id}/test"), json!({})).await.ok();
    let (headers, body) = receiver.0.lock().unwrap().requests[1].clone();
    let at = headers["x-shelfphonic-timestamp"].to_str().unwrap();
    assert_eq!(
        headers["x-shelfphonic-signature"].to_str().unwrap(),
        expected_signature(renewed.as_str().unwrap(), at, &body)
    );

    // A redirect is not followed, and says so.
    receiver.answers(&[302]);
    let failed = server.post(&format!("/webhooks/{id}/test"), json!({})).await.ok();
    assert_eq!(failed["last_delivery"]["ok"], false);
    assert_eq!(failed["last_delivery"]["status"], 302);
    assert!(failed["last_delivery"]["error"].as_str().unwrap().contains("Redirects"));
}

#[tokio::test]
async fn requests_scans_and_new_books_are_told_without_saying_who() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    add(&server, &address, &["books.added", "scan.finished", "request.created", "request.answered"]).await;
    let ada = server.user("ada", &[], false).await;

    let body = json!({ "title": "Emma", "author": "Jane Austen", "kind": "ebook", "note": "for my mum" });
    let asked = server.send(Method::POST, "/requests", &ada, Some(body)).await.ok();
    let sent = receiver.wait(1).await;
    assert_eq!(sent[0]["event"], "request.created");
    assert_eq!(sent[0]["data"]["title"], "Emma");
    let text = sent[0].to_string();
    assert!(!text.contains("ada") && !text.contains("mum"), "{text}");

    let id = asked["id"].as_str().unwrap();
    server.post(&format!("/requests/{id}/decline"), json!({ "reason": "Ask ada's library" })).await.ok();
    let sent = receiver.wait(2).await;
    assert_eq!(sent[1]["event"], "request.answered");
    assert_eq!(sent[1]["data"]["state"], "declined");
    assert!(!sent[1].to_string().contains("library"));

    epub(&server.media("books/Emma/Emma.epub"), "Emma", "Jane Austen");
    let library = server.library("Books", "books").await;
    let sent = receiver.wait(4).await;
    assert_eq!(sent[2]["event"], "books.added");
    assert_eq!(sent[2]["data"]["count"], 1);
    assert_eq!(sent[2]["data"]["books"][0]["title"], "Emma");
    assert_eq!(sent[2]["data"]["library"]["id"], library.as_str());
    assert_eq!(sent[3]["event"], "scan.finished");
    assert_eq!(sent[3]["data"]["state"], "completed");
    assert_eq!(sent[3]["data"]["progress"]["added"], 1);
    assert!(!sent[3].to_string().contains(&server.media("books").to_string_lossy().replace('\\', "\\\\")));

    // Nothing new, so only the scan is told.
    server.scan(&library).await;
    assert_eq!(receiver.wait(5).await[4]["event"], "scan.finished");
}

#[tokio::test]
async fn failures_are_retried_a_few_times_and_never_delay_the_cause() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    add(&server, &address, &["request.created"]).await;
    let ask = |title: &str| {
        let body = json!({ "title": title, "author": "A", "kind": "ebook" });
        server.post("/requests", body)
    };

    receiver.answers(&[503]);
    ask("One").await.ok();
    let last = delivery(&server, 2).await;
    assert_eq!(last["ok"], true);
    let sent = receiver.wait(2).await;
    assert_eq!(sent[0], sent[1], "a retry is the same delivery");

    // A refusal that trying again won't change is tried once.
    receiver.answers(&[404]);
    ask("Two").await.ok();
    let last = delivery(&server, 1).await;
    assert_eq!((last["ok"].clone(), last["status"].clone()), (json!(false), json!(404)));

    receiver.answers(&[500, 500, 500, 500]);
    ask("Three").await.ok();
    let last = delivery(&server, 3).await;
    assert_eq!(last["ok"], false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(receiver.count(), 6);

    receiver.answers(&[]);
    receiver.0.lock().unwrap().delay = Duration::from_secs(30);
    let started = std::time::Instant::now();
    ask("Four").await.ok();
    assert!(started.elapsed() < Duration::from_secs(5));
}

async fn pending(server: &Server) -> Vec<(String, i64)> {
    db::query_as("SELECT id, attempts FROM webhook_deliveries ORDER BY created_at, id")
        .fetch_all(&server.inner.db.read)
        .await
        .unwrap()
}

async fn all_sent(server: &Server) {
    for _ in 0..1000 {
        if pending(server).await.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("deliveries are still waiting");
}

#[tokio::test]
async fn what_is_waiting_is_delivered_after_a_restart() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    add(&server, &address, &["request.created"]).await;
    receiver.answers(&[503]);
    let ask = |title: &str| {
        let body = json!({ "title": title, "author": "A", "kind": "ebook" });
        server.post("/requests", body)
    };
    ask("One").await.ok();
    ask("Two").await.ok();
    receiver.wait(1).await;
    // Stopped while the first waits to be tried again.
    server.inner.jobs.shutdown().await;
    server.inner.finish_sending().await;
    let held = pending(&server).await;
    assert_eq!(held.iter().map(|d| d.1).collect::<Vec<_>>(), [1, 0]);

    let server = server.restart(|config| config.webhook_allow = vec!["127.0.0.1/32".into()]).await;
    let sent = receiver.wait(3).await;
    all_sent(&server).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(receiver.count(), 3);
    assert_eq!(sent[0]["id"], held[0].0.as_str());
    assert_eq!(sent[1], sent[0], "the same delivery, not another");
    assert_eq!(sent[2]["id"], held[1].0.as_str());
}

#[tokio::test]
async fn a_delivery_that_is_spent_or_stale_is_dropped() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    add(&server, &address, &["request.created"]).await;
    receiver.answers(&[503]);
    for title in ["One", "Two", "Three"] {
        server.post("/requests", json!({ "title": title, "author": "A", "kind": "ebook" })).await.ok();
    }
    receiver.wait(1).await;
    server.inner.jobs.shutdown().await;
    server.inner.finish_sending().await;
    let held = pending(&server).await;
    for (change, id) in [("attempts = 3", &held[0].0), ("created_at = 0", &held[1].0)] {
        db::query(sqlx::AssertSqlSafe(format!("UPDATE webhook_deliveries SET {change} WHERE id = ?")))
            .bind(id)
            .execute(&server.inner.db.write)
            .await
            .unwrap();
    }

    let server = server.restart(|config| config.webhook_allow = vec!["127.0.0.1/32".into()]).await;
    all_sent(&server).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = receiver.wait(2).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["data"]["title"], "Three");
}

#[tokio::test]
async fn one_that_is_off_or_removed_hears_nothing() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    let made = add(&server, &address, &["request.created"]).await;
    let path = format!("/webhooks/{}", made["id"].as_str().unwrap());
    assert_eq!(server.patch(&path, json!({ "enabled": false })).await.ok()["enabled"], false);
    server.post("/requests", json!({ "title": "Emma", "author": "A", "kind": "ebook" })).await.ok();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(receiver.count(), 0);
    assert_eq!(server.delete(&path).await.status, StatusCode::NO_CONTENT);
    server.delete(&path).await.fails(404, "webhook_not_found");
    server.post(&format!("{path}/test"), json!({})).await.fails(404, "webhook_not_found");
}

#[tokio::test]
async fn addresses_are_guarded_and_only_administrators_manage_them() {
    let server = server().await;
    let ada = server.user("ada", &[], false).await;
    let body = json!({ "name": "x", "url": "https://example.com", "events": ["books.added"] });
    server.send(Method::POST, "/webhooks", &ada, Some(body)).await.fails(403, "forbidden");
    server.send(Method::GET, "/webhooks", &ada, None).await.fails(403, "forbidden");
    server.send(Method::GET, "/webhooks", "", None).await.fails(401, "unauthorized");

    for (url, code) in [
        ("http://10.0.0.1/hook", "address_not_allowed"),
        ("http://169.254.169.254/latest", "address_not_allowed"),
        ("http://[::1]/hook", "address_not_allowed"),
        ("ftp://example.com", "invalid_address"),
        ("https://me:pw@example.com", "invalid_address"),
    ] {
        let body = json!({ "name": "x", "url": url, "events": ["books.added"] });
        server.post("/webhooks", body).await.fails(422, code);
    }
    server
        .post("/webhooks", json!({ "name": "x", "url": "https://example.com", "events": [] }))
        .await
        .fails(422, "no_events");

    // A name that leads somewhere private, and plain http to the open internet, are stopped
    // when sending.
    for url in ["http://localhost:1/x", "http://93.184.216.34/x"] {
        let made = add(&server, url, &["books.added"]).await;
        let id = made["id"].as_str().unwrap();
        let strict = server.post(&format!("/webhooks/{id}/test"), json!({})).await.ok();
        assert_eq!(strict["last_delivery"]["ok"], false, "{url}");
        assert_eq!(strict["last_delivery"]["status"], Value::Null);
        server.delete(&format!("/webhooks/{id}")).await;
    }
}

#[tokio::test]
async fn a_failing_backup_is_told_once() {
    let server = server().await;
    let (receiver, address) = Receiver::start().await;
    add(&server, &address, &["backup.failed"]).await;
    let missing = server.data().join("not-mounted").to_str().unwrap().to_owned();
    let _server = server
        .restart(|config| {
            config.webhook_allow = vec!["127.0.0.1/32".into()];
            config.backup_interval_hours = 1;
            config.backup_copy_dir = Some(missing);
            config.backup_recipient = Some(age::pq::Identity::generate().to_public().to_string());
        })
        .await;
    let sent = receiver.wait(1).await;
    assert_eq!(sent[0]["event"], "backup.failed");
    assert_eq!(sent[0]["data"], json!({}));
}
