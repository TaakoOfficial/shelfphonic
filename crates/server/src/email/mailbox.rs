//! The mailbox that bounce reports arrive in, read over IMAP. See ADR 0041.
//!
//! Nothing in it is changed: it is opened to be examined, and messages are only peeked at, so
//! that whoever else reads it sees them as unread.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures::TryStreamExt;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, crypto};
use utoipa::ToSchema;

use super::bounces;
use crate::App;
use crate::db::{self, now_ms};
use crate::error::{AppError, Result};

const SECRET_OWNER: &str = "bounce-mailbox-password";
/// How often the mailbox is looked at.
const EVERY: Duration = Duration::from_secs(5 * 60);
/// For one whole look.
const WITHIN: Duration = Duration::from_secs(2 * 60);
/// Messages read at one look; the rest wait for the next.
const AT_ONCE: usize = 200;
/// Of one message. A report says who failed and which message near its start, before any
/// attachment that came back with it.
const MOST_OF_ONE: usize = 256 * 1024;
const MAX_LINE: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum MailboxSecurity {
    /// TLS from the first byte, usually on port 993.
    Tls,
    /// No encryption. Only to networks listed in `SHELFPHONIC_SMTP_ALLOW`.
    None,
}

#[derive(FromRow)]
struct Row {
    host: String,
    port: i64,
    security: MailboxSecurity,
    username: String,
    password: Vec<u8>,
    folder: String,
    enabled: bool,
    uid_validity: Option<i64>,
    last_uid: i64,
    checked_at: Option<i64>,
    error: Option<String>,
}

/// What an administrator set up. The password is never given back.
#[derive(Debug, Serialize, ToSchema)]
pub struct BounceMailbox {
    pub host: String,
    pub port: u16,
    pub security: MailboxSecurity,
    pub username: String,
    /// Whether the stored password can still be read.
    pub has_password: bool,
    pub folder: String,
    pub enabled: bool,
    pub checked_at: Option<i64>,
    /// Why the last look failed.
    pub error: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BounceMailboxInput {
    #[schema(max_length = 253)]
    pub host: String,
    #[schema(minimum = 1, maximum = 65535)]
    pub port: u16,
    pub security: MailboxSecurity,
    #[schema(max_length = 500)]
    pub username: String,
    /// Leave out to keep the stored one, which is only done while the server, the port, the
    /// security and the user name stay as they are.
    #[serde(default)]
    pub password: Option<String>,
    /// Usually `INBOX`.
    #[schema(max_length = 500)]
    pub folder: String,
    pub enabled: bool,
}

async fn row(app: &App) -> Result<Option<Row>> {
    Ok(db::query_as("SELECT * FROM bounce_mailbox WHERE id = 1").fetch_optional(&app.db.read).await?)
}

fn password_of(app: &App, row: &Row) -> Option<String> {
    String::from_utf8(app.mail.secrets.open(&row.password, SECRET_OWNER)?).ok()
}

pub async fn settings(app: &App) -> Result<Option<BounceMailbox>> {
    Ok(row(app).await?.map(|row| BounceMailbox {
        has_password: password_of(app, &row).is_some(),
        port: u16::try_from(row.port).unwrap_or_default(),
        host: row.host,
        security: row.security,
        username: row.username,
        folder: row.folder,
        enabled: row.enabled,
        checked_at: row.checked_at,
        error: row.error,
    }))
}

fn invalid(message: &str) -> AppError {
    AppError::invalid("invalid_mailbox_settings", message)
}

pub async fn save(app: &App, input: BounceMailboxInput) -> Result<BounceMailbox> {
    let host = input.host.trim().trim_start_matches('[').trim_end_matches(']').to_owned();
    let literal = host.parse::<std::net::IpAddr>().ok();
    let name = !host.is_empty()
        && host.len() <= 253
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
    if literal.is_none() && !name {
        return Err(invalid("Enter the mail server's name or address, such as imap.example.com."));
    }
    let rules = match input.security {
        MailboxSecurity::None => app.mail.outbound.only_listed(),
        MailboxSecurity::Tls => app.mail.outbound.clone(),
    };
    if literal.is_some_and(|address| !rules.permits(address)) {
        return Err(AppError::invalid(
            "address_not_allowed",
            "Connecting there isn't allowed. A private address has to be listed in \
             SHELFPHONIC_SMTP_ALLOW, and reading without TLS only reaches listed ones.",
        ));
    }
    let (username, folder) = (input.username.trim().to_owned(), input.folder.trim().to_owned());
    let password = input.password.filter(|password| !password.is_empty());
    let typed = [Some(&username), Some(&folder), password.as_ref()];
    let bad = typed.into_iter().flatten().any(|t| t.len() > MAX_LINE || t.chars().any(char::is_control));
    if bad || username.is_empty() || folder.is_empty() || input.port == 0 {
        return Err(invalid("Enter a port, a user name and a folder, such as INBOX."));
    }
    let old = row(app).await?;
    let sealed = match password {
        Some(password) => {
            app.mail.secrets.seal(password.as_bytes(), SECRET_OWNER).map_err(AppError::internal)?
        }
        // Kept only while it would still go to the same place.
        None => old
            .as_ref()
            .filter(|old| {
                old.host.eq_ignore_ascii_case(&host)
                    && old.port == i64::from(input.port)
                    && old.security == input.security
                    && old.username == username
            })
            .map(|old| old.password.clone())
            .ok_or_else(|| invalid("Type the mailbox's password."))?,
    };
    // Another mailbox or folder numbers its messages its own way.
    let same = old.filter(|old| {
        old.host.eq_ignore_ascii_case(&host) && old.username == username && old.folder == folder
    });
    let (uid_validity, last_uid) = same.map_or((None, 0), |old| (old.uid_validity, old.last_uid));
    db::query(
        "INSERT INTO bounce_mailbox (id, host, port, security, username, password, folder, enabled,
                                     uid_validity, last_uid, checked_at, error, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, ?10)
         ON CONFLICT (id) DO UPDATE SET host = ?1, port = ?2, security = ?3, username = ?4,
             password = ?5, folder = ?6, enabled = ?7, uid_validity = ?8, last_uid = ?9,
             checked_at = NULL, error = NULL, updated_at = ?10",
    )
    .bind(&host)
    .bind(i64::from(input.port))
    .bind(input.security)
    .bind(&username)
    .bind(sealed)
    .bind(&folder)
    .bind(input.enabled)
    .bind(uid_validity)
    .bind(last_uid)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    settings(app).await?.ok_or_else(|| AppError::internal("the mailbox was not saved"))
}

