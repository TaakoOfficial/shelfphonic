//! A stand-in mail server on this machine, which keeps what it was told and can be made to
//! refuse, stall or lack TLS.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::support::Server;

#[derive(Debug, Clone)]
pub struct Mail {
    pub to: Vec<String>,
    /// Everything between DATA and the final dot.
    pub data: String,
}

impl Mail {
    pub fn headers(&self) -> &str {
        self.data.split("\r\n\r\n").next().unwrap_or_default()
    }

    /// The text with quoted-printable line folding undone.
    pub fn text(&self) -> String {
        self.data.replace("=\r\n", "").replace("=3D", "=").replace("\r\n", "\n")
    }

    /// The token of a password reset link.
    pub fn link_token(&self) -> String {
        let text = self.text();
        let after = text.split("/reset-password#").nth(1).expect("no link in the letter");
        after.split_whitespace().next().unwrap().to_owned()
    }

    /// The code of an address confirmation.
    pub fn code(&self) -> String {
        let text = self.text();
        let after = text.split("within an hour:").nth(1).expect("no code in the letter");
        after.split_whitespace().next().unwrap().to_owned()
    }

    /// The decoded attachment.
    pub fn attachment(&self) -> Vec<u8> {
        let part = self.data.split("Content-Disposition: attachment").nth(1).expect("no attachment");
        let body = part.split("\r\n\r\n").nth(1).unwrap();
        let encoded: String = body.split("\r\n--").next().unwrap().split_whitespace().collect();
        STANDARD.decode(encoded).unwrap()
    }
}

#[derive(Default)]
struct State {
    mail: Vec<Mail>,
    /// Every command line received.
    commands: Vec<String>,
    /// Answers for the ends of the next messages; accepted once they run out.
    answers: Vec<&'static str>,
    attempts: usize,
    delay: Duration,
}

#[derive(Clone, Default)]
pub struct MailServer {
    state: Arc<Mutex<State>>,
    pub port: u16,
}

impl MailServer {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self { port: listener.local_addr().unwrap().port(), ..Self::default() };
        let this = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let this = this.clone();
                tokio::spawn(async move { this.talk(stream).await });
            }
        });
        server
    }

    async fn talk(&self, stream: TcpStream) -> Option<()> {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 stand-in ready\r\n").await.ok()?;
        let mut to = Vec::new();
        while let Some(line) = lines.next_line().await.ok()? {
            self.state.lock().unwrap().commands.push(line.clone());
            let upper = line.to_ascii_uppercase();
            let reply: String = if upper.starts_with("EHLO") {
                // No STARTTLS is offered.
                "250-stand-in\r\n250-8BITMIME\r\n250 AUTH PLAIN LOGIN\r\n".into()
            } else if upper.starts_with("AUTH PLAIN") {
                "235 ok\r\n".into()
            } else if upper.starts_with("RCPT TO:") {
                let start = line.find('<')? + 1;
                to.push(line[start..line.find('>')?].to_owned());
                "250 ok\r\n".into()
            } else if upper == "DATA" {
                write.write_all(b"354 go on\r\n").await.ok()?;
                let mut data = String::new();
                while let Some(line) = lines.next_line().await.ok()? {
                    if line == "." {
                        break;
                    }
                    data.push_str(line.strip_prefix('.').unwrap_or(&line));
                    data.push_str("\r\n");
                }
                let (answer, delay) = {
                    let mut state = self.state.lock().unwrap();
                    state.attempts += 1;
                    let answer =
                        if state.answers.is_empty() { "250 queued" } else { state.answers.remove(0) };
                    if answer.starts_with('2') {
                        state.mail.push(Mail { to: std::mem::take(&mut to), data });
                    }
                    (answer, state.delay)
                };
                tokio::time::sleep(delay).await;
                format!("{answer}\r\n")
            } else if upper == "QUIT" {
                write.write_all(b"221 bye\r\n").await.ok()?;
                return Some(());
            } else {
                "250 ok\r\n".into()
            };
            write.write_all(reply.as_bytes()).await.ok()?;
        }
        Some(())
    }

    pub fn answers(&self, answers: &[&'static str]) {
        self.state.lock().unwrap().answers = answers.to_vec();
    }

    pub fn delays(&self, by: Duration) {
        self.state.lock().unwrap().delay = by;
    }

    /// How many messages were offered, whether or not they were taken.
    pub fn attempts(&self) -> usize {
        self.state.lock().unwrap().attempts
    }

    pub fn commands(&self) -> Vec<String> {
        self.state.lock().unwrap().commands.clone()
    }

    pub fn mail(&self) -> Vec<Mail> {
        self.state.lock().unwrap().mail.clone()
    }

    pub fn mail_to(&self, address: &str) -> Vec<Mail> {
        self.mail().into_iter().filter(|m| m.to.iter().any(|to| to == address)).collect()
    }

    /// Waits until this many messages have reached the address.
    pub async fn wait(&self, address: &str, count: usize) -> Vec<Mail> {
        for _ in 0..1200 {
            let found = self.mail_to(address);
            if found.len() >= count {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("expected {count} letters to {address}, got {:?}", self.mail());
    }

    /// Gives anything still on its way time to arrive, then counts.
    pub async fn settled(&self, address: &str) -> usize {
        tokio::time::sleep(Duration::from_millis(400)).await;
        self.mail_to(address).len()
    }

    pub fn settings(&self) -> Value {
        json!({ "host": "127.0.0.1", "port": self.port, "security": "none", "username": "mailer",
                "password": "smtp-secret-word", "from_address": "books@example.com",
                "from_name": "Shelfphonic", "enabled": true, "max_attachment_mb": 1 })
    }
}

/// A server that may reach the stand-in and knows its own address, with mail set up.
pub async fn with_mail() -> (Server, MailServer) {
    let server = Server::new().await;
    let server = server
        .restart(|config| {
            config.smtp_allow = vec!["127.0.0.1/32".into()];
            config.public_url = Some("https://books.example.com".into());
        })
        .await;
    let mail = MailServer::start().await;
    server.put("/email", mail.settings()).await.ok();
    (server, mail)
}
