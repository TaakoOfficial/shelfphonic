//! The address an account can be written to, and setting a new password through it.
//! See ADR 0041.
//!
//! An address counts only once the person, signed in, has typed the code sent to it, so that
//! a mistyped one gives a stranger nothing. Changing it asks for the password. A reset link
//! is used once, lasts half an hour, and asks for the two-step code where there is one.

use crate::db;
use crate::db::Conn;
use serde::Serialize;
use sqlx::FromRow;
use subtle::ConstantTimeEq;
use utoipa::ToSchema;

use super::extract::ClientInfo;
use super::{Auth, NO_PASSWORD, Viewer, password, random_token, token_hash, totp};
use crate::audit;
use crate::db::now_ms;
use crate::error::{AppError, Result};

pub const LINK_MINUTES: i64 = 30;
/// Links for one account in an hour.
const LINKS_AN_HOUR: i64 = 3;
const CODE_MS: i64 = 60 * 60 * 1000;
const CODE_TRIES: i64 = 5;
/// Confirmation mails for one account in an hour.
const CODES_AN_HOUR: i64 = 5;
const HOUR_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Default, Serialize, FromRow, ToSchema)]
pub struct AccountEmail {
    /// The confirmed address, which mail about the account goes to.
    pub address: Option<String>,
    /// An address waiting for its code.
    pub pending: Option<String>,
}

/// A link to be mailed.
pub struct ResetLink {
    pub user_id: String,
    pub username: String,
    pub address: String,
    pub token: String,
}

/// Whose password was just set.
pub struct Reset {
    pub user_id: String,
    pub username: String,
    pub address: String,
}

fn bad_link() -> AppError {
    AppError::invalid(
        "invalid_link",
        "This link has been used or is too old. Ask for a new one from the sign-in page.",
    )
}

