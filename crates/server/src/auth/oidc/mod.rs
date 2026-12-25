//! Signing in with an OpenID Connect provider that an administrator set up. An account is
//! found only by the issuer and subject it was linked to by its own owner, never by a
//! username or an email address. See ADR 0016.

mod provider;

use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use sqlx::{FromRow, SqliteConnection};
use url::Url;
use utoipa::ToSchema;

use super::extract::ClientInfo;
use super::two_factor::{Factor, Refusal};
use super::{Auth, IssuedTokens, NO_PASSWORD, Proof, Viewer};
use crate::audit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};
pub use provider::Provider;
use provider::{Identity, Registered, Sent};

/// Where the provider sends people back. Entered at the provider as the redirect URI.
pub const CALLBACK_PATH: &str = "/api/v1/auth/oidc/callback";
const MAX_URL: usize = 500;

/// The provider as an administrator sees it. The secret is never given out.
#[derive(Serialize, FromRow, ToSchema)]
pub struct ProviderSettings {
    pub enabled: bool,
    pub issuer: String,
    pub client_id: String,
    pub has_client_secret: bool,
    /// What the button on the sign-in page calls it.
    pub label: String,
    /// Whether someone nobody has linked gets a new account.
    pub create_accounts: bool,
    pub new_accounts_all_libraries: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderInput {
    pub enabled: bool,
    pub issuer: String,
    pub client_id: String,
    /// Leave out to keep the saved one. Empty for a client without a secret.
    pub client_secret: Option<String>,
    pub label: String,
    pub create_accounts: bool,
    pub new_accounts_all_libraries: bool,
}

/// What a sign-in or a linking is waiting for while the person is at the provider.
pub struct Flow {
    purpose: Purpose,
    issuer: String,
    client_id: String,
    sent: Sent,
}

enum Purpose {
    SignIn { next: String },
    Link { user_id: String, session_id: String },
}

/// Signed in at the provider, and still to type a two-step code here.
pub struct SecondStep {
    user_id: String,
    username: String,
    issuer: String,
    subject: String,
}

/// Why coming back from the provider did not work, for the page that says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Off,
    Expired,
    Cancelled,
    Failed,
    NotLinked,
    Disabled,
    Taken,
    TooMany,
    /// The server has as many accounts as it may.
    Full,
}

impl Problem {
    pub fn code(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::NotLinked => "not_linked",
            Self::Disabled => "disabled",
            Self::Taken => "taken",
            Self::TooMany => "too_many",
            Self::Full => "full",
        }
    }
}

/// What became of the two-step code typed after the provider.
pub enum CodeAnswer {
    SignedIn {
        tokens: Box<IssuedTokens>,
    },
    /// Refused, and may be tried again with this ticket.
    Again {
        ticket: String,
        error: AppError,
    },
}

pub enum Outcome {
    SignedIn {
        tokens: Box<IssuedTokens>,
        next: String,
    },
    CodeNeeded {
        ticket: String,
        next: String,
    },
    Linked,
    /// `linking` says which page asked.
    Refused {
        problem: Problem,
        linking: bool,
    },
}

pub fn provider(allowed: Outbound) -> Provider {
    Provider::new(allowed)
}

fn owner(issuer: &str) -> String {
    format!("oidc:{issuer}")
}

fn off() -> AppError {
    AppError::conflict("provider_off", "Signing in with a provider isn't set up on this server.")
}

/// Only ever a page on this server.
fn local_path(next: Option<&str>) -> String {
    next.filter(|n| {
        n.len() <= MAX_URL
            && n.starts_with('/')
            && !n.starts_with("//")
            && !n.contains(['\\', '\r', '\n'])
            && n.chars().all(|c| c.is_ascii_graphic())
    })
    .unwrap_or("/")
    .to_owned()
}

/// A name for a new account out of what the provider says, as usernames are allowed to be.
fn name_for(identity: &Identity) -> String {
    let email_name = identity.email.as_deref().and_then(|e| e.split_once('@')).map(|(name, _)| name);
    [identity.username.as_deref(), email_name]
        .into_iter()
        .flatten()
        .map(|name| name.chars().filter(|c| !c.is_control()).take(56).collect::<String>())
        .map(|name| name.trim().to_owned())
        .find(|name| name.chars().count() >= 2)
        .unwrap_or_else(|| "member".to_owned())
}

impl Auth {
    /// The address people use, which the provider sends them back to.
    pub fn public_url(&self) -> Option<&Url> {
        self.public_url.as_ref()
    }

