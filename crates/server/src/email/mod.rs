//! Outgoing mail. See ADR 0041.
//!
//! [`Mailer::post`] and [`Mailer::post_book`] never wait: they put work on a bounded queue,
//! so that whatever caused a message is not delayed by the mail server. Letters and books
//! have queues of their own, so that a large book does not hold up a link someone is waiting
//! for. Nothing queued survives a restart.

use crate::db;
pub mod message;
pub mod notify;
pub mod smtp;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use sqlx::FromRow;
use tokio::sync::{Semaphore, mpsc};
use utoipa::ToSchema;

use crate::App;
use crate::config::Config;
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use smtp::{Failure, Security, Server};

const LETTERS_WAITING: usize = 500;
const BOOKS_WAITING: usize = 20;
/// Letters on their way at once.
const AT_ONCE: usize = 2;
/// Waits before the second and third attempts.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
/// For the whole of one letter, and of one book.
const LETTER_WITHIN: Duration = Duration::from_secs(30);
pub const BOOK_WITHIN: Duration = Duration::from_secs(5 * 60);
const MAX_HOST: usize = 253;
const MAX_LOGIN: usize = 500;
/// Notifications one account gets in a day, whatever happens.
const NOTICES_A_DAY: u32 = 20;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const SECRET_OWNER: &str = "smtp-password";

/// A short message of text.
pub struct Letter {
    /// For the log, which names no one.
    pub kind: &'static str,
    pub to: String,
    pub subject: String,
    pub text: String,
}

#[derive(FromRow)]
struct Row {
    host: String,
    port: i64,
    security: Security,
    username: Option<String>,
    password: Option<Vec<u8>>,
    from_address: String,
    from_name: String,
    enabled: bool,
    max_attachment_mb: i64,
}

/// What an administrator set up. The password is never given back.
#[derive(Debug, Serialize, ToSchema)]
pub struct MailSettings {
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: Option<String>,
    /// Whether a password is stored and can still be read.
    pub has_password: bool,
    pub from_address: String,
    pub from_name: String,
    pub enabled: bool,
    /// The largest book that is sent, in megabytes.
    pub max_attachment_mb: i64,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MailSettingsInput {
    #[schema(max_length = 253)]
    pub host: String,
    #[schema(minimum = 1, maximum = 65535)]
    pub port: u16,
    pub security: Security,
    /// Leave out or empty for a server that asks for no sign-in.
    #[serde(default)]
    pub username: Option<String>,
    /// Leave out to keep the stored one, which is only done while the server, the port, the
    /// security and the user name stay as they are.
    #[serde(default)]
    pub password: Option<String>,
    pub from_address: String,
    #[schema(max_length = 100)]
    pub from_name: String,
    pub enabled: bool,
    #[schema(minimum = 1, maximum = 100)]
    pub max_attachment_mb: i64,
}

/// What one delivery needs, read at the time.
pub struct Ready {
    pub server: Server,
    pub from: message::Sender,
    pub max_attachment: u64,
}

pub struct Mailer {
    secrets: Secrets,
    pub outbound: Outbound,
    letters: mpsc::Sender<Letter>,
    books: mpsc::Sender<String>,
    /// Taken by the tasks that send.
    receivers: Mutex<Option<(mpsc::Receiver<Letter>, mpsc::Receiver<String>)>>,
    notices: Mutex<HashMap<String, (Instant, u32)>>,
}

impl Mailer {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let (letters, waiting_letters) = mpsc::channel(LETTERS_WAITING);
        let (books, waiting_books) = mpsc::channel(BOOKS_WAITING);
        Ok(Self {
            secrets: Secrets::new(&config.secrets_key_path())?,
            outbound: Outbound::new(config.smtp_networks()?),
            letters,
            books,
            receivers: Mutex::new(Some((waiting_letters, waiting_books))),
            notices: Mutex::default(),
        })
    }

    /// Never waits and never fails: whatever caused the letter carries on regardless.
    pub fn post(&self, letter: Letter) {
        let kind = letter.kind;
        if self.letters.try_send(letter).is_err() {
            tracing::warn!(kind, "too many letters are waiting; one was dropped");
        }
    }

    /// Queues the sending recorded under this id. False if there is no room.
    pub fn post_book(&self, send_id: &str) -> bool {
        self.books.try_send(send_id.to_owned()).is_ok()
    }

    /// Counts one more notification for an account and says whether it is within the day's
    /// allowance.
    fn allows_notice(&self, user_id: &str) -> bool {
        let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = notices.entry(user_id.to_owned()).or_insert((Instant::now(), 0));
        if entry.0.elapsed() >= DAY {
            *entry = (Instant::now(), 0);
        }
        entry.1 = entry.1.saturating_add(1);
        entry.1 <= NOTICES_A_DAY
    }
}

