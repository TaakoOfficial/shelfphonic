//! Accounts, sessions and tokens. The only module that reads password hashes.

use crate::db;
use crate::db::Conn;
use aws_lc_rs::hmac;
pub mod api_keys;
pub mod app_passwords;
mod ceremonies;
pub mod extract;
mod limiter;
pub mod oidc;
pub mod passkeys;
mod password;
pub mod recovery;
mod totp;
pub mod two_factor;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use sqlx::FromRow;
use subtle::ConstantTimeEq;
use url::Url;
use utoipa::ToSchema;
use webauthn_rs::Webauthn;

use crate::audit;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use ceremonies::Pending;
use extract::ClientInfo;
pub(crate) use limiter::Limiter;
use password::Passwords;
pub use password::{NO_PASSWORD, imported as imported_password};
use two_factor::{Factor, Refusal};

pub const ACCESS_TOKEN_SECS: i64 = 15 * 60;
pub const SESSION_SECS: i64 = 30 * 24 * 60 * 60;
/// How new a sign-in must be to stand in for the password of an account without one.
const RECENT_MS: i64 = 10 * 60 * 1000;
/// How long a replaced refresh token keeps working, for clients that lost the reply.
const ROTATION_GRACE_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

/// The caller of a request, with permissions as they are right now.
#[derive(Debug, Clone, FromRow)]
pub struct Viewer {
    pub user_id: String,
    pub username: String,
    pub role: Role,
    pub session_id: String,
    /// When the account was made.
    pub created_at: i64,
    can_download: bool,
    can_edit: bool,
    all_libraries: bool,
    can_manage_podcasts: bool,
    can_add_books: bool,
    /// How many things may play at once. None is no limit.
    max_streams: Option<i64>,
    /// The highest age rating they may see. None is no limit.
    max_age_rating: Option<i64>,
    /// Whether, with such a limit, they see books that have no rating.
    allow_unrated: bool,
    last_used_at: i64,
    rotated_at: i64,
    rotation_seen: bool,
    /// An administrator who may not administer yet, for want of a second factor. Until then
    /// they read what they were granted and change nothing others share.
    pub held_back: bool,
}

impl Viewer {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin && !self.held_back
    }

    /// The role that applies now.
    pub fn acting_as(&self) -> Role {
        if self.held_back { Role::User } else { self.role }
    }
    pub fn can_download(&self) -> bool {
        self.is_admin() || self.can_download
    }
    pub fn can_edit(&self) -> bool {
        !self.held_back && (self.is_admin() || self.can_edit)
    }
    /// Subscribe to podcasts and download their episodes.
    pub fn can_manage_podcasts(&self) -> bool {
        !self.held_back && (self.is_admin() || self.can_manage_podcasts)
    }
    /// Add books to libraries from the sources an administrator turned on.
    pub fn can_add_books(&self) -> bool {
        !self.held_back && (self.is_admin() || self.can_add_books)
    }
    pub fn sees_all_libraries(&self) -> bool {
        self.is_admin() || self.all_libraries
    }
    /// The highest age rating they may see, and whether unrated books are among what they
    /// see. None is no limit: administrators have none.
    pub fn rating_limit(&self) -> Option<(i64, bool)> {
        (!self.is_admin()).then_some(self.max_age_rating?).map(|most| (most, self.allow_unrated))
    }
    /// Whether no book is kept from them.
    pub fn sees_every_book(&self) -> bool {
        self.sees_all_libraries() && self.rating_limit().is_none()
    }
    pub fn max_streams(&self) -> Option<i64> {
        self.max_streams
    }
}

#[derive(Serialize, Deserialize)]
struct Claims {
    /// User id.
    sub: String,
    /// Session id.
    sid: String,
    iat: i64,
    exp: i64,
}

/// The ways in besides a password that can be taken away from an account.
#[derive(Debug, Clone, Copy)]
pub enum SignInMethod {
    Passkeys,
    Provider,
}

pub struct IssuedTokens {
    pub user_id: String,
    pub session_id: String,
    pub access: String,
    pub refresh: String,
}

