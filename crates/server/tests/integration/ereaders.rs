//! Sending books to e-readers by email.

use shelfphonic_server::db;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::mail_server::{MailServer, with_mail};
use crate::restrictions::epub_rated;
use crate::support::{Server, epub};

async fn device(server: &Server, token: &str, address: &str) -> Reply {
    let body = json!({ "name": "My reader", "address": address });
    server.send(Method::POST, "/ereaders", token, Some(body)).await
}

async fn send(server: &Server, token: &str, device: &str, edition: &str) -> Reply {
    let body = json!({ "edition_id": edition });
    server.send(Method::POST, &format!("/ereaders/{device}/send"), token, Some(body)).await
}

async fn edition(server: &Server, title: &str) -> String {
    let works = server.works("page_size=100").await;
    let id = works.iter().find(|w| w["title"] == title).unwrap()["id"].as_str().unwrap().to_owned();
    let work = server.get(&format!("/works/{id}")).await.ok();
    work["editions"][0]["id"].as_str().unwrap().to_owned()
}

async fn finished(server: &Server, token: &str, id: &Value) -> Value {
    for _ in 0..1200 {
        let sends = server.send(Method::GET, "/ereaders/sends", token, None).await.ok();
        let found = sends.as_array().unwrap().iter().find(|s| &s["id"] == id).unwrap().clone();
        if found["state"] == "accepted" || found["state"] == "failed" {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the sending never finished");
}

use crate::support::Reply;

async fn library() -> (Server, MailServer, String, String) {
    let (server, mail) = with_mail().await;
    epub_rated(&server.media("books/A/Child.epub"), "Child", "A", Some("6-8"));
    epub_rated(&server.media("books/B/Adult.epub"), "Adult", "B", Some("18+"));
    let books = server.library("Books", "books").await;
    epub(&server.media("other/C/Elsewhere.epub"), "Elsewhere", "C");
    server.library("Other", "other").await;
    let ada = server.user("ada", &[&books], true).await;
    let made = device(&server, &ada, "ada@reader.example").await.ok();
    (server, mail, ada, made["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn a_book_arrives_whole_and_is_called_accepted() {
    let (server, mail, ada, device) = library().await;
    let listed = server.send(Method::GET, "/ereaders", &ada, None).await.ok();
    assert_eq!(listed["available"], true);
    assert_eq!(listed["max_bytes"], 1024 * 1024);
    let child = edition(&server, "Child").await;
    let queued = send(&server, &ada, &device, &child).await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    let queued = queued.json();
    assert_eq!(queued["state"], "queued");
    let done = finished(&server, &ada, &queued["id"]).await;
    assert_eq!(done["state"], "accepted", "{done}");
    let letter = &mail.wait("ada@reader.example", 1).await[0];
    assert_eq!(letter.attachment(), std::fs::read(server.media("books/A/Child.epub")).unwrap());
    assert!(letter.data.contains("filename=\"Child.epub\""), "{}", letter.data);
    assert!(letter.data.contains("application/epub+zip"));
}

#[tokio::test]
async fn only_what_the_person_may_download_is_sent_to_their_own_devices() {
    let (server, mail, ada, mine) = library().await;
    let bob = server.user("bob", &[], true).await;
    let child = edition(&server, "Child").await;
    let elsewhere = edition(&server, "Elsewhere").await;
    send(&server, &ada, &mine, &elsewhere).await.fails(404, "edition_not_found");
    send(&server, &bob, &mine, &child).await.fails(404, "device_not_found");
    server
        .send(Method::DELETE, &format!("/ereaders/{mine}"), &bob, None)
        .await
        .fails(404, "device_not_found");
    assert_eq!(server.send(Method::GET, "/ereaders/sends", &bob, None).await.ok(), json!([]));

    let users = server.get("/users").await.ok();
    let id = users.as_array().unwrap().iter().find(|u| u["username"] == "ada").unwrap()["id"].clone();
    let account = format!("/users/{}", id.as_str().unwrap());
    let adult = edition(&server, "Adult").await;
    server.patch(&account, json!({ "max_age_rating": 12 })).await.ok();
    send(&server, &ada, &mine, &adult).await.fails(404, "edition_not_found");
    server.patch(&account, json!({ "can_download": false })).await.ok();
    send(&server, &ada, &mine, &child).await.fails(403, "forbidden");
    device(&server, &ada, "second@reader.example").await.fails(403, "forbidden");
    assert_eq!(server.send(Method::GET, "/ereaders", &ada, None).await.ok()["available"], false);
    assert!(mail.mail().is_empty());
}

#[tokio::test]
async fn permission_taken_away_while_it_waits_stops_it() {
    let (server, mail, ada, device) = library().await;
    let child = edition(&server, "Child").await;
    mail.answers(&["451 later"]);
    let queued = send(&server, &ada, &device, &child).await.json();
    for _ in 0..200 {
        if mail.attempts() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    db::query("UPDATE users SET can_download = FALSE WHERE username = 'ada'")
        .execute(&server.inner.db.write)
        .await
        .unwrap();
    let done = finished(&server, &ada, &queued["id"]).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert!(mail.mail().is_empty());
}

#[tokio::test]
async fn removing_the_device_stops_what_is_waiting_for_it() {
    let (server, mail, ada, mine) = library().await;
    let child = edition(&server, "Child").await;
    mail.answers(&["451 later"]);
    let queued = send(&server, &ada, &mine, &child).await.json();
    for _ in 0..200 {
        if mail.attempts() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let removed = server.send(Method::DELETE, &format!("/ereaders/{mine}"), &ada, None).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let done = finished(&server, &ada, &queued["id"]).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert!(mail.mail().is_empty());
}

#[tokio::test]
async fn refusals_sizes_formats_and_addresses() {
    let (server, mail, ada, mine) = library().await;
    let child = edition(&server, "Child").await;
    for bad in ["not-an-address", "a@b.com\r\nBcc: c@d.com", "a@b.com,c@d.com"] {
        device(&server, &ada, bad).await.fails(422, "invalid_email_address");
    }
    device(&server, &ada, "ada@reader.example").await.fails(409, "device_exists");
    for n in 0..4 {
        device(&server, &ada, &format!("d{n}@reader.example")).await.ok();
    }
    device(&server, &ada, "d9@reader.example").await.fails(409, "too_many_devices");

    mail.answers(&["552 private words from the server"]);
    let queued = send(&server, &ada, &mine, &child).await.json();
    let done = finished(&server, &ada, &queued["id"]).await;
    assert_eq!(done["state"], "failed");
    let why = done["error"].as_str().unwrap();
    assert!(why.contains("552") && !why.contains("private words"), "{why}");

    // Larger than the limit of one megabyte.
    std::fs::File::options()
        .write(true)
        .open(server.media("books/A/Child.epub"))
        .unwrap()
        .set_len(2 * 1024 * 1024)
        .unwrap();
    send(&server, &ada, &mine, &child).await.fails(422, "book_too_large");
}

#[tokio::test]
async fn only_so_many_in_an_hour_and_a_restart_forgets_none() {
    let (server, mail, ada, mine) = library().await;
    let child = edition(&server, "Child").await;
    mail.delays(Duration::from_secs(60));
    // Only three may wait at once, so each three are marked done to get to the hourly limit.
    for n in 1..=10 {
        assert_eq!(send(&server, &ada, &mine, &child).await.status, StatusCode::ACCEPTED);
        if n % 3 == 0 {
            send(&server, &ada, &mine, &child).await.fails(429, "too_many_sendings");
            db::query("UPDATE ereader_sends SET state = 'accepted'")
                .execute(&server.inner.db.write)
                .await
                .unwrap();
        }
    }
    send(&server, &ada, &mine, &child).await.fails(429, "too_many_sendings");

    let server = server.restart(|config| config.smtp_allow = vec!["127.0.0.1/32".into()]).await;
    let sends = server.send(Method::GET, "/ereaders/sends", &ada, None).await.ok();
    let all = sends.as_array().unwrap();
    assert_eq!(all.len(), 10);
    // The nine marked done above. The one that was still waiting waits still, or is on its way.
    assert_eq!(all.iter().filter(|s| s["state"] == "accepted").count(), 9, "{sends}");
    assert_eq!(all.iter().filter(|s| s["state"] == "failed").count(), 0, "{sends}");
}

#[tokio::test]
async fn a_restart_keeps_the_queue_and_sends_nothing_twice_by_itself() {
    let (server, mail, ada, mine) = library().await;
    let child = edition(&server, "Child").await;
    mail.delays(Duration::from_secs(60));
    let first = send(&server, &ada, &mine, &child).await.json();
    for _ in 0..1200 {
        if mail.attempts() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // The mail server has the whole of the first and has not answered; the second waits.
    let second = send(&server, &ada, &mine, &child).await.json();
    mail.delays(Duration::ZERO);

    let server = server.restart(|config| config.smtp_allow = vec!["127.0.0.1/32".into()]).await;
    assert_eq!(finished(&server, &ada, &second["id"]).await["state"], "accepted");
    let first = finished(&server, &ada, &first["id"]).await;
    assert_eq!(first["state"], "failed", "{first}");
    assert!(first["error"].as_str().unwrap().contains("may or may not have arrived"), "{first}");
    assert_eq!(mail.attempts(), 2);
}
