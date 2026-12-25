//! The mail server's settings, how sending goes wrong, and notifications.

use shelfphonic_server::db;
use std::time::{Duration, Instant, SystemTime};

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::email_recovery::confirm_address;
use crate::mail_server::{MailServer, with_mail};
use crate::podcasts::{Host, server_with, subscribe};
use crate::support::{PASSWORD, Server};

async fn test_mail(server: &Server) -> Value {
    server.post("/email/test", json!({ "to": "admin@example.com" })).await.ok()
}

fn changed(mail: &MailServer, change: Value) -> Value {
    let mut settings = mail.settings();
    for (key, value) in change.as_object().unwrap() {
        settings[key] = value.clone();
    }
    settings
}

#[tokio::test]
async fn only_an_administrator_sets_it_up_and_the_password_stays_hidden() {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    for (method, path, body) in [
        (Method::GET, "/email", None),
        (Method::PUT, "/email", Some(mail.settings())),
        (Method::DELETE, "/email", None),
        (Method::POST, "/email/test", Some(json!({ "to": "a@example.com" }))),
    ] {
        server.send(method, path, &ada, body).await.fails(403, "forbidden");
    }
    let made = json!({ "name": "script", "current_password": PASSWORD });
    let key = server.post("/auth/api-keys", made).await.ok()["key"].as_str().unwrap().to_owned();
    server.send(Method::GET, "/email", &key, None).await.fails(403, "api_key_not_allowed");

    let shown = server.get("/email").await.ok();
    assert_eq!(shown["settings"]["has_password"], true);
    assert_eq!(shown["public_url"], "https://books.example.com");
    assert!(!shown.to_string().contains("smtp-secret-word"));
    let sealed: Vec<u8> = db::query_scalar("SELECT password FROM email_settings")
        .fetch_one(&server.inner.db.read)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("smtp-secret"));

    // Kept while it would go to the same place, and asked for again if it would not.
    let mut unchanged = mail.settings();
    unchanged.as_object_mut().unwrap().remove("password");
    server.put("/email", unchanged.clone()).await.ok();
    for change in
        [json!({ "port": mail.port ^ 1 }), json!({ "host": "localhost" }), json!({ "username": "x" })]
    {
        let mut moved = unchanged.clone();
        for (key, value) in change.as_object().unwrap() {
            moved[key] = value.clone();
        }
        server.put("/email", moved).await.fails(422, "invalid_email_settings");
        let stored = server.get("/email").await.ok()["settings"].clone();
        assert_eq!(stored["port"], mail.port, "{change}");
        assert_eq!(stored["username"], "mailer", "{change}");
    }

    let tested = test_mail(&server).await;
    assert_eq!(tested["ok"], true, "{tested}");
    let letter = &mail.wait("admin@example.com", 1).await[0];
    assert!(letter.headers().contains("Subject: Shelfphonic test message"), "{}", letter.data);
    assert!(letter.headers().contains("books@example.com"));
    assert!(mail.commands().iter().any(|c| c.starts_with("AUTH PLAIN ")));

    server.delete("/email").await;
    assert_eq!(server.get("/email").await.ok()["settings"], Value::Null);
    server.post("/email/test", json!({ "to": "a@example.com" })).await.fails(409, "email_not_set_up");
}

#[tokio::test]
async fn private_addresses_and_plain_text_need_to_be_listed() {
    let server = Server::new().await;
    let mail = MailServer::start().await;
    // Nothing is listed: the stand-in on this machine is out of reach, by address or by name.
    server.put("/email", mail.settings()).await.fails(422, "address_not_allowed");
    server
        .put("/email", changed(&mail, json!({ "security": "starttls" })))
        .await
        .fails(422, "address_not_allowed");
    server.put("/email", changed(&mail, json!({ "host": "localhost" }))).await.ok();
    let tested = test_mail(&server).await;
    assert_eq!(tested["ok"], false);
    assert!(tested["error"].as_str().unwrap().contains("SHELFPHONIC_SMTP_ALLOW"), "{tested}");
    // Without TLS not even a public address is used unless it is listed.
    server
        .put("/email", changed(&mail, json!({ "host": "93.184.216.34" })))
        .await
        .fails(422, "address_not_allowed");
    server
        .put("/email", changed(&mail, json!({ "host": "169.254.169.254" })))
        .await
        .fails(422, "address_not_allowed");
    assert!(mail.commands().is_empty());

    for (change, code) in [
        (json!({ "host": "bad host\r\n" }), "invalid_email_settings"),
        (json!({ "host": "localhost", "from_address": "a@b.com\r\nBcc: x@y.com" }), "invalid_email_settings"),
        (json!({ "host": "localhost", "password": "a\r\nb" }), "invalid_email_settings"),
        (json!({ "host": "localhost", "port": 0 }), "invalid_email_settings"),
        (json!({ "host": "localhost", "max_attachment_mb": 101 }), "invalid_email_settings"),
    ] {
        server.put("/email", changed(&mail, change)).await.fails(422, code);
    }
    server.post("/email/test", json!({ "to": "a@b.com, c@d.com" })).await.fails(422, "invalid_email_address");
}

#[tokio::test]
async fn nothing_secret_goes_out_when_tls_cannot_be_had() {
    let (server, mail) = with_mail().await;
    for security in ["starttls", "tls"] {
        server.put("/email", changed(&mail, json!({ "security": security }))).await.ok();
        let tested = test_mail(&server).await;
        assert_eq!(tested["ok"], false, "{security}: {tested}");
    }
    let said = mail.commands();
    assert!(said.iter().all(|c| !c.starts_with("AUTH") && !c.starts_with("MAIL")), "{said:?}");
    assert!(mail.mail().is_empty());
}

