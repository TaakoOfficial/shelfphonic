//! Mail that doesn't arrive: what is learned about it, against stand-ins for a mail server
//! and for the mailbox that delivery reports come to.

use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use shelfphonic_server::db;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::email_recovery::confirm_address;
use crate::mail_server::{Mail, MailServer, with_mail};
use crate::support::{PASSWORD, Server};

/// A stand-in IMAP server holding what a test put in it.
#[derive(Clone, Default)]
struct Mailbox {
    /// By UID, starting at 1.
    messages: Arc<Mutex<Vec<String>>>,
    commands: Arc<Mutex<Vec<String>>>,
    port: u16,
}

impl Mailbox {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mailbox = Self { port: listener.local_addr().unwrap().port(), ..Self::default() };
        let this = mailbox.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let this = this.clone();
                tokio::spawn(async move { this.talk(stream).await });
            }
        });
        mailbox
    }

    fn put(&self, message: String) {
        self.messages.lock().unwrap().push(message);
    }

    fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    async fn talk(&self, stream: TcpStream) -> Option<()> {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"* OK stand-in ready\r\n").await.ok()?;
        while let Some(line) = lines.next_line().await.ok()? {
            let (tag, command) = line.split_once(' ')?;
            self.commands.lock().unwrap().push(command.to_owned());
            let upper = command.to_ascii_uppercase();
            let mut answer = Vec::new();
            if upper.starts_with("LOGIN ") && !command.contains("imap-secret") {
                answer.extend_from_slice(format!("{tag} NO wrong password\r\n").as_bytes());
                write.write_all(&answer).await.ok()?;
                continue;
            }
            let messages = self.messages.lock().unwrap().clone();
            if upper.starts_with("EXAMINE") {
                let text = format!("* {} EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n", messages.len());
                answer.extend_from_slice(text.as_bytes());
            } else if let Some(search) = upper.strip_prefix("UID SEARCH UID ") {
                let from: usize = search.split(':').next()?.parse().ok()?;
                // As a real one, which always counts the last message into `n:*`.
                let found: Vec<String> = (1..=messages.len())
                    .filter(|uid| *uid >= from.min(messages.len()))
                    .filter(|uid| messages[uid - 1].contains("delivery-status"))
                    .map(|uid| uid.to_string())
                    .collect();
                answer.extend_from_slice(format!("* SEARCH {}\r\n", found.join(" ")).as_bytes());
            } else if let Some(fetch) = upper.strip_prefix("UID FETCH ") {
                let uid: usize = fetch.split(' ').next()?.parse().ok()?;
                let message = &messages[uid - 1];
                let head = format!("* {uid} FETCH (UID {uid} BODY[]<0> {{{}}}\r\n", message.len());
                answer.extend_from_slice(head.as_bytes());
                answer.extend_from_slice(message.as_bytes());
                answer.extend_from_slice(b")\r\n");
            } else if upper == "LOGOUT" {
                answer.extend_from_slice(b"* BYE\r\n");
            }
            answer.extend_from_slice(format!("{tag} OK done\r\n").as_bytes());
            write.write_all(&answer).await.ok()?;
        }
        Some(())
    }

    fn settings(&self) -> Value {
        json!({ "host": "127.0.0.1", "port": self.port, "security": "none", "username": "bounces",
                "password": "imap-secret", "folder": "INBOX", "enabled": false })
    }
}

fn message_id(letter: &Mail) -> String {
    let line = letter.headers().lines().find(|l| l.to_ascii_lowercase().starts_with("message-id:"));
    line.expect("a Message-ID").split_once(':').unwrap().1.trim().to_owned()
}

/// A delivery report as a mail server writes one.
fn report(recipient: &str, status: &str, message_id: &str) -> String {
    format!(
        "From: MAILER-DAEMON@mx.example.com\r\nTo: books@example.com\r\nSubject: Undelivered\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/report; report-type=delivery-status; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain\r\n\r\nIt could not be delivered.\r\n\
         --b\r\nContent-Type: message/delivery-status\r\n\r\n\
         Reporting-MTA: dns; mx.example.com\r\n\r\n\
         Final-Recipient: rfc822; {recipient}\r\nAction: failed\r\nStatus: {status}\r\n\
         Diagnostic-Code: smtp; 550 {status} no such mailbox here\r\n\r\n\
         --b\r\nContent-Type: text/rfc822-headers\r\n\r\n\
         Message-ID: {message_id}\r\nSubject: Whatever\r\n\r\n--b--\r\n"
    )
}