async fn row(app: &App) -> Result<Option<Row>> {
    Ok(db::query_as("SELECT * FROM email_settings WHERE id = 1").fetch_optional(&app.db.read).await?)
}

fn password_of(app: &App, sealed: Option<&[u8]>) -> Option<String> {
    String::from_utf8(app.mail.secrets.open(sealed?, SECRET_OWNER)?).ok()
}

pub async fn settings(app: &App) -> Result<Option<MailSettings>> {
    Ok(row(app).await?.map(|row| MailSettings {
        has_password: password_of(app, row.password.as_deref()).is_some(),
        host: row.host,
        port: u16::try_from(row.port).unwrap_or_default(),
        security: row.security,
        username: row.username,
        from_address: row.from_address,
        from_name: row.from_name,
        enabled: row.enabled,
        max_attachment_mb: row.max_attachment_mb,
    }))
}

/// Whether mail is set up and turned on.
pub async fn on(app: &App) -> Result<bool> {
    Ok(row(app).await?.is_some_and(|row| row.enabled))
}

/// The address people use, for links in mail. Never taken from a request.
pub fn public_address(app: &App) -> Option<String> {
    app.config.public_address().map(|url| url.to_string().trim_end_matches('/').to_owned())
}

fn ready(app: &App, row: Row) -> std::result::Result<Ready, Failure> {
    let login = match row.username {
        Some(username) => {
            let password = password_of(app, row.password.as_deref()).ok_or_else(|| {
                Failure::Login("The stored password can no longer be read. Enter it again.".into())
            })?;
            Some((username, password))
        }
        None => None,
    };
    let address = message::parse_address(&row.from_address)
        .ok_or_else(|| Failure::Login("The sender's address is not usable.".into()))?;
    Ok(Ready {
        server: Server {
            host: row.host,
            port: u16::try_from(row.port).unwrap_or_default(),
            security: row.security,
            login,
        },
        from: message::Sender { address, name: row.from_name },
        max_attachment: u64::try_from(row.max_attachment_mb).unwrap_or_default() * 1024 * 1024,
    })
}

/// The settings to send with. None while mail is off; an error if they can't be used.
pub async fn current(app: &App) -> Result<Option<std::result::Result<Ready, Failure>>> {
    Ok(row(app).await?.filter(|row| row.enabled).map(|row| ready(app, row)))
}

fn invalid(message: &str) -> AppError {
    AppError::invalid("invalid_email_settings", message)
}

fn check_host(app: &App, host: &str, security: Security) -> Result<String> {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    let literal = host.parse::<std::net::IpAddr>().ok();
    let name = !host.is_empty()
        && host.len() <= MAX_HOST
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
    if literal.is_none() && !name {
        return Err(invalid("Enter the mail server's name or address, such as smtp.example.com."));
    }
    // A name is judged when connecting, by what it leads to then.
    let rules =
        if security == Security::None { app.mail.outbound.only_listed() } else { app.mail.outbound.clone() };
    if literal.is_some_and(|address| !rules.permits(address)) {
        return Err(AppError::invalid(
            "address_not_allowed",
            "Connecting there isn't allowed. A private address has to be listed in \
             SHELFPHONIC_SMTP_ALLOW, and sending without TLS only reaches listed ones.",
        ));
    }
    Ok(host.to_owned())
}

pub async fn save(app: &App, input: MailSettingsInput) -> Result<MailSettings> {
    let host = check_host(app, &input.host, input.security)?;
    if input.port == 0 {
        return Err(invalid("A port is from 1 to 65535."));
    }
    let from = message::parse_address(&input.from_address)
        .ok_or_else(|| invalid("Enter the address mail comes from, such as books@example.com."))?;
    let from_name = message::line(&input.from_name);
    if from_name.chars().count() > 100 {
        return Err(invalid("Keep the sender's name to 100 characters."));
    }
    if !(1..=100).contains(&input.max_attachment_mb) {
        return Err(invalid("The largest book is from 1 to 100 megabytes."));
    }
    let username = input.username.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
    let password = input.password.filter(|password| !password.is_empty());
    for text in [&username, &password].into_iter().flatten() {
        if text.len() > MAX_LOGIN || text.chars().any(char::is_control) {
            return Err(invalid(
                "The user name or password is too long or has characters that can't be used.",
            ));
        }
    }
    let sealed = match (&username, password) {
        (None, _) => None,
        (Some(_), Some(password)) => {
            Some(app.mail.secrets.seal(password.as_bytes(), SECRET_OWNER).map_err(AppError::internal)?)
        }
        (Some(name), None) => {
            // Kept only while it would still go to the same place, so that changing the server
            // can't be used to have the password sent somewhere else.
            let kept = row(app)
                .await?
                .filter(|old| {
                    old.host.eq_ignore_ascii_case(&host)
                        && old.port == i64::from(input.port)
                        && old.security == input.security
                        && old.username.as_deref() == Some(name.as_str())
                })
                .and_then(|old| old.password);
            Some(kept.ok_or_else(|| invalid("Type the mail server's password."))?)
        }
    };
    db::query(
        "INSERT INTO email_settings (id, host, port, security, username, password, from_address,
                                     from_name, enabled, max_attachment_mb, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (id) DO UPDATE SET host = ?1, port = ?2, security = ?3, username = ?4,
             password = ?5, from_address = ?6, from_name = ?7, enabled = ?8,
             max_attachment_mb = ?9, updated_at = ?10",
    )
    .bind(&host)
    .bind(i64::from(input.port))
    .bind(input.security)
    .bind(&username)
    .bind(sealed)
    .bind(from.to_string())
    .bind(from_name)
    .bind(input.enabled)
    .bind(input.max_attachment_mb)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    settings(app).await?.ok_or_else(|| AppError::internal("the mail settings were not saved"))
}

