//! Outgoing mail. See ADR 0041.
//!
//! [`Mailer::post`] writes a letter down and returns, so that whatever caused it is not
//! delayed by the mail server. Letters and books are sent by tasks of their own, so that a
//! large book does not hold up a link someone is waiting for. What is waiting is in the
//! database, so a restart loses none of it.

use crate::db;
pub mod bounces;
pub mod mailbox;
pub mod message;
pub mod notify;
pub mod smtp;
pub mod text;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use sqlx::FromRow;
use tokio::sync::{Notify, Semaphore};
use utoipa::ToSchema;

use crate::App;
use crate::auth::recovery::LINK_MINUTES;
use crate::config::Config;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use smtp::{Failure, Security, Server};
use text::Language;

const LETTERS_WAITING: i64 = 500;
pub const BOOKS_WAITING: i64 = 20;
/// How long a letter or a book may wait to be sent. It also bounds what a restored backup
/// sends again.
pub const GOOD_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a code to confirm an address works.
const CODE_GOOD_FOR_MS: i64 = 60 * 60 * 1000;
/// Letters on their way at once.
const AT_ONCE: usize = 2;
/// Waits before the second and third attempts.
pub const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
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
    /// Whose it is, so that it goes when they do.
    pub user_id: String,
}

/// What of a letter is sealed while it waits.
#[derive(Serialize, Deserialize)]
struct Sealed {
    to: String,
    subject: String,
    text: String,
}

fn letter_owner(id: &str) -> String {
    format!("letter:{id}")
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
    db: Db,
    secrets: Secrets,
    pub outbound: Outbound,
    /// Say that there is something new to send.
    letters: Arc<Notify>,
    books: Arc<Notify>,
    notices: Mutex<HashMap<String, (Instant, u32)>>,
    /// Held while the bounce mailbox is being read.
    looking: tokio::sync::Mutex<()>,
}

impl Mailer {
    pub fn new(config: &Config, db: Db) -> anyhow::Result<Self> {
        Ok(Self {
            db,
            secrets: Secrets::new(&config.secrets_key_path())?,
            outbound: Outbound::new(config.smtp_networks()?),
            letters: Arc::default(),
            books: Arc::default(),
            notices: Mutex::default(),
            looking: tokio::sync::Mutex::default(),
        })
    }

    /// Never fails and never waits for the mail server: whatever caused the letter carries on
    /// regardless. Must not be called while a write transaction is open.
    pub async fn post(&self, letter: Letter) {
        let kind = letter.kind;
        match self.keep(letter).await {
            Ok(true) => self.letters.notify_one(),
            Ok(false) => tracing::warn!(kind, "too many letters are waiting; one was dropped"),
            Err(error) => tracing::error!(kind, %error, "cannot queue a letter"),
        }
    }

    /// False if there is no room.
    async fn keep(&self, letter: Letter) -> anyhow::Result<bool> {
        let id = new_id();
        let now = now_ms();
        let good_for = match letter.kind {
            "password reset" => LINK_MINUTES * 60 * 1000,
            "address confirmation" => CODE_GOOD_FOR_MS,
            _ => GOOD_FOR_MS,
        };
        let held = Sealed { to: letter.to, subject: letter.subject, text: letter.text };
        let sealed = self.secrets.seal(&serde_json::to_vec(&held)?, &letter_owner(&id))?;
        let added = db::query(
            "INSERT INTO outgoing_letters (id, kind, sealed, created_at, expires_at, user_id)
             SELECT ?1, ?2, ?3, ?4, ?5, ?7 WHERE (SELECT COUNT(*) FROM outgoing_letters) < ?6",
        )
        .bind(&id)
        .bind(letter.kind)
        .bind(sealed)
        .bind(now)
        .bind(now + good_for)
        .bind(LETTERS_WAITING)
        .bind(&letter.user_id)
        .execute(&self.db.write)
        .await?;
        Ok(added.rows_affected() > 0)
    }