    /// What to enter at the provider as the redirect URI.
    pub fn redirect_uri(&self) -> Option<String> {
        self.public_url.as_ref().and_then(|url| url.join(CALLBACK_PATH).ok()).map(String::from)
    }

    pub async fn provider_settings(&self) -> Result<Option<ProviderSettings>> {
        Ok(sqlx::query_as(
            "SELECT enabled, issuer, client_id, client_secret IS NOT NULL AS has_client_secret, label,
                    create_accounts, new_accounts_all_libraries
             FROM oidc_provider WHERE id = 1",
        )
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// What the button on the sign-in page says, if the provider can be used.
    pub async fn provider_label(&self) -> Result<Option<String>> {
        if self.public_url.is_none() {
            return Ok(None);
        }
        Ok(sqlx::query_scalar("SELECT label FROM oidc_provider WHERE id = 1 AND enabled")
            .fetch_optional(&self.db.read)
            .await?)
    }

    pub async fn save_provider(
        &self,
        input: ProviderInput,
        admin: &Viewer,
        client: &ClientInfo,
    ) -> Result<()> {
        let issuer = input.issuer.trim().to_owned();
        let parsed = Url::parse(&issuer).ok().filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        });
        if parsed.is_none() || issuer.len() > MAX_URL {
            return Err(AppError::invalid(
                "invalid_issuer",
                "Type the issuer address the provider shows, such as https://id.example.com.",
            ));
        }
        let client_id = input.client_id.trim();
        if client_id.is_empty() || client_id.len() > MAX_URL {
            return Err(AppError::invalid("invalid_client_id", "Type the client ID from the provider."));
        }
        let label = input.label.trim();
        if label.is_empty() || label.chars().count() > 60 || label.chars().any(char::is_control) {
            return Err(AppError::invalid("invalid_label", "Give the button a name of up to 60 characters."));
        }
        let saved: Option<(String, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT issuer, client_secret FROM oidc_provider WHERE id = 1")
                .fetch_optional(&self.db.read)
                .await?;
        let secret = match input.client_secret.as_deref().map(str::trim) {
            Some("") => None,
            Some(secret) if secret.len() <= 4096 => {
                Some(self.secrets.seal(secret.as_bytes(), &owner(&issuer)).map_err(AppError::internal)?)
            }
            Some(_) => return Err(AppError::invalid("invalid_secret", "That client secret is too long.")),
            None => match saved {
                Some((previous, Some(secret))) if previous == issuer => Some(secret),
                Some((previous, Some(_))) if previous != issuer => {
                    return Err(AppError::invalid(
                        "secret_needed",
                        "The issuer address changed, so type the client secret again.",
                    ));
                }
                _ => None,
            },
        };
        if input.enabled {
            if self.public_url.is_none() {
                return Err(AppError::conflict(
                    "public_url_needed",
                    "Set SHELFPHONIC_PUBLIC_URL to the address people use, then restart the server. \
                     The provider sends people back there.",
                ));
            }
            self.provider.check(&issuer).await.map_err(|error| {
                AppError::invalid(
                    "provider_unreachable",
                    format!(
                        "The provider's settings couldn't be read: {error}. Check the issuer address. A \
                         provider on a private network must be listed in SHELFPHONIC_OIDC_ALLOW."
                    ),
                )
            })?;
        }
        sqlx::query(
            "INSERT INTO oidc_provider (id, enabled, issuer, client_id, client_secret, label,
                                        create_accounts, new_accounts_all_libraries)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET enabled = ?1, issuer = ?2, client_id = ?3,
                 client_secret = ?4, label = ?5, create_accounts = ?6, new_accounts_all_libraries = ?7",
        )
        .bind(input.enabled)
        .bind(&issuer)
        .bind(client_id)
        .bind(secret)
        .bind(label)
        .bind(input.create_accounts)
        .bind(input.new_accounts_all_libraries)
        .execute(&self.db.write)
        .await?;
        let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
        audit::record(&self.db, actor, "oidc.provider_saved", None, Some(client)).await;
        Ok(())
    }

    /// Forgets the provider. Links stay, unused, in case the same issuer is set up again.
    pub async fn remove_provider(&self, admin: &Viewer, client: &ClientInfo) -> Result<()> {
        sqlx::query("DELETE FROM oidc_provider").execute(&self.db.write).await?;
        let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
        audit::record(&self.db, actor, "oidc.provider_removed", None, Some(client)).await;
        Ok(())
    }

