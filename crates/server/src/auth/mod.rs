//! Accounts, sessions and tokens. The only module that reads password hashes.

pub mod extract;
mod limiter;
mod password;

use std::path::Path;

use anyhow::Context;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use subtle::ConstantTimeEq;
use utoipa::ToSchema;

use crate::audit;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};
use extract::ClientInfo;
use limiter::Limiter;
use password::Passwords;
pub use password::{NO_PASSWORD, imported as imported_password};

pub const ACCESS_TOKEN_SECS: i64 = 15 * 60;
pub const SESSION_SECS: i64 = 30 * 24 * 60 * 60;
/// How long a replaced refresh token keeps working, for clients that lost the reply.
const ROTATION_GRACE_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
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
    last_used_at: i64,
    rotated_at: i64,
    rotation_seen: bool,
}

impl Viewer {
    pub fn is_admin(&self) -> bool {
        self.role == Role::Admin
    }
    pub fn can_download(&self) -> bool {
        self.is_admin() || self.can_download
    }
    pub fn can_edit(&self) -> bool {
        self.is_admin() || self.can_edit
    }
    pub fn sees_all_libraries(&self) -> bool {
        self.is_admin() || self.all_libraries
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
    validation: Validation,
    passwords: Passwords,
    limiter: Limiter,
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
    pub fn new(db: Db, key_path: &Path) -> anyhow::Result<Self> {
        let key = load_or_create_key(key_path)?;
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 5;
        Ok(Self {
            db,
            encoding: EncodingKey::from_secret(&key)?,
            decoding: DecodingKey::from_secret(&key)?,
            validation,
            passwords: Passwords::new()?,
            limiter: Limiter::default(),
        })
    }

    pub async fn hash_password(&self, password: &str) -> Result<String> {
        password::check_policy(password)?;
        self.passwords.hash(password).await
    }

    pub async fn needs_setup(&self) -> Result<bool> {
        Ok(!sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM users)")
            .fetch_one(&self.db.read)
            .await?)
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
        let created = sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, can_edit, created_at, updated_at)
             SELECT ?1, ?2, ?3, 'admin', 1, ?4, ?4 WHERE NOT EXISTS (SELECT 1 FROM users)",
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
        self.start_session(&id, client).await
    }

    pub async fn login(&self, username: &str, password: &str, client: &ClientInfo) -> Result<IssuedTokens> {
        let username = username.trim();
        if !self.limiter.allows(client.ip, username) {
            return Err(AppError::too_many_attempts());
        }
        let row: Option<(String, String, bool)> =
            sqlx::query_as("SELECT id, password_hash, is_active FROM users WHERE username = ?")
                .bind(username)
                .fetch_optional(&self.db.read)
                .await?;
        // Unknown accounts cost the same work, so timing does not reveal which exist.
        let stored = row.as_ref().map(|(_, hash, _)| hash.clone());
        let matches = self.passwords.verify(password, stored).await?;
        match row {
            Some((id, hash, true)) if matches => {
                if Passwords::is_outdated(&hash) {
                    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ? AND password_hash = ?")
                        .bind(self.passwords.hash(password).await?)
                        .bind(&id)
                        .bind(hash)
                        .execute(&self.db.write)
                        .await?;
                }
                self.limiter.forget(client.ip, username);
                audit::record(&self.db, Some((&id, username)), "session.login", None, Some(client)).await;
                self.start_session(&id, client).await
            }
            _ => {
                self.limiter.record_failure(client.ip, username);
                audit::record(&self.db, None, "session.login_failed", None, Some(client)).await;
                Err(AppError::bad_credentials())
            }
        }
    }

    async fn start_session(&self, user_id: &str, client: &ClientInfo) -> Result<IssuedTokens> {
        let (session_id, refresh, now) = (new_id(), random_token()?, now_ms());
        let mut tx = self.db.write.begin().await?;
        sqlx::query("DELETE FROM sessions WHERE expires_at < ?1 OR revoked_at < ?1 - 86400000")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO sessions (id, user_id, refresh_hash, client_name, ip, created_at,
                                   rotated_at, last_used_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?7)",
        )
        .bind(&session_id)
        .bind(user_id)
        .bind(token_hash(&refresh))
        .bind(&client.name)
        .bind(client.ip.to_string())
        .bind(now)
        .bind(now + SESSION_SECS * 1000)
        .execute(&mut *tx)
        .await?;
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
        let row: Row = sqlx::query_as(
            "SELECT s.id, s.user_id, s.refresh_hash, s.rotated_at, s.rotation_seen
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE (s.refresh_hash = ?1 OR s.previous_refresh_hash = ?1)
               AND s.revoked_at IS NULL AND s.expires_at > ?2 AND u.is_active = 1",
        )
        .bind(&presented)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(AppError::unauthorized)?;

        let is_current = row.refresh_hash == presented;
        // If nobody has used the replacement, its reply was lost on the way.
        if !is_current && row.rotation_seen && now - row.rotated_at > ROTATION_GRACE_MS {
            sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ?")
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
        sqlx::query(
            "UPDATE sessions SET refresh_hash = ?2, previous_refresh_hash = ?3,
                    rotated_at = CASE WHEN ?4 THEN ?5 ELSE rotated_at END,
                    last_used_at = ?5, expires_at = ?6, ip = ?7, rotation_seen = 0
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
            sqlx::query("UPDATE sessions SET rotation_seen = 1 WHERE id = ? AND rotated_at = ?")
                .bind(&viewer.session_id)
                .bind(viewer.rotated_at)
                .execute(&self.db.write)
                .await?;
        }
        if now - viewer.last_used_at > 5 * 60 * 1000 {
            sqlx::query("UPDATE sessions SET last_used_at = ? WHERE id = ?")
                .bind(now)
                .bind(&viewer.session_id)
                .execute(&self.db.write)
                .await?;
        }
        Ok(viewer)
    }

    /// The person behind a sign-in, with permissions as they are now. None once it has ended.
    pub async fn viewer_of(&self, session_id: &str) -> Result<Option<Viewer>> {
        Ok(sqlx::query_as(
            "SELECT u.id AS user_id, u.username, u.role, s.id AS session_id, u.created_at, u.can_download,
                    u.can_edit, u.all_libraries, s.last_used_at, s.rotated_at, s.rotation_seen
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.id = ? AND s.revoked_at IS NULL AND s.expires_at > ? AND u.is_active = 1",
        )
        .bind(session_id)
        .bind(now_ms())
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// Ends the session a refresh token belongs to. Unknown tokens are not an error.
    pub async fn logout(&self, refresh: &str) -> Result<()> {
        sqlx::query(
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
        let done = sqlx::query(
            "UPDATE sessions SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
        )
        .bind(now_ms())
        .bind(session_id)
        .bind(user_id)
        .execute(&self.db.write)
        .await?;
        Ok(done.rows_affected() == 1)
    }

    /// Changes the caller's own password and ends their other sessions.
    pub async fn change_password(
        &self,
        viewer: &Viewer,
        current: &str,
        new: &str,
        client: &ClientInfo,
    ) -> Result<()> {
        if !self.limiter.allows(client.ip, &viewer.username) {
            return Err(AppError::too_many_attempts());
        }
        let stored: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
            .bind(&viewer.user_id)
            .fetch_one(&self.db.read)
            .await?;
        if !self.passwords.verify(current, Some(stored)).await? {
            self.limiter.record_failure(client.ip, &viewer.username);
            return Err(AppError::invalid("wrong_password", "Your current password isn't right."));
        }
        self.set_password(&viewer.user_id, new, Some(&viewer.session_id)).await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "user.password_changed", None, Some(client)).await;
        Ok(())
    }

    pub async fn set_password(
        &self,
        user_id: &str,
        password: &str,
        keep_session: Option<&str>,
    ) -> Result<()> {
        let hash = self.hash_password(password).await?;
        let now = now_ms();
        let mut tx = self.db.write.begin().await?;
        sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
            .bind(hash)
            .bind(now)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL AND id IS NOT ?",
        )
        .bind(now)
        .bind(user_id)
        .bind(keep_session)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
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