async fn check(server: &Server) -> Value {
    server.post("/email/bounce-mailbox/check", json!({})).await.ok()
}

async fn bounces(server: &Server) -> Vec<Value> {
    server.get("/email/bounces").await.ok()["bounces"].as_array().unwrap().clone()
}

async fn opted_in(server: &Server, mail: &MailServer, name: &str) -> String {
    let token = server.user(name, &[], false).await;
    confirm_address(server, mail, &token, &format!("{name}@example.com")).await;
    let wanted = json!({ "request_answered": true, "new_episodes": false });
    let set = server.send(Method::PUT, "/auth/notifications", &token, Some(wanted)).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT);
    token
}

/// Asks for a book and has it declined, which sends a letter if anything is sent.
async fn declined(server: &Server, token: &str, title: &str) {
    let body = json!({ "title": title, "author": "A", "kind": "ebook" });
    let asked = server.send(Method::POST, "/requests", token, Some(body)).await.ok();
    let id = asked["id"].as_str().unwrap();
    server.post(&format!("/requests/{id}/decline"), json!({ "reason": "No copy" })).await.ok();
}

#[tokio::test]
async fn a_refusal_about_the_address_stops_mail_until_it_is_cleared() {
    let (server, mail) = with_mail().await;
    let ada = opted_in(&server, &mail, "ada").await;
    let bob = opted_in(&server, &mail, "bob").await;

    // Refused for something else than the address: nothing is noted.
    mail.answers(&["554 5.7.1 looks like spam"]);
    declined(&server, &ada, "One").await;
    assert_eq!(mail.settled("ada@example.com").await, 1);
    assert_eq!(bounces(&server).await, Vec::<Value>::new());

    mail.answers(&["550 5.1.1 no such user here"]);
    declined(&server, &ada, "Two").await;
    for _ in 0..400 {
        if !bounces(&server).await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let known = bounces(&server).await;
    assert_eq!(known[0]["address"], "ada@example.com");
    assert_eq!(
        (&known[0]["source"], &known[0]["code"], &known[0]["blocked"]),
        (&json!("refused"), &json!("5.1.1"), &json!(true))
    );
    assert!(known[0]["detail"].as_str().unwrap().contains("no such user"));

    // Nothing more goes there, while others are still written to.
    let attempts = mail.attempts();
    declined(&server, &ada, "Three").await;
    declined(&server, &bob, "Four").await;
    mail.wait("bob@example.com", 2).await;
    assert_eq!(mail.settled("ada@example.com").await, 1);
    assert_eq!(mail.attempts(), attempts + 1);

    // The person is told, without what the server said, and clears it.
    let status = server.send(Method::GET, "/auth/email", &ada, None).await.ok();
    assert_eq!(status["bounces"][0]["blocked"], true);
    assert_eq!(status["bounces"][0]["code"], "5.1.1");
    assert!(!status.to_string().contains("no such user"));
    let clear = json!({ "address": "ADA@example.com" });
    server
        .send(Method::POST, "/auth/email/bounces/clear", &bob, Some(clear.clone()))
        .await
        .fails(404, "bounce_not_found");
    for (method, path) in [(Method::GET, "/email/bounces"), (Method::POST, "/email/bounces/clear")] {
        server.send(method, path, &bob, Some(clear.clone())).await.fails(403, "forbidden");
    }
    let cleared = server.send(Method::POST, "/auth/email/bounces/clear", &ada, Some(clear.clone())).await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT);
    declined(&server, &ada, "Five").await;
    mail.wait("ada@example.com", 2).await;
    server.post("/email/bounces/clear", clear).await.fails(404, "bounce_not_found");
}