    /// The enabled provider with its secret opened.
    async fn registered(&self) -> Result<Registered> {
        let redirect = self.redirect_uri().ok_or_else(off)?;
        let row: Option<(String, String, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT issuer, client_id, client_secret FROM oidc_provider WHERE id = 1 AND enabled",
        )
        .fetch_optional(&self.db.read)
        .await?;
        let (issuer, client_id, sealed) = row.ok_or_else(off)?;
        let client_secret = match sealed {
            Some(sealed) => Some(
                self.secrets
                    .open(&sealed, &owner(&issuer))
                    .and_then(|plain| String::from_utf8(plain).ok())
                    .ok_or_else(|| {
                    tracing::error!("the provider's client secret can't be read; enter it again");
                    off()
                })?,
            ),
            None => None,
        };
        Ok(Registered { issuer, client_id, client_secret, redirect })
    }

    /// Returns the address to send the browser to, and the name it must come back with.
    async fn begin(&self, purpose: Purpose, client: &ClientInfo) -> Result<(String, String)> {
        let registered = self.registered().await?;
        let (url, sent) = self.provider.authorize(&registered).await.map_err(|error| {
            tracing::warn!(%error, "cannot reach the sign-in provider");
            AppError::upstream("provider_unreachable", "The sign-in provider can't be reached right now.")
        })?;
        let flow = Flow { purpose, issuer: registered.issuer, client_id: registered.client_id, sent };
        let ticket = self.flows.insert(client.ip, flow)?;
        Ok((url, ticket))
    }

    pub async fn begin_provider_sign_in(
        &self,
        next: Option<&str>,
        client: &ClientInfo,
    ) -> Result<(String, String)> {
        if !self.limiter.allows_client(client.ip) {
            return Err(AppError::too_many_attempts());
        }
        self.begin(Purpose::SignIn { next: local_path(next) }, client).await
    }

    /// Only the signed-in owner of an account can link it, after proving who they are again.
    pub async fn begin_provider_link(
        &self,
        viewer: &Viewer,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<(String, String)> {
        self.prove(viewer, password, code, client).await?;
        let purpose =
            Purpose::Link { user_id: viewer.user_id.clone(), session_id: viewer.session_id.clone() };
        self.begin(purpose, client).await
    }

    /// Someone is back from the provider. `ticket` comes from their cookie, the rest from
    /// the address the provider sent them to.
    pub async fn finish_provider_flow(
        &self,
        ticket: Option<&str>,
        state: Option<&str>,
        code: Option<String>,
        client: &ClientInfo,
    ) -> Result<Outcome> {
        let refused = |problem, linking| Ok(Outcome::Refused { problem, linking });
        // The cookie ties the answer to the browser that asked, so nobody can finish their
        // own sign-in in someone else's browser.
        let Some(flow) = ticket.and_then(|t| self.flows.take(t)) else {
            return refused(Problem::Expired, false);
        };
        let linking = matches!(flow.purpose, Purpose::Link { .. });
        if !state.is_some_and(|state| super::secrets_match(state, &flow.sent.state)) {
            return refused(Problem::Expired, linking);
        }
        let Some(code) = code.filter(|c| c.len() <= 4096) else {
            return refused(Problem::Cancelled, linking);
        };
        let Ok(registered) = self.registered().await else { return refused(Problem::Off, linking) };
        // The settings changed while this person was away.
        if registered.issuer != flow.issuer || registered.client_id != flow.client_id {
            return refused(Problem::Expired, linking);
        }
        let identity = match self.provider.identify(&registered, flow.sent, code).await {
            Ok(identity) => identity,
            Err(error) => {
                tracing::warn!(%error, "an answer from the sign-in provider was refused");
                self.refuse_client(client, AppError::unauthorized()).await;
                return refused(Problem::Failed, linking);
            }
        };
        match flow.purpose {
            Purpose::Link { user_id, session_id } => {
                self.link(&user_id, &session_id, &registered.issuer, &identity, client).await
            }
            Purpose::SignIn { next } => {
                self.sign_in_identity(&registered.issuer, identity, next, client).await
            }
        }
    }

    async fn link(
        &self,
        user_id: &str,
        session_id: &str,
        issuer: &str,
        identity: &Identity,
        client: &ClientInfo,
    ) -> Result<Outcome> {
        let refused = |problem| Ok(Outcome::Refused { problem, linking: true });
        // Signed out, or turned off, while at the provider.
        let Some(viewer) = self.viewer_of(session_id).await?.filter(|v| v.user_id == user_id) else {
            return refused(Problem::Expired);
        };
        let mut tx = self.db.write.begin().await?;
        let holder: Option<String> =
            sqlx::query_scalar("SELECT user_id FROM oidc_links WHERE issuer = ? AND subject = ?")
                .bind(issuer)
                .bind(&identity.subject)
                .fetch_optional(&mut *tx)
                .await?;
        if holder.is_some_and(|holder| holder != user_id) {
            return refused(Problem::Taken);
        }
        insert_link(&mut tx, user_id, issuer, identity).await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "oidc.linked", None, Some(client)).await;
        Ok(Outcome::Linked)
    }

