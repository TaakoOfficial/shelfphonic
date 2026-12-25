//! Passwords for reading apps. Each is made here, shown once, and can be revoked on its own.
//! Each opens one thing and nothing else: the OPDS catalogue, or KOReader's progress sync.
//! See ADR 0011 and ADR 0021.

use crate::db;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use super::extract::ClientInfo;
use super::{Auth, Viewer, token_hash};
use crate::audit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};

/// Easy to type on an e-reader: no `l`, `o`, `0` or `1`. 32 characters, so 5 bits each.
const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
/// 80 bits, far beyond guessing.
const LENGTH: usize = 16;
const PER_USER: i64 = 50;
const MAX_NAME: usize = 100;

/// What a password opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum AppPasswordPurpose {
    /// The OPDS catalogue.
    #[default]
    Opds,
    /// KOReader's progress sync.
    Koreader,
}

/// What is kept for a password as it arrives. KOReader never sends the password, only its
/// MD5, so for those the digest is what gets hashed.
fn stored_hash(purpose: AppPasswordPurpose, secret: &str) -> String {
    match purpose {
        AppPasswordPurpose::Opds => token_hash(&normalise(secret)),
        AppPasswordPurpose::Koreader => {
            let sent: String = Md5::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            token_hash(&sent)
        }
    }
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct AppPassword {
    pub id: String,
    /// What its owner calls it, usually the device it is on.
    pub name: String,
    pub purpose: AppPasswordPurpose,
    pub created_at: i64,
    /// Null until an app has signed in with it.
    pub last_used_at: Option<i64>,
}

fn generate() -> Result<String> {
    let mut bytes = [0u8; LENGTH];
    getrandom::fill(&mut bytes).map_err(AppError::internal)?;
    let mut out = String::new();
    for (n, byte) in bytes.iter().enumerate() {
        if n > 0 && n % 4 == 0 {
            out.push('-');
        }
        out.push(char::from(ALPHABET[usize::from(byte % 32)]));
    }
    Ok(out)
}

/// The dashes only help with reading, and some keyboards add a capital or a space.
fn normalise(typed: &str) -> String {
    typed.chars().filter(|c| *c != '-' && !c.is_whitespace()).map(|c| c.to_ascii_lowercase()).collect()
}

impl Auth {
    pub async fn app_passwords(&self, viewer: &Viewer) -> Result<Vec<AppPassword>> {
        Ok(db::query_as(
            "SELECT id, name, purpose, created_at, last_used_at FROM app_passwords
             WHERE user_id = ? ORDER BY created_at DESC, id DESC",
        )
        .bind(&viewer.user_id)
        .fetch_all(&self.db.read)
        .await?)
    }

    /// Returns the new entry and the password itself, which is never available again. Asks
    /// for the account password, so a borrowed session cannot leave a lasting way in.
    pub async fn create_app_password(
        &self,
        viewer: &Viewer,
        name: &str,
        purpose: AppPasswordPurpose,
        current_password: &str,
        client: &ClientInfo,
    ) -> Result<(AppPassword, String)> {
        // Keeping one's place needs no more than reading does.
        if purpose == AppPasswordPurpose::Opds && !viewer.can_download() {
            return Err(AppError::forbidden());
        }
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            return Err(AppError::invalid("invalid_name", "Give it a name of up to 100 characters."));
        }
        self.confirm_password(viewer, current_password, client).await?;
        let (id, mut secret, now) = (new_id(), generate()?, now_ms());
        // Its MD5 is what arrives, so it has to be typed exactly: no dashes to wonder about.
        if purpose == AppPasswordPurpose::Koreader {
            secret = normalise(&secret);
        }
        let added = db::query(
            "INSERT INTO app_passwords (id, user_id, name, hash, created_at, purpose)
             SELECT ?1, ?2, ?3, ?4, ?5, ?7
             WHERE (SELECT COUNT(*) FROM app_passwords WHERE user_id = ?2) < ?6",
        )
        .bind(&id)
        .bind(&viewer.user_id)
        .bind(name)
        .bind(stored_hash(purpose, &secret))
        .bind(now)
        .bind(PER_USER)
        .bind(purpose)
        .execute(&self.db.write)
        .await?;
        if added.rows_affected() == 0 {
            return Err(AppError::conflict(
                "too_many_app_passwords",
                "You have 50 app passwords. Revoke one you no longer use first.",
            ));
        }
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "app_password.created", Some(&id), Some(client)).await;
        let entry = AppPassword { id, name: name.to_owned(), purpose, created_at: now, last_used_at: None };
        Ok((entry, secret))
    }

    /// False if the caller has no such password.
    pub async fn revoke_app_password(&self, viewer: &Viewer, id: &str, client: &ClientInfo) -> Result<bool> {
        let done = db::query("DELETE FROM app_passwords WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(&viewer.user_id)
            .execute(&self.db.write)
            .await?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "app_password.revoked", Some(id), Some(client)).await;
        Ok(true)
    }

    /// The person a catalogue app signs in as.
    pub async fn authenticate_app(
        &self,
        username: &str,
        password: &str,
        client: &ClientInfo,
    ) -> Result<Viewer> {
        let hash = token_hash(&normalise(password));
        self.app_sign_in(username, hash, AppPasswordPurpose::Opds, client).await
    }

    /// The person KOReader signs in as, from the MD5 of a KOReader password.
    pub async fn authenticate_koreader(
        &self,
        username: &str,
        key: &str,
        client: &ClientInfo,
    ) -> Result<Viewer> {
        let hash = token_hash(&key.to_ascii_lowercase());
        self.app_sign_in(username, hash, AppPasswordPurpose::Koreader, client).await
    }

    /// An active account as it is now, for work done on its behalf.
    pub async fn viewer(&self, user_id: &str) -> Result<Option<Viewer>> {
        Ok(db::query_as(
            "SELECT id AS user_id, username, role, '' AS session_id, created_at, can_download, can_edit,
                    all_libraries, can_manage_podcasts, can_add_books, max_streams, max_age_rating,
                    allow_unrated, CAST(0 AS BIGINT) AS last_used_at, CAST(0 AS BIGINT) AS rotated_at,
                    TRUE AS rotation_seen,
                    ? AND role = 'admin'
                        AND NOT EXISTS (SELECT 1 FROM totp WHERE user_id = users.id AND confirmed_at IS NOT NULL)
                        AND NOT EXISTS (SELECT 1 FROM passkeys WHERE user_id = users.id) AS held_back
             FROM usable_accounts AS users WHERE id = ?",
        )
        .bind(self.admins_need_two_factor)
        .bind(user_id)
        .fetch_optional(&self.db.read)
        .await?)
    }

    /// The person an app signs in as, with permissions as they are now. Failures are
    /// limited as sign-ins are, but counted apart: an app left with a revoked password keeps
    /// trying, and must not lock its owner out of the web app.
    async fn app_sign_in(
        &self,
        username: &str,
        hash: String,
        purpose: AppPasswordPurpose,
        client: &ClientInfo,
    ) -> Result<Viewer> {
        let username = username.trim();
        let found: Option<(Viewer, String, Option<i64>)> = {
            #[derive(FromRow)]
            struct Row {
                #[sqlx(flatten)]
                viewer: Viewer,
                password_id: String,
                password_used_at: Option<i64>,
            }
            db::query_as::<Row>(
                "SELECT u.id AS user_id, u.username, u.role, '' AS session_id, u.created_at,
                        u.can_download, u.can_edit, u.all_libraries, u.can_manage_podcasts, u.can_add_books,
                        u.max_streams, u.max_age_rating, u.allow_unrated, CAST(0 AS BIGINT) AS last_used_at,
                        CAST(0 AS BIGINT) AS rotated_at, TRUE AS rotation_seen,
                        ?4 AND u.role = 'admin'
                            AND NOT EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL)
                            AND NOT EXISTS (SELECT 1 FROM passkeys WHERE user_id = u.id) AS held_back,
                        p.id AS password_id, p.last_used_at AS password_used_at
                 FROM app_passwords p JOIN usable_accounts u ON u.id = p.user_id
                 WHERE u.username = ?1 AND p.hash = ?2 AND p.purpose = ?3",
            )
            .bind(username)
            .bind(hash)
            .bind(purpose)
            .bind(self.admins_need_two_factor)
            .fetch_optional(&self.db.read)
            .await?
            // As at sign-in: the name itself, not one the database takes for it.
            .filter(|row| row.viewer.username.to_lowercase() == username.to_lowercase())
            .map(|row| (row.viewer, row.password_id, row.password_used_at))
        };
        let Some((viewer, id, used_at)) = found else {
            // Only wrong guesses are turned away, so that nobody can stop another person's
            // apps by guessing. The passwords are random, too long to find that way.
            if !self.app_limiter.allows(client.ip, username) {
                return Err(AppError::too_many_attempts());
            }
            self.app_limiter.record_failure(client.ip, username);
            audit::record(&self.db, None, "app_password.sign_in_failed", None, Some(client)).await;
            return Err(AppError::bad_credentials());
        };
        self.app_limiter.forget(client.ip, username);
        let now = now_ms();
        if used_at.is_none_or(|at| now - at > 5 * 60 * 1000) {
            db::query("UPDATE app_passwords SET last_used_at = ? WHERE id = ?")
                .bind(now)
                .bind(id)
                .execute(&self.db.write)
                .await?;
        }
        Ok(viewer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_readable_and_forgiving() {
        let made = generate().unwrap_or_default();
        assert_eq!(made.len(), 19);
        assert!(
            made.split('-').all(|group| group.len() == 4 && group.bytes().all(|b| ALPHABET.contains(&b)))
        );
        assert_ne!(made, generate().unwrap_or_default());
        assert_eq!(normalise(" ABCD-efgh 2345 "), "abcdefgh2345");
    }
}