pub struct Auth {
    db: Db,
    encoding: EncodingKey,
    decoding: DecodingKey,
    server_proof: hmac::Key,
    validation: Validation,
    passwords: Passwords,
    limiter: Limiter,
    /// Failed sign-ins with app passwords.
    app_limiter: Limiter,
    /// Encrypts what two-step sign-in shares with authenticator apps, and the provider's
    /// client secret.
    secrets: Secrets,
    /// Whether an administrator needs a second factor to administer.
    admins_need_two_factor: bool,
    /// The address people use, where passkeys and the provider need one.
    public_url: Option<Url>,
    webauthn: Option<Webauthn>,
    provider: oidc::Provider,
    registrations: Pending<passkeys::Registration>,
    sign_ins: Pending<passkeys::SignIn>,
    flows: Pending<oidc::Flow>,
    second_steps: Pending<oidc::SecondStep>,
    /// Since the server started, for metrics.
    signed_in: AtomicU64,
    refused: AtomicU64,
}

/// An account as sign-in needs it.
#[derive(FromRow)]
struct Candidate {
    id: String,
    username: String,
    password_hash: String,
    is_active: bool,
    two_factor: bool,
}

/// What was checked before a session is started. Checking takes a while, and no session
/// may come of it if it stopped being enough meanwhile.
#[derive(Clone, Copy)]
enum Proof<'a> {
    /// Making the first account.
    Setup,
    /// The password hash that was checked, and whether a two-step code was too.
    Password {
        hash: &'a str,
        code: bool,
    },
    Passkey(&'a str),
    Provider {
        issuer: &'a str,
        subject: &'a str,
        code: bool,
    },
}

fn hex(tag: hmac::Tag) -> String {
    tag.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(AppError::internal)?;
    Ok(blake3::Hash::from(bytes).to_hex().to_string())
}

/// Tokens are already high-entropy, so a fast hash is enough.
fn token_hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

pub fn secrets_match(a: &str, b: &str) -> bool {
    token_hash(a).as_bytes().ct_eq(token_hash(b).as_bytes()).into()
}

impl Auth {
    pub fn new(db: Db, key_path: &Path, secrets_key_path: &Path) -> anyhow::Result<Self> {
        let key = load_or_create_key(key_path)?;
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 5;
        Ok(Self {
            db,
            encoding: EncodingKey::from_secret(&key)?,
            decoding: DecodingKey::from_secret(&key)?,
            server_proof: hmac::Key::new(hmac::HMAC_SHA256, &key),
            validation,
            passwords: Passwords::new()?,
            limiter: Limiter::default(),
            app_limiter: Limiter::default(),
            secrets: Secrets::new(secrets_key_path)?,
            admins_need_two_factor: false,
            public_url: None,
            webauthn: None,
            provider: oidc::provider(Outbound::default()),
            registrations: Pending::default(),
            sign_ins: Pending::default(),
            flows: Pending::default(),
            second_steps: Pending::default(),
            signed_in: AtomicU64::new(0),
            refused: AtomicU64::new(0),
        })
    }

    /// Turns on passkeys and provider sign-in where the public address allows them.
    /// `allowed` is where the provider may be reached.
    pub fn serving(mut self, public_url: Option<Url>, allowed: Outbound) -> Self {
        self.webauthn = public_url.as_ref().and_then(passkeys::relying_party);
        self.public_url = public_url;
        self.provider = oidc::provider(allowed);
        self
    }

    pub async fn hash_password(&self, password: &str) -> Result<String> {
        password::check_policy(password)?;
        self.passwords.hash(password).await
    }

    pub async fn needs_setup(&self) -> Result<bool> {
        Ok(!db::query_scalar::<bool>("SELECT EXISTS (SELECT 1 FROM users)").fetch_one(&self.db.read).await?)
    }