pub async fn remove(app: &App) -> Result<()> {
    db::query("DELETE FROM bounce_mailbox").execute(&app.db.write).await?;
    Ok(())
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Stream for T {}

/// A connection to the server, to an address the outbound rules allow, with the certificate
/// checked.
async fn connect(app: &App, row: &Row) -> std::result::Result<Box<dyn Stream>, String> {
    let rules = match row.security {
        MailboxSecurity::None => app.mail.outbound.only_listed(),
        MailboxSecurity::Tls => app.mail.outbound.clone(),
    };
    let port = u16::try_from(row.port).unwrap_or_default();
    let found: Vec<SocketAddr> = tokio::net::lookup_host((row.host.as_str(), port))
        .await
        .map_err(|_| "The mail server's name could not be looked up.".to_owned())?
        .filter(|address| rules.permits(address.ip()))
        .collect();
    if found.is_empty() {
        return Err("Connecting to the mail server isn't allowed.".into());
    }
    let tcp = TcpStream::connect(&found[..])
        .await
        .map_err(|error| format!("The mail server could not be reached: {}.", error.kind()))?;
    if row.security == MailboxSecurity::None {
        return Ok(Box::new(tcp));
    }
    let config = ClientConfig::builder_with_provider(Arc::new(crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .and_then(BuilderVerifierExt::with_platform_verifier)
        .map_err(|error| format!("TLS can't be set up: {error}."))?
        .with_no_client_auth();
    let name = ServerName::try_from(row.host.clone())
        .map_err(|_| "That server name can't have a certificate.".to_owned())?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|error| format!("A secure connection could not be made: {error}."))?;
    Ok(Box::new(tls))
}

/// Where the last look got to.
struct Place {
    uid_validity: Option<i64>,
    last_uid: i64,
}

/// What the server said, on one line.
fn said(error: async_imap::error::Error) -> String {
    let said: String = super::message::line(&error.to_string()).chars().take(200).collect();
    format!("The mail server said: {said}")
}

/// Reads what is new, and returns how far it got and how many reports counted.
async fn read(app: &App, row: &Row) -> std::result::Result<(Place, usize), String> {
    let password = password_of(app, row).ok_or("The stored password can no longer be read.")?;
    let mut client = async_imap::Client::new(connect(app, row).await?);
    client
        .read_response()
        .await
        .map_err(|error| format!("The mail server could not be heard: {}.", error.kind()))?
        .ok_or("The mail server said nothing.")?;
    let mut session = client
        .login(&row.username, &password)
        .await
        .map_err(|(error, _)| format!("The mail server did not accept the sign-in. {}", said(error)))?;
    let mailbox = session.examine(&row.folder).await.map_err(said)?;
    let uid_validity = mailbox.uid_validity.map(i64::from);
    // A folder that was made again numbers from the start.
    let from = if uid_validity == row.uid_validity { row.last_uid } else { 0 };
    // Delivery reports say so in their Content-Type, which the server can search.
    let query = format!("UID {}:* HEADER Content-Type delivery-status", from + 1);
    let mut uids: Vec<i64> =
        session.uid_search(&query).await.map_err(said)?.into_iter().map(i64::from).collect();
    // `n:*` always includes the last message, however old.
    uids.retain(|uid| *uid > from);
    uids.sort_unstable();
    let mut place = Place { uid_validity, last_uid: from };
    let mut counted = 0;
    for uid in uids.into_iter().take(AT_ONCE) {
        let query = format!("BODY.PEEK[]<0.{MOST_OF_ONE}>");
        let fetched: Vec<_> = session
            .uid_fetch(uid.to_string(), &query)
            .await
            .map_err(said)?
            .try_collect()
            .await
            .map_err(said)?;
        for body in fetched.iter().filter_map(|fetch| fetch.body()) {
            counted += usize::from(
                bounces::take(&app.db, body).await.map_err(|_| "What was read could not be noted.")?,
            );
        }
        place.last_uid = uid;
    }
    // Everything has been read; how the goodbye goes changes nothing.
    let _ = session.logout().await;
    Ok((place, counted))
}

/// Looks at the mailbox now. Returns what went wrong, or how many reports counted.
pub async fn check(app: &App) -> Result<std::result::Result<usize, String>> {
    // One look at a time, or two would read the same messages.
    let _looking = app.mail.looking.lock().await;
    let row =
        row(app).await?.ok_or_else(|| AppError::conflict("no_bounce_mailbox", "Save the mailbox first."))?;
    let outcome = tokio::time::timeout(WITHIN, read(app, &row))
        .await
        .unwrap_or_else(|_| Err("The mail server took too long.".into()));
    let (place, error) = match &outcome {
        Ok((place, _)) => ((place.uid_validity, place.last_uid), None),
        Err(error) => ((row.uid_validity, row.last_uid), Some(error.clone())),
    };
    db::query(
        "UPDATE bounce_mailbox SET uid_validity = ?, last_uid = ?, checked_at = ?, error = ?
         WHERE id = 1",
    )
    .bind(place.0)
    .bind(place.1)
    .bind(now_ms())
    .bind(error)
    .execute(&app.db.write)
    .await?;
    Ok(outcome.map(|(_, counted)| counted))
}

/// Looks at the mailbox now and then, while it is turned on.
pub(super) async fn work(app: std::sync::Weak<App>) {
    loop {
        {
            let Some(app) = app.upgrade() else { return };
            if app.jobs.is_stopping() {
                return;
            }
            let due = row(&app).await.map(|row| row.is_some_and(|row| row.enabled));
            let looked = match due {
                Ok(true) => check(&app).await.map(|outcome| outcome.err()),
                Ok(false) => Ok(None),
                Err(error) => Err(error),
            };
            match looked {
                Ok(None) => {}
                Ok(Some(error)) => tracing::warn!(error, "cannot read the bounce mailbox"),
                Err(error) => tracing::error!(%error, "cannot look for bounces"),
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}