pub async fn remove(app: &App) -> Result<()> {
    db::query("DELETE FROM email_settings").execute(&app.db.write).await?;
    Ok(())
}

/// Sends a message now, once, and says how it went. Works while mail is turned off too.
pub async fn test(app: &App, to: &str) -> Result<Option<String>> {
    if message::parse_address(to).is_none() {
        return Err(AppError::invalid(
            "invalid_email_address",
            "Enter one address, such as you@example.com.",
        ));
    }
    let row = row(app)
        .await?
        .ok_or_else(|| AppError::conflict("email_not_set_up", "Save the mail server's settings first."))?;
    let ready = match ready(app, row) {
        Ok(ready) => ready,
        Err(failure) => return Ok(Some(failure.detailed())),
    };
    let text = "This is a test from your Shelfphonic server. Outgoing mail works.\n";
    let message = message::build(&ready.from, to, "Shelfphonic test message", text, None)
        .ok_or_else(|| AppError::internal("the test message could not be built"))?;
    let sent = smtp::send(&app.mail.outbound, &ready.server, &message, LETTER_WITHIN).await;
    Ok(sent.err().map(|failure| failure.detailed()))
}

/// One attempt at a letter. None if there is nothing more to try.
async fn attempt(app: &App, letter: &Letter) -> std::result::Result<(), Failure> {
    let ready = match current(app).await {
        Ok(Some(ready)) => ready?,
        // Turned off since it was queued.
        Ok(None) => return Ok(()),
        Err(error) => return Err(Failure::Unreachable(error.to_string())),
    };
    let message = message::build(&ready.from, &letter.to, &letter.subject, &letter.text, None).ok_or(
        Failure::Refused { permanent: true, code: None, reply: "The message could not be built.".into() },
    )?;
    smtp::send(&app.mail.outbound, &ready.server, &message, LETTER_WITHIN).await
}

/// Runs `once` until it succeeds, can't be helped by trying again, or has run three times.
pub async fn with_retries<F, Fut>(mut once: F) -> std::result::Result<(), Failure>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<(), Failure>>,
{
    let mut waits = RETRY_AFTER.iter();
    loop {
        let failure = match once().await {
            Ok(()) => return Ok(()),
            Err(failure) => failure,
        };
        match waits.next() {
            Some(wait) if failure.again() => tokio::time::sleep(*wait).await,
            _ => return Err(failure),
        }
    }
}

async fn deliver(app: Weak<App>, letter: Letter) {
    let sent = with_retries(|| async {
        match app.upgrade() {
            Some(app) if !app.jobs.is_stopping() => attempt(&app, &letter).await,
            _ => Ok(()),
        }
    })
    .await;
    if let Err(failure) = sent {
        tracing::warn!(kind = letter.kind, error = %failure.detailed(), "a letter could not be sent");
    }
}

/// Sends what is queued, until the server is gone.
pub fn start(app: &Arc<App>) {
    let Some((mut letters, mut books)) =
        app.mail.receivers.lock().unwrap_or_else(PoisonError::into_inner).take()
    else {
        return;
    };
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        let places = Arc::new(Semaphore::new(AT_ONCE));
        while let Some(letter) = letters.recv().await {
            let Ok(place) = places.clone().acquire_owned().await else { return };
            let app = weak.clone();
            tokio::spawn(async move {
                let _place = place;
                deliver(app, letter).await;
            });
        }
    });
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        while let Some(send_id) = books.recv().await {
            crate::ereaders::deliver(&weak, &send_id).await;
        }
    });
}