    /// Creates the first administrator. Only one caller can ever succeed.
    pub async fn setup(&self, username: &str, password: &str, client: &ClientInfo) -> Result<IssuedTokens> {
        let closed = || AppError::conflict("already_set_up", "This server is already set up.");
        if !self.needs_setup().await? {
            return Err(closed());
        }
        let username = check_username(username)?;
        let hash = self.hash_password(password).await?;
        let (id, now) = (new_id(), now_ms());
        let created = db::query(
            "INSERT INTO users (id, username, password_hash, role, can_edit, created_at, updated_at)
             SELECT ?1, ?2, ?3, 'admin', TRUE, ?4, ?4 WHERE NOT EXISTS (SELECT 1 FROM users)",
        )
        .bind(&id)
        .bind(username)
        .bind(hash)
        .bind(now)
        .execute(&self.db.write)
        .await?;
        if created.rows_affected() == 0 {
            return Err(closed());
        }
        audit::record(&self.db, Some((&id, username)), "server.setup", None, Some(client)).await;
        self.start_session(&id, client, Proof::Setup).await
    }

    /// Signs in with a password, and a code where the account asks for one.
    pub async fn login(
        &self,
        username: &str,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<IssuedTokens> {
        let username = username.trim();
        let account = self.candidate(username, client).await?;
        let matches = self.matches(account.as_ref(), password).await?;
        let Some(account) = account.filter(|a| matches && a.is_active) else {
            return Err(self.refuse(username, client, AppError::bad_credentials()).await);
        };
        let code = code.map(str::trim).filter(|code| !code.is_empty());
        if account.two_factor && code.is_none() {
            return Err(AppError::code_required(
                "Type the code from your authenticator app, or a recovery code.",
            ));
        }
        self.finish_login(username, password, account, code, client).await
    }

    /// For apps that only ask for a username and a password: where the account has two-step
    /// sign-in, the six digits are typed directly after the password.
    pub async fn login_from_app(
        &self,
        username: &str,
        typed: &str,
        client: &ClientInfo,
    ) -> Result<IssuedTokens> {
        let username = username.trim();
        let account = self.candidate(username, client).await?;
        let split = typed
            .len()
            .checked_sub(totp::DIGITS)
            .and_then(|at| typed.split_at_checked(at))
            .filter(|(before, code)| !before.is_empty() && code.bytes().all(|b| b.is_ascii_digit()));
        // Checked whatever the account is like, so that the time taken says nothing about it.
        let whole = self.matches(account.as_ref(), typed).await?;
        let before = match split {
            Some((password, _)) => self.matches(account.as_ref(), password).await?,
            None => false,
        };
        let account = account.filter(|a| a.is_active);
        match (account, split) {
            (Some(account), Some((password, code))) if account.two_factor && before => {
                self.finish_login(username, password, account, Some(code), client).await
            }
            (Some(account), _) if account.two_factor && whole => Err(AppError::code_required(
                "This account uses two-step sign-in. Type your password and, directly after it, \
                 the 6-digit code from your authenticator app.",
            )),
            (Some(account), _) if !account.two_factor && whole => {
                self.finish_login(username, typed, account, None, client).await
            }
            _ => Err(self.refuse(username, client, AppError::bad_credentials()).await),
        }
    }

    async fn candidate(&self, username: &str, client: &ClientInfo) -> Result<Option<Candidate>> {
        if !self.limiter.allows(client.ip, username) {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return Err(AppError::too_many_attempts());
        }
        let found: Option<Candidate> = db::query_as(
            "SELECT id, username, password_hash,
                    EXISTS (SELECT 1 FROM usable_accounts a WHERE a.id = users.id) AS is_active,
                    EXISTS (SELECT 1 FROM totp WHERE user_id = users.id AND confirmed_at IS NOT NULL)
                        AS two_factor
             FROM users WHERE username = ?",
        )
        .bind(username)
        .fetch_optional(&self.db.read)
        .await?;
        // PostgreSQL also matches names holding invisible or look-alike characters. Failed
        // tries are counted by the name typed, so only the name itself may reach an account.
        Ok(found.filter(|found| same_name(&found.username, username)))
    }

    /// Unknown accounts cost the same work, so timing does not reveal which exist.
    async fn matches(&self, account: Option<&Candidate>, password: &str) -> Result<bool> {
        self.passwords.verify(password, account.map(|a| a.password_hash.clone())).await
    }

    async fn refuse(&self, username: &str, client: &ClientInfo, error: AppError) -> AppError {
        self.refused.fetch_add(1, Ordering::Relaxed);
        self.limiter.record_failure(client.ip, username);
        audit::record(&self.db, None, "session.login_failed", None, Some(client)).await;
        error
    }

    async fn finish_login(
        &self,
        username: &str,
        password: &str,
        account: Candidate,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<IssuedTokens> {
        let actor = Some((account.id.as_str(), username));
        if account.two_factor {
            let error = match self.use_code(&account.id, code.unwrap_or_default()).await? {
                Ok(factor) => {
                    if factor == Factor::RecoveryCode {
                        audit::record(&self.db, actor, "two_factor.recovery_used", None, Some(client)).await;
                    }
                    None
                }
                Err(Refusal::Wrong) => Some(AppError::wrong_code()),
                Err(Refusal::Locked) => Some(AppError::too_many_codes()),
                Err(Refusal::Unreadable) => Some(AppError::unreadable_authenticator()),
            };
            if let Some(error) = error {
                // Someone knows the password. Worth telling apart from a wrong one.
                audit::record(&self.db, None, "two_factor.code_failed", Some(&account.id), Some(client))
                    .await;
                return Err(self.refuse(username, client, error).await);
            }
        }
        let mut hash = account.password_hash.clone();
        if Passwords::is_outdated(&account.password_hash) {
            let upgraded = self.passwords.hash(password).await?;
            let done = db::query("UPDATE users SET password_hash = ? WHERE id = ? AND password_hash = ?")
                .bind(&upgraded)
                .bind(&account.id)
                .bind(&account.password_hash)
                .execute(&self.db.write)
                .await?;
            if done.rows_affected() > 0 {
                hash = upgraded;
            }
        }
        self.limiter.forget(client.ip, username);
        self.signed_in(&account.id, username, "session.login", client).await;
        let proof = Proof::Password { hash: &hash, code: account.two_factor };
        self.start_session(&account.id, client, proof).await
    }

    async fn signed_in(&self, user_id: &str, username: &str, action: &str, client: &ClientInfo) {
        self.signed_in.fetch_add(1, Ordering::Relaxed);
        audit::record(&self.db, Some((user_id, username)), action, None, Some(client)).await;
    }

    /// A refused sign-in that named no account.
    async fn refuse_client(&self, client: &ClientInfo, error: AppError) -> AppError {
        self.refused.fetch_add(1, Ordering::Relaxed);
        self.limiter.record_client_failure(client.ip);
        audit::record(&self.db, None, "session.login_failed", None, Some(client)).await;
        error
    }

    /// Sign-ins that succeeded and that were refused since the server started.
    pub fn sign_in_counts(&self) -> (u64, u64) {
        (self.signed_in.load(Ordering::Relaxed), self.refused.load(Ordering::Relaxed))
    }

    async fn start_session(
        &self,
        user_id: &str,
        client: &ClientInfo,
        proof: Proof<'_>,
    ) -> Result<IssuedTokens> {
        let (session_id, refresh, now) = (new_id(), random_token()?, now_ms());
        let (mut kind, mut hash, mut code, mut passkey, mut issuer, mut subject) =
            ("setup", None, false, None, None, None);
        match proof {
            Proof::Setup => {}
            Proof::Password { hash: checked, code: with_code } => {
                (kind, hash, code) = ("password", Some(checked), with_code);
            }
            Proof::Passkey(id) => (kind, passkey) = ("passkey", Some(id)),
            Proof::Provider { issuer: by, subject: who, code: with_code } => {
                (kind, issuer, subject, code) = ("provider", Some(by), Some(who), with_code);
            }
        }
        let mut tx = self.db.write.begin().await?;
        db::query("DELETE FROM sessions WHERE expires_at < ?1 OR revoked_at < ?1 - 86400000")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        // A passkey verifies its holder itself; the other two need the code where there is one.
        let made = db::query(
            "INSERT INTO sessions (id, user_id, refresh_hash, client_name, ip, created_at,
                                   rotated_at, last_used_at, expires_at, signed_in_with)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?7,
                    CASE ?8 WHEN 'passkey' THEN 'passkey:' || ?11 WHEN 'provider' THEN 'provider' END
             WHERE ?8 = 'setup' OR EXISTS (
                 SELECT 1 FROM usable_accounts u WHERE u.id = ?2
                   AND (?8 = 'passkey' OR ?10 OR NOT EXISTS
                        (SELECT 1 FROM totp WHERE user_id = ?2 AND confirmed_at IS NOT NULL))
                   AND CASE ?8
                       WHEN 'password' THEN u.password_hash = ?9
                       WHEN 'passkey' THEN EXISTS
                           (SELECT 1 FROM passkeys WHERE id = ?11 AND user_id = ?2)
                       ELSE EXISTS
                           (SELECT 1 FROM oidc_links l JOIN oidc_provider p
                            ON p.issuer = l.issuer AND p.enabled
                            WHERE l.user_id = ?2 AND l.issuer = ?12 AND l.subject = ?13)
                       END)",
        )
        .bind(&session_id)
        .bind(user_id)
        .bind(token_hash(&refresh))
        .bind(&client.name)
        .bind(client.ip.to_string())
        .bind(now)
        .bind(now + SESSION_SECS * 1000)
        .bind(kind)
        .bind(hash)
        .bind(code)
        .bind(passkey)
        .bind(issuer)
        .bind(subject)
        .execute(&mut *tx)
        .await?;
        if made.rows_affected() == 0 {
            return Err(AppError::bad_credentials());
        }
        tx.commit().await?;
        self.issue(user_id, &session_id, refresh)
    }

    fn issue(&self, user_id: &str, session_id: &str, refresh: String) -> Result<IssuedTokens> {
        let iat = now_ms() / 1000;
        let claims =
            Claims { sub: user_id.to_owned(), sid: session_id.to_owned(), iat, exp: iat + ACCESS_TOKEN_SECS };
        let access =
            jsonwebtoken::encode(&Header::default(), &claims, &self.encoding).map_err(AppError::internal)?;
        Ok(IssuedTokens { user_id: user_id.to_owned(), session_id: session_id.to_owned(), access, refresh })
    }

    /// The key with which this server can later show a device that it is the one that
    /// signed it in (ADR 0047). Worked out from the server's own key, so nothing is stored
    /// and it outlives the session: a server that ended a sign-in can still say who it is.
    pub fn proof_key(&self, session_id: &str) -> String {
        hex(hmac::sign(&self.server_proof, format!("server-proof\n{session_id}").as_bytes()))
    }

    /// Answers a device's challenge for one of its sign-ins.
    pub fn prove_server(&self, session_id: &str, nonce: &str) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.proof_key(session_id).as_bytes());
        hex(hmac::sign(&key, nonce.as_bytes()))
    }

    /// Exchanges a refresh token for a new pair. See ADR 0003 for the reuse rules.
    pub async fn refresh(&self, token: &str, client: &ClientInfo) -> Result<IssuedTokens> {
        #[derive(FromRow)]
        struct Row {
            id: String,
            user_id: String,
            refresh_hash: String,
            rotated_at: i64,
            rotation_seen: bool,
        }
        let (presented, now) = (token_hash(token), now_ms());
        let mut tx = self.db.write.begin().await?;
        let row: Row = db::query_as(
            "SELECT s.id, s.user_id, s.refresh_hash, s.rotated_at, s.rotation_seen
             FROM sessions s JOIN usable_accounts u ON u.id = s.user_id
             WHERE (s.refresh_hash = ?1 OR s.previous_refresh_hash = ?1)
               AND s.revoked_at IS NULL AND s.expires_at > ?2",
        )
        .bind(&presented)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::unauthorized)?;

        let is_current = row.refresh_hash == presented;
        // If nobody has used the replacement, its reply was lost on the way.
        if !is_current && row.rotation_seen && now - row.rotated_at > ROTATION_GRACE_MS {
            db::query("UPDATE sessions SET revoked_at = ? WHERE id = ?")
                .bind(now)
                .bind(&row.id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            tracing::warn!(session = %row.id, "a replaced refresh token was used; session revoked");
            audit::record(&self.db, None, "session.token_reuse", Some(&row.user_id), Some(client)).await;
            return Err(AppError::unauthorized());
        }
        let refresh = random_token()?;
        // `rotated_at` moves only for the current token, so the grace period cannot be
        // extended by replaying the old one.
        db::query(
            "UPDATE sessions SET refresh_hash = ?2, previous_refresh_hash = ?3,
                    rotated_at = CASE WHEN ?4 THEN ?5 ELSE rotated_at END,
                    last_used_at = ?5, expires_at = ?6, ip = ?7, rotation_seen = FALSE
             WHERE id = ?1",
        )
        .bind(&row.id)
        .bind(token_hash(&refresh))
        .bind(&presented)
        .bind(is_current)
        .bind(now)
        .bind(now + SESSION_SECS * 1000)
        .bind(client.ip.to_string())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.issue(&row.user_id, &row.id, refresh)
    }

    pub fn requiring_admin_two_factor(mut self, required: bool) -> Self {
        self.admins_need_two_factor = required;
        self
    }

    /// Validates an access token and loads the caller's current permissions.
    pub async fn authenticate(&self, token: &str) -> Result<Viewer> {
        let claims = jsonwebtoken::decode::<Claims>(token, &self.decoding, &self.validation)
            .map_err(|_| AppError::unauthorized())?
            .claims;
        let now = now_ms();
        let viewer = self
            .viewer_of(&claims.sid)
            .await?
            .filter(|v| v.user_id == claims.sub)
            .ok_or_else(AppError::unauthorized)?;
        if !viewer.rotation_seen && claims.iat >= viewer.rotated_at / 1000 {
            db::query("UPDATE sessions SET rotation_seen = TRUE WHERE id = ? AND rotated_at = ?")
                .bind(&viewer.session_id)
                .bind(viewer.rotated_at)
                .execute(&self.db.write)
                .await?;
        }
        if now - viewer.last_used_at > 5 * 60 * 1000 {
            db::query("UPDATE sessions SET last_used_at = ? WHERE id = ?")
                .bind(now)
                .bind(&viewer.session_id)
                .execute(&self.db.write)
                .await?;
        }
        Ok(viewer)
    }

    /// The person behind a sign-in, with permissions as they are now. None once it has ended.
    pub async fn viewer_of(&self, session_id: &str) -> Result<Option<Viewer>> {
        Ok(db::query_as(
            "SELECT u.id AS user_id, u.username, u.role, s.id AS session_id, u.created_at, u.can_download,
                    u.can_edit, u.all_libraries, u.can_manage_podcasts, u.can_add_books, u.max_streams,
                    u.max_age_rating, u.allow_unrated, s.last_used_at, s.rotated_at,
                    s.rotation_seen,
                    ? AND u.role = 'admin' AND COALESCE(s.signed_in_with, '') NOT LIKE 'passkey:%'
                        AND NOT EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL)
                        AS held_back
             FROM sessions s JOIN usable_accounts u ON u.id = s.user_id
             WHERE s.id = ? AND s.revoked_at IS NULL AND s.expires_at > ?",
        )
        .bind(self.admins_need_two_factor)
        .bind(session_id)
        .bind(now_ms())
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// An account's permissions as they are now, without it being signed in.
    pub async fn account(&self, user_id: &str) -> Result<Option<Viewer>> {
        Ok(db::query_as(
            "SELECT id AS user_id, username, role, '' AS session_id, created_at, can_download, can_edit,
                    all_libraries, can_manage_podcasts, can_add_books, max_streams, max_age_rating,
                    allow_unrated, CAST(0 AS BIGINT) AS last_used_at,
                    CAST(0 AS BIGINT) AS rotated_at, FALSE AS rotation_seen,
                    ? AND role = 'admin'
                        AND NOT EXISTS (SELECT 1 FROM totp WHERE user_id = users.id AND confirmed_at IS NOT NULL)
                        AND NOT EXISTS (SELECT 1 FROM passkeys WHERE user_id = users.id) AS held_back
             FROM users WHERE id = ?",
        )
        .bind(self.admins_need_two_factor)
        .bind(user_id)
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// Ends the session a refresh token belongs to. Unknown tokens are not an error.
    pub async fn logout(&self, refresh: &str) -> Result<()> {
        db::query(
            "UPDATE sessions SET revoked_at = ?2
             WHERE (refresh_hash = ?1 OR previous_refresh_hash = ?1) AND revoked_at IS NULL",
        )
        .bind(token_hash(refresh))
        .bind(now_ms())
        .execute(&self.db.write)
        .await?;
        Ok(())
    }

    /// Ends one of a user's sessions.
    pub async fn revoke_session(&self, user_id: &str, session_id: &str) -> Result<bool> {
        let done = db::query(
            "UPDATE sessions SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
        )
        .bind(now_ms())
        .bind(session_id)
        .bind(user_id)
        .execute(&self.db.write)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Ends the other sessions that something being removed had signed in.
    pub(super) async fn end_sessions_from(
        &self,
        conn: &mut Conn,
        viewer: &Viewer,
        signed_in_with: &str,
    ) -> Result<()> {
        db::query(
            "UPDATE sessions SET revoked_at = ?
             WHERE user_id = ? AND signed_in_with = ? AND id <> ? AND revoked_at IS NULL",
        )
        .bind(now_ms())
        .bind(&viewer.user_id)
        .bind(signed_in_with)
        .bind(&viewer.session_id)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Changes the caller's own password and ends their other sessions.
    pub async fn change_password(
        &self,
        viewer: &Viewer,
        current: &str,
        new: &str,
        keep_email: bool,
        client: &ClientInfo,
    ) -> Result<()> {
        self.confirm_password(viewer, current, client).await?;
        self.set_password(&viewer.user_id, new, Some(&viewer.session_id), keep_email).await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "user.password_changed", None, Some(client)).await;
        Ok(())
    }

    /// The password, and a code where the account asks for one, for changes to how it is
    /// signed in to.
    async fn prove(
        &self,
        viewer: &Viewer,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<()> {
        self.confirm_password(viewer, password, client).await?;
        if !self.two_factor_enabled(&viewer.user_id).await? {
            return Ok(());
        }
        let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) else {
            return Err(AppError::invalid(
                "code_needed",
                "Type the code from your authenticator app, or a recovery code.",
            ));
        };
        match self.use_code(&viewer.user_id, code).await? {
            Ok(_) => Ok(()),
            Err(refusal) => {
                self.limiter.record_failure(client.ip, &viewer.username);
                Err(refusal.when_signed_in())
            }
        }
    }

    /// Whether the account can be signed in to with a password at all.
    pub async fn has_password(&self, user_id: &str) -> Result<bool> {
        let stored: String = db::query_scalar("SELECT password_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(&self.db.read)
            .await?;
        Ok(stored != NO_PASSWORD)
    }

    /// Checks the caller's own password, for changes that a session alone should not allow.
    /// An account without one must instead have signed in a moment ago.
    async fn confirm_password(&self, viewer: &Viewer, password: &str, client: &ClientInfo) -> Result<()> {
        if !self.limiter.allows(client.ip, &viewer.username) {
            return Err(AppError::too_many_attempts());
        }
        let stored: String = db::query_scalar("SELECT password_hash FROM users WHERE id = ?")
            .bind(&viewer.user_id)
            .fetch_one(&self.db.read)
            .await?;
        if stored == NO_PASSWORD {
            let recent: bool =
                db::query_scalar("SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ? AND created_at > ?)")
                    .bind(&viewer.session_id)
                    .bind(now_ms() - RECENT_MS)
                    .fetch_one(&self.db.read)
                    .await?;
            return if recent {
                Ok(())
            } else {
                Err(AppError::invalid(
                    "sign_in_again",
                    "For your safety, sign out, sign in again and make this change within ten minutes.",
                ))
            };
        }
        if !self.passwords.verify(password, Some(stored)).await? {
            self.limiter.record_failure(client.ip, &viewer.username);
            return Err(AppError::invalid("wrong_password", "Your current password isn't right."));
        }
        Ok(())
    }

    /// Removes every passkey, or the link to the provider, for an administrator or the
    /// person at the command line, and signs the account out. False if there was nothing.
    pub async fn reset_sign_in_method(
        &self,
        user_id: &str,
        method: SignInMethod,
        actor: Option<(&str, &str)>,
        client: Option<&ClientInfo>,
    ) -> Result<bool> {
        let (delete, action) = match method {
            SignInMethod::Passkeys => ("DELETE FROM passkeys WHERE user_id = ?", "passkey.reset"),
            SignInMethod::Provider => ("DELETE FROM oidc_links WHERE user_id = ?", "oidc.reset"),
        };
        let mut tx = self.db.write.begin().await?;
        let removed = db::query(delete).bind(user_id).execute(&mut *tx).await?;
        if removed.rows_affected() == 0 {
            return Ok(false);
        }
        db::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        // One may have been made by whoever is being shut out.
        db::query("DELETE FROM app_passwords WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
        db::query("DELETE FROM api_keys WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        audit::record(&self.db, actor, action, Some(user_id), client).await;
        Ok(true)
    }

    /// Sets a password and signs the account out, all but `keep_session`. Unless its owner
    /// says to keep it, the address for recovery goes too: it may belong to whoever is being
    /// shut out.
    pub async fn set_password(
        &self,
        user_id: &str,
        password: &str,
        keep_session: Option<&str>,
        keep_email: bool,
    ) -> Result<()> {
        let hash = self.hash_password(password).await?;
        let mut tx = self.db.write.begin().await?;
        replace_password(&mut tx, user_id, &hash, keep_session).await?;
        if !keep_email {
            db::query("DELETE FROM account_emails WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Stores a new password hash and takes back everything the old one may have given out.
async fn replace_password(
    conn: &mut Conn,
    user_id: &str,
    hash: &str,
    keep_session: Option<&str>,
) -> Result<()> {
    let now = now_ms();
    db::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(hash)
        .bind(now)
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    db::query(
        "UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL AND id IS DISTINCT FROM ?",
    )
    .bind(now)
    .bind(user_id)
    .bind(keep_session)
    .execute(&mut *conn)
    .await?;
    db::query("DELETE FROM app_passwords WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    db::query("DELETE FROM api_keys WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    recovery::forget_links(conn, user_id).await
}

/// Whether two user names differ at most in case.
fn same_name(stored: &str, typed: &str) -> bool {
    stored.to_lowercase() == typed.to_lowercase()
}

pub fn check_username(raw: &str) -> Result<&str> {
    let name = raw.trim();
    let length = name.chars().count();
    if !(2..=64).contains(&length) || name.chars().any(char::is_control) {
        return Err(AppError::invalid("invalid_username", "Use a username of 2 to 64 characters."));
    }
    Ok(name)
}

pub(crate) fn load_or_create_key(path: &Path) -> anyhow::Result<Vec<u8>> {
    use std::io::Write;
    match std::fs::read(path) {
        Ok(key) if key.len() >= 32 => return Ok(key),
        Ok(_) => anyhow::bail!("{} is damaged; delete it to create a new key", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
    let mut key = vec![0u8; 64];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("no secure randomness: {e}"))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(&key)?;
    file.sync_all()?;
    Ok(key)
}