#[tokio::test]
async fn only_a_report_about_a_message_that_was_sent_counts() {
    let (server, mail) = with_mail().await;
    let inbox = Mailbox::start().await;
    let ada = opted_in(&server, &mail, "ada").await;
    server.post("/email/bounce-mailbox/check", json!({})).await.fails(409, "no_bounce_mailbox");
    let saved = server.put("/email/bounce-mailbox", inbox.settings()).await.ok();
    assert_eq!(saved["has_password"], true);
    assert!(!saved.to_string().contains("imap-secret"));
    server
        .send(Method::PUT, "/email/bounce-mailbox", &ada, Some(inbox.settings()))
        .await
        .fails(403, "forbidden");

    declined(&server, &ada, "One").await;
    let letter = mail.wait("ada@example.com", 2).await.pop().unwrap();
    let id = message_id(&letter);

    // Ordinary mail, and reports that someone made up: about a message never sent, or
    // another address than it was sent to.
    inbox.put("Subject: Hello\r\n\r\nNot a report: delivery-status\r\n".to_owned());
    inbox.put(report("ada@example.com", "5.1.1", "<made-up@example.com>"));
    inbox.put(report("eve@example.com", "5.1.1", &id));
    assert_eq!(check(&server).await, json!({ "reports": 0, "error": null }));
    assert_eq!(bounces(&server).await, Vec::<Value>::new());
    // Looked at without changing anything.
    let said = inbox.commands();
    assert!(said.iter().any(|c| c.starts_with("EXAMINE")), "{said:?}");
    assert!(said.iter().all(|c| !c.starts_with("SELECT") && !c.starts_with("UID STORE")), "{said:?}");
    assert!(said.iter().any(|c| c.contains("BODY.PEEK[]")), "{said:?}");

    // A temporary delay says nothing.
    inbox.put(report("ada@example.com", "4.2.2", &id).replace("Action: failed", "Action: delayed"));
    assert_eq!(check(&server).await["reports"], 0);

    inbox.put(report("ada@example.com", "5.1.1", &id));
    assert_eq!(check(&server).await["reports"], 1);
    let known = bounces(&server).await;
    assert_eq!((&known[0]["source"], &known[0]["blocked"]), (&json!("report"), &json!(true)));
    assert!(known[0]["detail"].as_str().unwrap().contains("no such mailbox"), "{known:?}");
    // Each message is read once.
    assert_eq!(check(&server).await["reports"], 0);
    assert_eq!(bounces(&server).await[0]["times"], 1);
    let page = server.get("/email/bounces").await.ok();
    assert!(page["mailbox"]["checked_at"].as_i64().unwrap() > 0);

    declined(&server, &ada, "Two").await;
    assert_eq!(mail.settled("ada@example.com").await, 2);

    // A refused sign-in is said so, and the password is kept only for the same place.
    let mut wrong = inbox.settings();
    wrong["password"] = "other".into();
    server.put("/email/bounce-mailbox", wrong).await.ok();
    let failed = check(&server).await;
    assert!(failed["error"].as_str().unwrap().contains("sign-in"), "{failed}");
    let mut moved = inbox.settings();
    moved.as_object_mut().unwrap().remove("password");
    server.put("/email/bounce-mailbox", moved.clone()).await.ok();
    moved["username"] = "someone-else".into();
    server.put("/email/bounce-mailbox", moved).await.fails(422, "invalid_mailbox_settings");
    server.delete("/email/bounce-mailbox").await;
    assert_eq!(server.get("/email/bounces").await.ok()["mailbox"], Value::Null);
}