    async fn sign_in_identity(
        &self,
        issuer: &str,
        identity: Identity,
        next: String,
        client: &ClientInfo,
    ) -> Result<Outcome> {
        #[derive(FromRow)]
        struct Account {
            id: String,
            username: String,
            is_active: bool,
            two_factor: bool,
        }
        let refused = |problem| Ok(Outcome::Refused { problem, linking: false });
        let find = "SELECT u.id, u.username,
                    EXISTS (SELECT 1 FROM usable_accounts a WHERE a.id = u.id) AS is_active,
                    EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL)
                        AS two_factor
             FROM oidc_links l JOIN users u ON u.id = l.user_id WHERE l.issuer = ? AND l.subject = ?";
        let mut account: Option<Account> =
            sqlx::query_as(find).bind(issuer).bind(&identity.subject).fetch_optional(&self.db.read).await?;
        if account.is_none() {
            match self.create_account(issuer, &identity, client).await {
                Ok(true) => {}
                Ok(false) => {
                    self.refuse_client(client, AppError::unauthorized()).await;
                    return refused(Problem::NotLinked);
                }
                Err(error) if error.code() == "user_limit" => return refused(Problem::Full),
                Err(error) => return Err(error),
            }
            account = sqlx::query_as(find)
                .bind(issuer)
                .bind(&identity.subject)
                .fetch_optional(&self.db.write)
                .await?;
        }
        let Some(account) = account else { return refused(Problem::NotLinked) };
        if !account.is_active {
            self.refuse_client(client, AppError::unauthorized()).await;
            return refused(Problem::Disabled);
        }
        if account.two_factor {
            let waiting = SecondStep {
                user_id: account.id,
                username: account.username,
                issuer: issuer.to_owned(),
                subject: identity.subject,
            };
            let ticket = self.second_steps.insert(client.ip, waiting)?;
            return Ok(Outcome::CodeNeeded { ticket, next });
        }
        self.signed_in(&account.id, &account.username, "session.provider_login", client).await;
        let proof = Proof::Provider { issuer, subject: &identity.subject, code: false };
        let tokens = self.start_session(&account.id, client, proof).await?;
        Ok(Outcome::SignedIn { tokens: Box::new(tokens), next })
    }

    /// The two-step code of an account that has one, after the provider.
    pub async fn finish_provider_code(
        &self,
        ticket: Option<&str>,
        code: &str,
        client: &ClientInfo,
    ) -> Result<CodeAnswer> {
        let expired =
            || AppError::conflict("ceremony_expired", "That took too long. Start signing in again.");
        let waiting = ticket.and_then(|t| self.second_steps.take(t)).ok_or_else(expired)?;
        if !self.limiter.allows(client.ip, &waiting.username) {
            return Err(AppError::too_many_attempts());
        }
        let error = match self.use_code(&waiting.user_id, code).await? {
            Ok(factor) => {
                if factor == Factor::RecoveryCode {
                    let actor = Some((waiting.user_id.as_str(), waiting.username.as_str()));
                    audit::record(&self.db, actor, "two_factor.recovery_used", None, Some(client)).await;
                }
                self.signed_in(&waiting.user_id, &waiting.username, "session.provider_login", client).await;
                let proof =
                    Proof::Provider { issuer: &waiting.issuer, subject: &waiting.subject, code: true };
                let tokens = self.start_session(&waiting.user_id, client, proof).await?;
                return Ok(CodeAnswer::SignedIn { tokens: Box::new(tokens) });
            }
            Err(Refusal::Wrong) => AppError::wrong_code(),
            Err(Refusal::Locked) => AppError::too_many_codes(),
            Err(Refusal::Unreadable) => AppError::unreadable_authenticator(),
        };
        audit::record(&self.db, None, "two_factor.code_failed", Some(&waiting.user_id), Some(client)).await;
        self.limiter.record_failure(client.ip, &waiting.username);
        // Kept, under a new name, for another try.
        let ticket = self.second_steps.insert(client.ip, waiting)?;
        Ok(CodeAnswer::Again { ticket, error })
    }

    /// Makes an account for someone the provider vouches for, if that is turned on. It is an
    /// ordinary account without a password, and never one that already exists.
    async fn create_account(&self, issuer: &str, identity: &Identity, client: &ClientInfo) -> Result<bool> {
        let settings = self.provider_settings().await?;
        let Some(settings) = settings.filter(|s| s.enabled && s.create_accounts) else { return Ok(false) };
        let base = name_for(identity);
        let (id, now) = (new_id(), now_ms());
        let mut tx = self.db.write.begin().await?;
        // Another tab may have made it a moment ago.
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM oidc_links WHERE issuer = ? AND subject = ?)")
                .bind(issuer)
                .bind(&identity.subject)
                .fetch_one(&mut *tx)
                .await?;
        if exists {
            return Ok(true);
        }
        let mut name = None;
        for n in 1..100 {
            let candidate = if n == 1 { base.clone() } else { format!("{base} {n}") };
            let added = sqlx::query(
                "INSERT INTO users (id, username, password_hash, role, can_download, can_edit,
                                    all_libraries, can_manage_podcasts, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'user', 1, 0, ?4, 0, ?5, ?5)
                 ON CONFLICT (username) DO NOTHING",
            )
            .bind(&id)
            .bind(&candidate)
            .bind(NO_PASSWORD)
            .bind(settings.new_accounts_all_libraries)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            if added.rows_affected() == 1 {
                name = Some(candidate);
                break;
            }
        }
        let Some(name) = name else { return Ok(false) };
        crate::instance::check_users(&mut tx).await?;
        insert_link(&mut tx, &id, issuer, identity).await?;
        tx.commit().await?;
        audit::record(&self.db, Some((&id, &name)), "user.created_by_provider", Some(&id), Some(client))
            .await;
        Ok(true)
    }

    /// The linked identity's name, for the account page. Only for the provider in use.
    pub async fn provider_link(&self, user_id: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT l.shown_as FROM oidc_links l JOIN oidc_provider p ON p.issuer = l.issuer
             WHERE l.user_id = ?",
        )
        .bind(user_id)
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// Removes the caller's own link, unless that would leave no way to sign in.
    pub async fn unlink_provider(
        &self,
        viewer: &Viewer,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<()> {
        self.prove(viewer, password, code, client).await?;
        let mut tx = self.db.write.begin().await?;
        sqlx::query("DELETE FROM oidc_links WHERE user_id = ?")
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        self.require_a_way_in(&mut tx, &viewer.user_id).await?;
        self.end_sessions_from(&mut tx, viewer, "provider").await?;
        // A key made while signed in through the provider would outlive the link.
        sqlx::query("DELETE FROM api_keys WHERE user_id = ?").bind(&viewer.user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "oidc.unlinked", None, Some(client)).await;
        Ok(())
    }
}

