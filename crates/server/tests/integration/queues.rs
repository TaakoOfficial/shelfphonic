//! That what is waiting to be sent is still sent after a restart, once. See ADR 0041; the
//! webhook side of it is in `webhooks`.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::json;
use shelfphonic_server::db;

use crate::mail_server::{MailServer, with_mail};
use crate::support::{PASSWORD, Server};

async fn restart(server: Server) -> Server {
    server
        .restart(|config| {
            config.smtp_allow = vec!["127.0.0.1/32".into()];
            config.public_url = Some("https://books.example.com".into());
        })
        .await
}

/// Gives an address, which queues the letter with its code.
async fn give_address(server: &Server, token: &str, address: &str) {
    let body = json!({ "address": address, "current_password": PASSWORD });
    assert_eq!(server.send(Method::PUT, "/auth/email", token, Some(body)).await.status, StatusCode::OK);
}

async fn until(what: impl Fn() -> bool) {
    for _ in 0..1200 {
        if what() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("it never happened");
}

async fn waiting(server: &Server) -> Vec<(String, Vec<u8>, i64)> {
    db::query_as("SELECT id, sealed, attempts FROM outgoing_letters ORDER BY created_at, id")
        .fetch_all(&server.inner.db.read)
        .await
        .unwrap()
}

async fn emptied(server: &Server) {
    for _ in 0..1200 {
        if waiting(server).await.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("letters are still waiting");
}

fn delivered(mail: &MailServer) -> usize {
    mail.mail().len()
}

#[tokio::test]
async fn a_waiting_letter_is_sent_after_a_restart_and_only_once() {
    let (server, mail) = with_mail().await;
    mail.answers(&["451 later"]);
    give_address(&server, &server.admin, "admin@example.com").await;
    until(|| mail.attempts() == 1).await;

    // Neither who it is for nor what it says can be read from the database.
    let held = waiting(&server).await;
    assert_eq!((held.len(), held[0].2), (1, 1));
    let sealed = String::from_utf8_lossy(&held[0].1);
    assert!(!sealed.contains("admin@example.com") && !sealed.contains("within an hour"), "{sealed}");

    let server = restart(server).await;
    let letter = mail.wait("admin@example.com", 1).await.remove(0);
    emptied(&server).await;
    assert_eq!(mail.settled("admin@example.com").await, 1);
    assert_eq!(mail.attempts(), 2);
    server.post("/auth/email/confirm", json!({ "code": letter.code() })).await.ok();
}

#[tokio::test]
async fn letters_that_are_spent_expired_or_unreadable_are_dropped() {
    let (server, mail) = with_mail().await;
    mail.answers(&["451 later"; 4]);
    let names = ["spent", "old", "broken", "good"];
    for name in names {
        let token = server.user(name, &[], false).await;
        give_address(&server, &token, &format!("{name}@example.com")).await;
    }
    until(|| mail.attempts() >= 2).await;
    server.inner.jobs.shutdown().await;
    server.inner.finish_sending().await;

    let held = waiting(&server).await;
    assert_eq!(held.len(), 4);
    let run = async |change: &str, id: &str| {
        db::query(sqlx::AssertSqlSafe(format!("UPDATE outgoing_letters SET {change} WHERE id = ?")))
            .bind(id)
            .execute(&server.inner.db.write)
            .await
            .unwrap();
    };
    run("attempts = 3", &held[0].0).await;
    run("expires_at = 0", &held[1].0).await;
    // Any other bytes: they no longer open.
    db::query("UPDATE outgoing_letters SET sealed = ? WHERE id = ?")
        .bind(vec![0u8; 40])
        .bind(&held[2].0)
        .execute(&server.inner.db.write)
        .await
        .unwrap();
    mail.answers(&[]);

    let server = restart(server).await;
    emptied(&server).await;
    mail.wait("good@example.com", 1).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(delivered(&mail), 1, "{:?}", mail.mail());
}