    /// Says that a sending of a book has been recorded.
    pub fn post_book(&self) {
        self.books.notify_one();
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
pub async fn test(app: &App, to: &str, language: Language) -> Result<Option<String>> {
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
    let written = language.test();
    let message = message::build(&ready.from, to, &written.subject, &written.text, None)
        .ok_or_else(|| AppError::internal("the test message could not be built"))?;
    let sent = smtp::send(&app.mail.outbound, &ready.server, &message, LETTER_WITHIN).await;
    Ok(sent.err().map(|failure| failure.detailed()))
}

/// One attempt at a letter. None if there is nothing more to try.
async fn attempt(app: &App, letter: &Sealed) -> std::result::Result<(), Failure> {
    let ready = match current(app).await {
        Ok(Some(ready)) => ready?,
        // Turned off since it was queued.
        Ok(None) => return Ok(()),
        Err(error) => return Err(Failure::Unreachable(error.to_string())),
    };
    let unknown = |error: AppError| Failure::Unreachable(error.to_string());
    // Checked when it is sent, since the address may have bounced while the letter waited.
    if bounces::blocked(&app.db, &letter.to).await.map_err(unknown)? {
        tracing::info!("a letter was not sent: its address has bounced");
        return Ok(());
    }
    let message = message::build(&ready.from, &letter.to, &letter.subject, &letter.text, None).ok_or(
        Failure::Refused { permanent: true, code: None, reply: "The message could not be built.".into() },
    )?;
    let outcome = smtp::send(&app.mail.outbound, &ready.server, &message, LETTER_WITHIN).await;
    let noted = match &outcome {
        Ok(()) => bounces::sent(&app.db, &message, &letter.to, None).await,
        Err(failure) => bounces::refused(&app.db, &letter.to, failure).await,
    };
    if let Err(error) = noted {
        tracing::warn!(%error, "cannot note how a letter went");
    }
    outcome
}

async fn discard(app: &App, id: &str) -> Result<()> {
    db::query("DELETE FROM outgoing_letters WHERE id = ?").bind(id).execute(&app.db.write).await?;
    Ok(())
}

/// One attempt at a waiting letter. How long to wait before the next, if there is to be one.
async fn step(app: &Arc<App>, id: &str) -> Result<Option<Duration>> {
    if app.jobs.is_stopping() {
        return Ok(None);
    }
    let row: Option<(String, Vec<u8>, i64, i64)> =
        db::query_as("SELECT kind, sealed, attempts, expires_at FROM outgoing_letters WHERE id = ?")
            .bind(id)
            .fetch_optional(&app.db.read)
            .await?;
    let Some((kind, sealed, attempts, expires_at)) = row else { return Ok(None) };
    let letter = app
        .mail
        .secrets
        .open(&sealed, &letter_owner(id))
        .and_then(|held| serde_json::from_slice::<Sealed>(&held).ok());
    if letter.is_none() {
        tracing::warn!(kind, "a waiting letter can't be read; secrets.key is missing or was replaced");
    }
    // All its attempts may have been used by runs that ended without saying how they went.
    let spent = attempts > RETRY_AFTER.len() as i64 || now_ms() > expires_at;
    let Some(letter) = letter.filter(|_| !spent) else {
        discard(app, id).await?;
        return Ok(None);
    };
    // Held until the outcome is written down, which a shutdown waits for.
    let _sending = app.sending.clone().read_owned().await;
    let number = attempts + 1;
    // Counted before it is made, so that one that brings the server down is not tried for ever.
    db::query("UPDATE outgoing_letters SET attempts = ? WHERE id = ?")
        .bind(number)
        .bind(id)
        .execute(&app.db.write)
        .await?;
    let Err(failure) = attempt(app, &letter).await else {
        discard(app, id).await?;
        return Ok(None);
    };
    let wait = usize::try_from(number - 1).ok().and_then(|n| RETRY_AFTER.get(n));
    if let Some(wait) = wait.filter(|_| failure.again()) {
        return Ok(Some(*wait));
    }
    tracing::warn!(kind, error = %failure.detailed(), "a letter could not be sent");
    discard(app, id).await?;
    Ok(None)
}

/// False if the letter is still waiting because this server could not deal with it.
async fn deliver(app: Weak<App>, id: &str) -> bool {
    loop {
        let next = {
            let Some(app) = app.upgrade() else { return true };
            step(&app, id).await
        };
        match next {
            Ok(Some(wait)) => tokio::time::sleep(wait).await,
            Ok(None) => return true,
            Err(error) => {
                // Left where it is, and taken up again after a while.
                tracing::warn!(%error, "cannot send a waiting letter");
                tokio::time::sleep(Duration::from_secs(60)).await;
                return false;
            }
        }
    }
}

/// Sends the waiting letters, oldest first, a few at a time.
async fn send_letters(app: Weak<App>, wake: Arc<Notify>) {
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let in_hand: Arc<Mutex<HashSet<String>>> = Arc::default();
    loop {
        let Ok(place) = places.clone().acquire_owned().await else { return };
        let oldest: sqlx::Result<Vec<String>> = {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            db::query_scalar("SELECT id FROM outgoing_letters ORDER BY created_at, id LIMIT ?")
                .bind(AT_ONCE as i64 + 1)
                .fetch_all(&app.db.read)
                .await
        };
        let next = oldest
            .inspect_err(|error| tracing::error!(%error, "cannot read the waiting letters"))
            .unwrap_or_default()
            .into_iter()
            .find(|id| in_hand.lock().unwrap_or_else(PoisonError::into_inner).insert(id.clone()));
        let Some(id) = next else {
            drop(place);
            wake.notified().await;
            continue;
        };
        let (app, in_hand, wake) = (app.clone(), in_hand.clone(), wake.clone());
        tokio::spawn(async move {
            let _place = place;
            let dealt_with = deliver(app, &id).await;
            in_hand.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
            // Or nothing would look at it again before another letter was posted.
            if !dealt_with {
                wake.notify_one();
            }
        });
    }
}

/// Sends what is waiting, beginning with what an earlier run left, until the server is gone.
pub fn start(app: &Arc<App>) {
    tokio::spawn(send_letters(Arc::downgrade(app), app.mail.letters.clone()));
    tokio::spawn(crate::ereaders::work(Arc::downgrade(app), app.mail.books.clone()));
    tokio::spawn(mailbox::work(Arc::downgrade(app)));
}