#[tokio::test]
async fn a_passing_refusal_is_tried_again_and_a_final_one_is_not() {
    let (server, mail) = with_mail().await;
    mail.answers(&["550 no such user"]);
    let tested = test_mail(&server).await;
    assert!(tested["error"].as_str().unwrap().contains("550"), "{tested}");
    assert_eq!(mail.attempts(), 1);

    // A queued letter: the address confirmation.
    mail.answers(&["451 later", "451 later"]);
    let body = json!({ "address": "admin@example.com", "current_password": PASSWORD });
    server.put("/auth/email", body).await.ok();
    mail.wait("admin@example.com", 1).await;
    assert_eq!(mail.attempts(), 4);

    mail.answers(&["554 never"]);
    let body = json!({ "address": "other@example.com", "current_password": PASSWORD });
    server.put("/auth/email", body).await.ok();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(mail.attempts(), 5);
}

#[tokio::test]
async fn a_slow_mail_server_delays_nothing_that_caused_a_letter() {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    confirm_address(&server, &mail, &ada, "ada@example.com").await;
    let wanted = json!({ "request_answered": true, "new_episodes": false });
    server.send(Method::PUT, "/auth/notifications", &ada, Some(wanted)).await;
    mail.delays(Duration::from_secs(20));
    let body = json!({ "title": "Emma", "author": "Jane Austen", "kind": "ebook" });
    let asked = server.send(Method::POST, "/requests", &ada, Some(body)).await.ok();
    let started = Instant::now();
    let id = asked["id"].as_str().unwrap();
    server.post(&format!("/requests/{id}/decline"), json!({ "reason": "No copy" })).await.ok();
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[tokio::test]
async fn an_answered_request_is_told_only_to_who_asked_for_it_to_be() {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    let bob = server.user("bob", &[], false).await;
    confirm_address(&server, &mail, &ada, "ada@example.com").await;
    confirm_address(&server, &mail, &bob, "bob@example.com").await;

    let status = server.send(Method::GET, "/auth/email", &ada, None).await.ok();
    assert_eq!(status["notifications"], json!({ "request_answered": false, "new_episodes": false }));
    let ask = |token: &str, title: &str| {
        let body = json!({ "title": title, "author": "A", "kind": "ebook" });
        let (server, token) = (&server, token.to_owned());
        async move {
            let asked = server.send(Method::POST, "/requests", &token, Some(body)).await.ok();
            asked["id"].as_str().unwrap().to_owned()
        }
    };
    let decline = |id: String| {
        let server = &server;
        async move { server.post(&format!("/requests/{id}/decline"), json!({ "reason": "No copy" })).await.ok() }
    };
    // Not opted in.
    decline(ask(&ada, "One").await).await;
    let on = json!({ "request_answered": true, "new_episodes": false });
    let set = server.send(Method::PUT, "/auth/notifications", &ada, Some(on)).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT);
    decline(ask(&ada, "Two\r\nBcc: eve@example.com").await).await;
    decline(ask(&bob, "Three").await).await;

    let letters = mail.wait("ada@example.com", 2).await;
    assert_eq!(letters.len(), 2);
    let letter = &letters[1];
    assert_eq!(letter.to, ["ada@example.com"]);
    assert!(!letter.headers().lines().any(|line| line.starts_with("Bcc")), "{}", letter.data);
    assert!(letter.text().contains("was declined") && letter.text().contains("No copy"));
    assert_eq!(mail.settled("bob@example.com").await, 1, "only the confirmation");
    assert!(mail.mail_to("eve@example.com").is_empty());
}

fn feed(host: &Host, names: &[&str]) {
    let date = httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(60));
    let items: String = names
        .iter()
        .map(|name| {
            format!(
                "<item><title>Episode {name}</title><guid>{name}</guid><pubDate>{date}</pubDate>\
                 <enclosure url=\"{}\" type=\"audio/mpeg\" length=\"10\"/></item>",
                host.url(&format!("/{name}.mp3"))
            )
        })
        .collect();
    let feed = format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>The Show</title>{items}</channel></rss>"
    );
    host.put("/feed", "application/rss+xml", feed);
}

#[tokio::test]
async fn new_episodes_are_told_and_the_back_catalogue_is_not() {
    let host = Host::start().await;
    feed(&host, &["one", "two"]);
    let server = server_with(|config| {
        config.smtp_allow = vec!["127.0.0.1/32".into()];
    })
    .await;
    let mail = MailServer::start().await;
    server.put("/email", mail.settings()).await.ok();
    let ada = server.user("ada", &[], false).await;
    confirm_address(&server, &mail, &ada, "ada@example.com").await;
    let on = json!({ "request_answered": false, "new_episodes": true });
    server.send(Method::PUT, "/auth/notifications", &ada, Some(on)).await;

    let podcast = subscribe(&server, &host.url("/feed"), json!({})).await;
    assert_eq!(mail.settled("ada@example.com").await, 1, "only the confirmation");
    feed(&host, &["one", "two", "three"]);
    server.post(&format!("/podcasts/{podcast}/refresh"), json!({})).await;
    let letter = &mail.wait("ada@example.com", 2).await[1];
    assert!(letter.headers().contains("New episodes of The Show"));
    assert!(letter.text().contains("- Episode three") && !letter.text().contains("- Episode one"));
    // Nothing new, nothing sent.
    server.post(&format!("/podcasts/{podcast}/refresh"), json!({})).await;
    assert_eq!(mail.settled("ada@example.com").await, 2);
}