/// Replaces any link the account had.
async fn insert_link(
    conn: &mut SqliteConnection,
    user_id: &str,
    issuer: &str,
    identity: &Identity,
) -> Result<()> {
    let shown: String = identity
        .email
        .as_deref()
        .or(identity.username.as_deref())
        .unwrap_or(&identity.subject)
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    sqlx::query(
        "INSERT INTO oidc_links (user_id, issuer, subject, shown_as, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (user_id) DO UPDATE SET issuer = ?2, subject = ?3, shown_as = ?4, created_at = ?5",
    )
    .bind(user_id)
    .bind(issuer)
    .bind(&identity.subject)
    .bind(shown)
    .bind(now_ms())
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_here_are_returned_to() {
        for good in ["/", "/library?q=a%20b", "/book/1"] {
            assert_eq!(local_path(Some(good)), good);
        }
        for bad in ["//evil.example", "https://evil.example", "/\\evil.example", "book", "/a b", "/a\nb"] {
            assert_eq!(local_path(Some(bad)), "/", "{bad:?}");
        }
        assert_eq!(local_path(None), "/");
    }

    #[test]
    fn new_accounts_get_a_usable_name() {
        let identity = |username: Option<&str>, email: Option<&str>| Identity {
            subject: "s".into(),
            username: username.map(str::to_owned),
            email: email.map(str::to_owned),
        };
        assert_eq!(name_for(&identity(Some(" ada "), None)), "ada");
        assert_eq!(name_for(&identity(Some("x"), Some("grace@example.com"))), "grace");
        assert_eq!(name_for(&identity(None, None)), "member");
    }
}