/// Makes links that were sent out, and any address waiting to be confirmed, worthless.
pub(super) async fn forget_links(conn: &mut Conn, user_id: &str) -> Result<()> {
    db::query("UPDATE password_resets SET used_at = ? WHERE user_id = ? AND used_at IS NULL")
        .bind(now_ms())
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    db::query("UPDATE account_emails SET pending = NULL, code_hash = NULL WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    // Waiting letters with a link or a code that no longer works.
    db::query(
        "DELETE FROM outgoing_letters
         WHERE user_id = ? AND kind IN ('password reset', 'address confirmation')",
    )
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(())
}

impl Auth {
    /// An account's permissions, if it may act now.
    pub async fn usable_account(&self, user_id: &str) -> Result<Option<Viewer>> {
        let usable: bool = db::query_scalar("SELECT EXISTS (SELECT 1 FROM usable_accounts WHERE id = ?)")
            .bind(user_id)
            .fetch_one(&self.db.read)
            .await?;
        if usable { self.account(user_id).await } else { Ok(None) }
    }

    pub async fn account_email(&self, user_id: &str) -> Result<AccountEmail> {
        Ok(db::query_as("SELECT address, pending FROM account_emails WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&self.db.read)
            .await?
            .unwrap_or_default())
    }

    /// Records an address to be confirmed and returns the code to send to it.
    pub async fn propose_email(
        &self,
        viewer: &Viewer,
        address: &str,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<String> {
        self.prove(viewer, password, code, client).await?;
        let mut bytes = [0u8; 5];
        getrandom::fill(&mut bytes).map_err(AppError::internal)?;
        let secret = totp::base32(&bytes).to_ascii_lowercase();
        let now = now_ms();
        let done = db::query(
            "INSERT INTO account_emails (user_id, pending, code_hash, code_expires_at, sent, sent_since)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT (user_id) DO UPDATE SET pending = ?2, code_hash = ?3, code_expires_at = ?4,
                 code_tries = 0,
                 sent = CASE WHEN account_emails.sent_since <= ?5 - ?6 THEN 1 ELSE account_emails.sent + 1 END,
                 sent_since = CASE WHEN account_emails.sent_since <= ?5 - ?6 THEN ?5
                                   ELSE account_emails.sent_since END
             WHERE account_emails.sent_since <= ?5 - ?6 OR account_emails.sent < ?7",
        )
        .bind(&viewer.user_id)
        .bind(address)
        .bind(token_hash(&secret))
        .bind(now + CODE_MS)
        .bind(now)
        .bind(HOUR_MS)
        .bind(CODES_AN_HOUR)
        .execute(&self.db.write)
        .await?;
        if done.rows_affected() == 0 {
            return Err(AppError::too_many(
                "too_many_codes_sent",
                "Several codes have been sent already. Wait an hour and try again.",
            ));
        }
        Ok(secret)
    }

    /// Makes the pending address the account's, given its code. Returns the one it replaces.
    pub async fn confirm_email(
        &self,
        viewer: &Viewer,
        code: &str,
        client: &ClientInfo,
    ) -> Result<Option<String>> {
        #[derive(FromRow)]
        struct Row {
            address: Option<String>,
            pending: Option<String>,
            code_hash: Option<String>,
            code_expires_at: Option<i64>,
            code_tries: i64,
        }
        let again = || AppError::invalid("code_expired", "That code no longer works. Send a new one.");
        let typed: String =
            code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_ascii_lowercase();
        let mut tx = self.db.write.begin().await?;
        let row: Row = db::query_as(
            "SELECT address, pending, code_hash, code_expires_at, code_tries
             FROM account_emails WHERE user_id = ?",
        )
        .bind(&viewer.user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(again)?;
        let (Some(pending), Some(hash)) = (row.pending, row.code_hash) else { return Err(again()) };
        if row.code_tries >= CODE_TRIES || row.code_expires_at.is_none_or(|at| at <= now_ms()) {
            return Err(again());
        }
        if !bool::from(token_hash(&typed).as_bytes().ct_eq(hash.as_bytes())) {
            db::query("UPDATE account_emails SET code_tries = code_tries + 1 WHERE user_id = ?")
                .bind(&viewer.user_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Err(AppError::invalid("wrong_code", "That isn't the code that was sent."));
        }
        // Links sent to the old address must not outlive it.
        forget_links(&mut tx, &viewer.user_id).await?;
        db::query("UPDATE account_emails SET address = ? WHERE user_id = ?")
            .bind(&pending)
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "user.email_changed", None, Some(client)).await;
        Ok(row.address.filter(|old| !old.eq_ignore_ascii_case(&pending)))
    }

    pub async fn remove_email(
        &self,
        viewer: &Viewer,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<()> {
        self.prove(viewer, password, code, client).await?;
        let mut tx = self.db.write.begin().await?;
        forget_links(&mut tx, &viewer.user_id).await?;
        db::query("UPDATE account_emails SET address = NULL WHERE user_id = ?")
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "user.email_removed", None, Some(client)).await;
        Ok(())
    }

    /// Makes links for whoever `identifier`, a user name or an address, leads to. The caller
    /// must answer the same whatever this returns, and not wait for it.
    ///
    /// Accounts that are off or expired, have no confirmed address, or have no password get
    /// none: a link must not give a password to an account that only a provider signs in to.
    pub async fn reset_links(&self, identifier: &str, client: &ClientInfo) -> Result<Vec<ResetLink>> {
        let identifier = identifier.trim();
        let found: Vec<(String, String, String, String)> = db::query_as(
            "SELECT u.id, u.username, e.address, u.password_hash FROM usable_accounts u
             JOIN account_emails e ON e.user_id = u.id AND e.address IS NOT NULL
             WHERE u.password_hash <> ?2 AND (u.username = ?1 OR e.address = ?1 COLLATE NOCASE)
             LIMIT 5",
        )
        .bind(identifier)
        .bind(NO_PASSWORD)
        .fetch_all(&self.db.read)
        .await?;
        let mut links = Vec::new();
        for (user_id, username, address, password) in found {
            let (token, now) = (random_token()?, now_ms());
            db::query("DELETE FROM password_resets WHERE created_at < ?")
                .bind(now - 24 * HOUR_MS)
                .execute(&self.db.write)
                .await?;
            let made = db::query(
                "INSERT INTO password_resets (token_hash, user_id, created_at, expires_at)
                 SELECT ?1, ?2, ?3, ?4 WHERE
                     (SELECT COUNT(*) FROM password_resets WHERE user_id = ?2 AND created_at > ?3 - ?5) < ?6
                     -- Either may have changed since it was read, which forgets earlier links.
                     AND EXISTS (SELECT 1 FROM account_emails e JOIN users u ON u.id = e.user_id
                                 WHERE e.user_id = ?2 AND e.address = ?7 AND u.password_hash = ?8)",
            )
            .bind(token_hash(&token))
            .bind(&user_id)
            .bind(now)
            .bind(now + LINK_MINUTES * 60 * 1000)
            .bind(HOUR_MS)
            .bind(LINKS_AN_HOUR)
            .bind(&address)
            .bind(&password)
            .execute(&self.db.write)
            .await?;
            if made.rows_affected() > 0 {
                audit::record(&self.db, None, "password.reset_requested", Some(&user_id), Some(client)).await;
                links.push(ResetLink { user_id, username, address, token });
            }
        }
        Ok(links)
    }

    /// Sets a new password with a link's token. Signs the account out everywhere and revokes
    /// its app passwords and API keys. It does not sign in.
    pub async fn reset_password(
        &self,
        token: &str,
        new_password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<Reset> {
        #[derive(FromRow)]
        struct Row {
            user_id: String,
            username: String,
            address: String,
            two_factor: bool,
        }
        if !self.limiter.allows_client(client.ip) {
            return Err(AppError::too_many_attempts());
        }
        let hash = token_hash(token);
        let row: Option<Row> = db::query_as(
            "SELECT u.id AS user_id, u.username, e.address,
                    EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL)
                        AS two_factor
             FROM password_resets r
             JOIN usable_accounts u ON u.id = r.user_id
             JOIN account_emails e ON e.user_id = u.id AND e.address IS NOT NULL
             WHERE r.token_hash = ?1 AND r.used_at IS NULL AND r.expires_at > ?2 AND u.password_hash <> ?3",
        )
        .bind(&hash)
        .bind(now_ms())
        .bind(NO_PASSWORD)
        .fetch_optional(&self.db.read)
        .await?;
        let Some(row) = row else {
            self.limiter.record_client_failure(client.ip);
            return Err(bad_link());
        };
        // Before anything is used up, so that a refused password costs nothing.
        password::check_policy(new_password)?;
        if row.two_factor {
            if !self.limiter.allows(client.ip, &row.username) {
                return Err(AppError::too_many_attempts());
            }
            let Some(code) = code.map(str::trim).filter(|code| !code.is_empty()) else {
                return Err(AppError::invalid(
                    "code_needed",
                    "This account uses two-step sign-in. Type the code from your authenticator app, \
                     or a recovery code.",
                ));
            };
            if let Err(refusal) = self.use_code(&row.user_id, code).await? {
                self.limiter.record_failure(client.ip, &row.username);
                audit::record(&self.db, None, "two_factor.code_failed", Some(&row.user_id), Some(client))
                    .await;
                return Err(refusal.when_signed_in());
            }
        }
        let new_hash = self.passwords.hash(new_password).await?;
        let mut tx = self.db.write.begin().await?;
        // Used here or nowhere: of two at once, one changes a row.
        let used = db::query(
            "UPDATE password_resets SET used_at = ?2
             WHERE token_hash = ?1 AND used_at IS NULL AND expires_at > ?2
               AND EXISTS (SELECT 1 FROM usable_accounts WHERE id = password_resets.user_id)",
        )
        .bind(&hash)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
        if used.rows_affected() == 0 {
            return Err(bad_link());
        }
        super::replace_password(&mut tx, &row.user_id, &new_hash, None).await?;
        // A reset is how someone takes an account back, so a passkey or a provider added by
        // whoever held it must not outlast one. With two-step sign-in the code just given
        // shows the owner, and neither could have been added without one.
        if !row.two_factor {
            for table in ["passkeys", "oidc_links"] {
                db::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE user_id = ?")))
                    .bind(&row.user_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        self.limiter.forget(client.ip, &row.username);
        let actor = Some((row.user_id.as_str(), row.username.as_str()));
        audit::record(&self.db, actor, "password.reset", None, Some(client)).await;
        Ok(Reset { user_id: row.user_id, username: row.username, address: row.address })
    }
}