#[tokio::test]
async fn a_book_that_comes_back_is_shown_as_failed_and_not_sent_there_again() {
    let (server, mail) = with_mail().await;
    let inbox = Mailbox::start().await;
    server.put("/email/bounce-mailbox", inbox.settings()).await.ok();
    crate::support::epub(&server.media("books/A/Emma.epub"), "Emma", "Austen");
    let books = server.library("Books", "books").await;
    let ada = server.user("ada", &[&books], true).await;
    let body = json!({ "name": "Reader", "address": "ada@reader.example" });
    let device = server.send(Method::POST, "/ereaders", &ada, Some(body)).await.ok();
    let work = server.works("page_size=10").await[0]["id"].as_str().unwrap().to_owned();
    let edition = server.get(&format!("/works/{work}")).await.ok()["editions"][0]["id"].clone();
    let path = format!("/ereaders/{}/send", device["id"].as_str().unwrap());
    let queued = server.send(Method::POST, &path, &ada, Some(json!({ "edition_id": edition }))).await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    let letter = mail.wait("ada@reader.example", 1).await.pop().unwrap();
    let sends = || async { server.send(Method::GET, "/ereaders/sends", &ada, None).await.ok() };
    for _ in 0..400 {
        if sends().await[0]["state"] == "accepted" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    // Too large for that mailbox: this book failed, but the address still takes mail.
    inbox.put(report("ada@reader.example", "5.2.3", &message_id(&letter)));
    assert_eq!(check(&server).await["reports"], 1);
    let listed = sends().await;
    assert_eq!(listed[0]["state"], "failed");
    assert!(listed[0]["error"].as_str().unwrap().contains("5.2.3"), "{listed}");
    assert_eq!(bounces(&server).await[0]["blocked"], false);

    server.send(Method::POST, &path, &ada, Some(json!({ "edition_id": edition }))).await;
    let letter = mail.wait("ada@reader.example", 2).await.pop().unwrap();
    for _ in 0..400 {
        if sends().await[0]["state"] == "accepted" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    inbox.put(report("ada@reader.example", "5.1.1", &message_id(&letter)));
    assert_eq!(check(&server).await["reports"], 1);
    server
        .send(Method::POST, &path, &ada, Some(json!({ "edition_id": edition })))
        .await
        .fails(409, "address_bounces");
    let status = server.send(Method::GET, "/auth/email", &ada, None).await.ok();
    assert_eq!(status["bounces"][0]["address"], "ada@reader.example");
    let stored: i64 =
        db::query_scalar("SELECT COUNT(*) FROM email_sent").fetch_one(&server.inner.db.read).await.unwrap();
    assert_eq!(stored, 0, "a message that has its report is forgotten");
}

/// The line that is only the code.
fn code_in(text: &str) -> String {
    let line = text.lines().find(|line| line.starts_with("    ")).expect("an indented code");
    line.trim().to_owned()
}

/// The text of a letter, whichever way it was encoded to carry its accents.
fn words(letter: &Mail) -> String {
    let body = letter.data.split_once("\r\n\r\n").unwrap().1;
    let headers = letter.headers().to_ascii_lowercase();
    if headers.contains("content-transfer-encoding: base64") {
        let joined: String = body.split_whitespace().collect();
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, joined).unwrap();
        return String::from_utf8(bytes).unwrap().replace("\r\n", "\n");
    }
    let joined = body.replace("=\r\n", "");
    let mut bytes = Vec::new();
    let mut rest = joined.as_bytes();
    while let Some((&first, more)) = rest.split_first() {
        let pair = more.get(..2).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match pair.filter(|_| first == b'=') {
            Some(byte) => {
                bytes.push(byte);
                rest = &more[2..];
            }
            None => {
                bytes.push(first);
                rest = more;
            }
        }
    }
    String::from_utf8(bytes).unwrap().replace("\r\n", "\n")
}

#[tokio::test]
async fn each_account_is_written_to_in_the_language_it_chose() {
    let (server, mail) = with_mail().await;
    let ada = server.user("ada", &[], false).await;
    let status = server.send(Method::GET, "/auth/email", &ada, None).await.ok();
    assert_eq!(status["language"], "en");
    let spanish = json!({ "language": "es" });
    let set = server.send(Method::PUT, "/auth/email/language", &ada, Some(spanish)).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT);
    let unknown = json!({ "language": "xx" });
    let refused = server.send(Method::PUT, "/auth/email/language", &ada, Some(unknown)).await;
    assert!(refused.status.is_client_error());
    assert_eq!(server.send(Method::GET, "/auth/email", &ada, None).await.ok()["language"], "es");

    let body = json!({ "address": "ada@example.com", "current_password": PASSWORD });
    server.send(Method::PUT, "/auth/email", &ada, Some(body)).await.ok();
    let letter = mail.wait("ada@example.com", 1).await.pop().unwrap();
    let text = words(&letter);
    assert!(text.contains("escribe este código"), "{text}");
    let code = json!({ "code": code_in(&text) });
    server.send(Method::POST, "/auth/email/confirm", &ada, Some(code)).await.ok();
    let wanted = json!({ "request_answered": true, "new_episodes": false });
    server.send(Method::PUT, "/auth/notifications", &ada, Some(wanted)).await;
    declined(&server, &ada, "Emma").await;
    let text = words(mail.wait("ada@example.com", 2).await.last().unwrap());
    assert!(text.contains("se ha rechazado") && text.contains("No copy"), "{text}");
    assert!(text.contains("cambia tus ajustes de correo en https://books.example.com"), "{text}");

    // A link to set a new password is in that language too.
    let asked = server.send(Method::POST, "/auth/recovery", "", Some(json!({ "identifier": "ada" }))).await;
    assert_eq!(asked.status, StatusCode::ACCEPTED);
    let text = words(mail.wait("ada@example.com", 3).await.last().unwrap());
    assert!(text.contains("abre este enlace") && text.contains("/reset-password#"), "{text}");

    // The test message is in the administrator's own.
    server.put("/auth/email/language", json!({ "language": "de" })).await;
    server.post("/email/test", json!({ "to": "admin@example.com" })).await.ok();
    let text = words(mail.wait("admin@example.com", 1).await.last().unwrap());
    assert!(text.contains("Der E-Mail-Versand funktioniert"), "{text}");
}
