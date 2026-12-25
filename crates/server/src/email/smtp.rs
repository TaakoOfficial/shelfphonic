//! One delivery to the mail server, and what became of it.
//!
//! The server's name is resolved here and only the addresses the outbound rules allow are
//! connected to. A certificate is always checked, and nothing falls back to plain text.

use std::net::SocketAddr;
use std::time::Duration;

use lettre::Message;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use utoipa::ToSchema;

const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// Of what a server says, kept for an administrator to read.
const MAX_REPLY: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Security {
    /// TLS from the first byte, usually on port 465.
    Tls,
    /// A plain connection that must turn into TLS before anything else, usually on port 587.
    Starttls,
    /// No encryption. Only to networks listed in `SHELFPHONIC_SMTP_ALLOW`.
    None,
}

pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// User name and password.
    pub login: Option<(String, String)>,
}

#[derive(Debug)]
pub enum Failure {
    NotAllowed,
    Unreachable(String),
    Slow,
    NoTls(String),
    Login(String),
    /// The server said no, for now or for good.
    Refused {
        permanent: bool,
        code: Option<String>,
        reply: String,
    },
}

impl Failure {
    /// Whether trying again might help.
    pub fn again(&self) -> bool {
        matches!(self, Self::Unreachable(_) | Self::Slow | Self::Refused { permanent: false, .. })
    }

    /// For anyone: says nothing about the server or what it answered.
    pub fn brief(&self) -> String {
        match self {
            Self::NotAllowed => "Connecting to the mail server isn't allowed.".into(),
            Self::Unreachable(_) => "The mail server could not be reached.".into(),
            Self::Slow => "The mail server took too long.".into(),
            Self::NoTls(_) => "A secure connection to the mail server could not be made.".into(),
            Self::Login(_) => "The mail server did not accept its sign-in.".into(),
            Self::Refused { permanent, code, .. } => {
                let code = code.as_deref().map(|code| format!(" ({code})")).unwrap_or_default();
                let later = if *permanent { "" } else { " for now" };
                format!("The mail server refused it{later}{code}.")
            }
        }
    }

    /// For an administrator, who has to put it right.
    pub fn detailed(&self) -> String {
        let brief = self.brief();
        match self {
            Self::NotAllowed => format!(
                "{brief} A private address has to be listed in SHELFPHONIC_SMTP_ALLOW, and sending \
                 without TLS only reaches listed ones."
            ),
            Self::Slow => brief,
            Self::Unreachable(more) | Self::NoTls(more) | Self::Login(more) => format!("{brief} {more}"),
            Self::Refused { reply, .. } => format!("{brief} It said: {reply}"),
        }
    }
}

/// One line of printable text, however much the other side sent.
fn shortened(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_REPLY).collect()
}

fn failed(error: &lettre::transport::smtp::Error) -> Failure {
    // The cause, such as a certificate that did not check out.
    let mut said = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(next) = cause {
        said = format!("{said}: {next}");
        cause = next.source();
    }
    let said = shortened(&said);
    if error.is_permanent() || error.is_transient() {
        Failure::Refused {
            permanent: error.is_permanent(),
            code: error.status().map(|code| code.to_string()),
            reply: said,
        }
    } else if error.is_tls() || said.contains("certificate") {
        Failure::NoTls(said)
    } else {
        Failure::Unreachable(said)
    }
}

async fn addresses(outbound: &Outbound, server: &Server) -> Result<Vec<SocketAddr>, Failure> {
    let listed;
    let rules = if server.security == Security::None {
        listed = outbound.only_listed();
        &listed
    } else {
        outbound
    };
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host, server.port))
        .await
        .map_err(|e| Failure::Unreachable(shortened(&e.to_string())))?
        .collect();
    let allowed: Vec<SocketAddr> = found.into_iter().filter(|a| rules.permits(a.ip())).collect();
    if allowed.is_empty() { Err(Failure::NotAllowed) } else { Ok(allowed) }
}

async fn exchange(outbound: &Outbound, server: &Server, message: &Message) -> Result<(), Failure> {
    let addresses = addresses(outbound, server).await?;
    let host = server.host.trim_start_matches('[').trim_end_matches(']');
    // Names this computer as nothing in particular.
    let hello = ClientId::default();
    let tls = match server.security {
        Security::None => None,
        _ => Some(TlsParameters::new(host.to_owned()).map_err(|e| failed(&e))?),
    };
    let implicit = tls.clone().filter(|_| server.security == Security::Tls);
    let mut connection =
        AsyncSmtpConnection::connect_tokio1(&addresses[..], Some(CONNECT_WITHIN), &hello, implicit, None)
            .await
            .map_err(|e| failed(&e))?;
    if let (Security::Starttls, Some(tls)) = (server.security, tls) {
        if !connection.can_starttls() {
            connection.abort().await;
            return Err(Failure::NoTls("The server doesn't offer STARTTLS.".into()));
        }
        connection.starttls(tls, &hello).await.map_err(|e| match failed(&e) {
            Failure::Unreachable(said) => Failure::NoTls(said),
            other => other,
        })?;
    }
    if let Some((username, password)) = &server.login {
        let credentials = Credentials::new(username.clone(), password.clone());
        if let Err(error) = connection.auth(&[Mechanism::Plain, Mechanism::Login], &credentials).await {
            connection.abort().await;
            return Err(match failed(&error) {
                Failure::Refused { permanent: true, reply, .. } => Failure::Login(reply),
                Failure::Unreachable(said) => Failure::Login(said),
                other => other,
            });
        }
    }
    let sent = connection.send(message.envelope(), &message.formatted()).await.map_err(|e| failed(&e));
    if sent.is_ok() {
        // The message has been taken; how the goodbye goes changes nothing.
        let _ = connection.quit().await;
    }
    sent.map(drop)
}

/// Sends once, within `time` for the whole exchange. Success means the mail server accepted
/// the message, which is all that can be known.
pub async fn send(
    outbound: &Outbound,
    server: &Server,
    message: &Message,
    time: Duration,
) -> Result<(), Failure> {
    tokio::time::timeout(time, exchange(outbound, server, message)).await.map_err(|_| Failure::Slow)?
}
