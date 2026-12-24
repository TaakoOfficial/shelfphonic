//! Two-step sign-in: an authenticator app, with single-use recovery codes for when it is
//! lost. See docs/decisions/0012-two-factor.md.

use qrcode::{Color, QrCode};
use sqlx::FromRow;

use super::{Auth, NO_PASSWORD, Viewer, totp};
use crate::audit;
use crate::auth::extract::ClientInfo;
use crate::db::now_ms;
use crate::error::{AppError, Result};

const ENROLMENT_MS: i64 = 10 * 60 * 1000;
const RECOVERY_CODES: usize = 10;
/// Wrong codes allowed before the account's codes are locked for a while.
const TRIES: i64 = 5;
const FIRST_LOCK_MS: i64 = 10 * 60 * 1000;
const LONGEST_LOCK_MS: i64 = 24 * 60 * 60 * 1000;

/// What a person needs to add the account to an authenticator app.
pub struct Enrolment {
    /// Base32, to type by hand.
    pub secret: String,
    pub uri: String,
    /// Modules along one side of the QR code.
    pub qr_size: usize,
    /// SVG path data for the dark modules, one unit to a module.
    pub qr_path: String,
}

/// Which kind of second factor was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Factor {
    Authenticator,
    RecoveryCode,
}

#[derive(Debug)]
pub enum Refusal {
    Wrong,
    /// Too many wrong codes. Recovery codes still work.
    Locked,
    /// Sealed with a key this server no longer has.
    Unreadable,
}

#[derive(FromRow)]
struct Stored {
    secret: Vec<u8>,
    last_step: i64,
    failed_codes: i64,
    locked_until: i64,
}

fn owner(user_id: &str) -> String {
    format!("totp:{user_id}")
}

/// People copy codes with the spaces and dashes they are shown with.
fn normalise(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_ascii_lowercase()
}

fn is_authenticator_code(code: &str) -> bool {
    code.len() == totp::DIGITS && code.bytes().all(|b| b.is_ascii_digit())
}

fn recovery_hash(code: &str) -> String {
    blake3::hash(code.as_bytes()).to_hex().to_string()
}

/// Eighty random bits, in groups of four that are easy to copy.
fn recovery_code() -> Result<String> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(AppError::internal)?;
    Ok(totp::base32(&bytes).to_ascii_lowercase())
}

fn grouped(code: &str) -> String {
    code.as_bytes().chunks(4).map(String::from_utf8_lossy).collect::<Vec<_>>().join("-")
}

fn lock_ms(failures: i64) -> i64 {
    let doublings = (failures / TRIES - 1).clamp(0, 16);
    (FIRST_LOCK_MS << doublings).min(LONGEST_LOCK_MS)
}

fn qr_path(text: &str) -> Result<(usize, String)> {
    let code = QrCode::new(text.as_bytes()).map_err(AppError::internal)?;
    let width = code.width();
    let path = code
        .to_colors()
        .iter()
        .enumerate()
        .filter(|(_, colour)| **colour == Color::Dark)
        .map(|(i, _)| format!("M{} {}h1v1h-1z", i % width, i / width))
        .collect();
    Ok((width, path))
}

fn already_on() -> AppError {
    AppError::conflict("two_factor_on", "Two-step sign-in is already on for this account.")
}

fn not_on() -> AppError {
    AppError::conflict("two_factor_off", "Two-step sign-in is not on for this account.")
}

impl Refusal {
    /// For someone already signed in, who must not be taken for signed out.
    pub(super) fn when_signed_in(self) -> AppError {
        match self {
            Self::Wrong => AppError::invalid(
                "wrong_code",
                "That code isn't right, or it has been used. Wait for the next one and try again.",
            ),
            Self::Locked => AppError::too_many_codes(),
            Self::Unreadable => AppError::unreadable_authenticator(),
        }
    }
}

impl Auth {
    pub async fn two_factor_enabled(&self, user_id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM totp WHERE user_id = ? AND confirmed_at IS NOT NULL)",
        )
        .bind(user_id)
        .fetch_one(&self.db.read)
        .await?)
    }

    pub async fn recovery_codes_left(&self, user_id: &str) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM recovery_codes WHERE user_id = ?")
            .bind(user_id)
            .fetch_one(&self.db.read)
            .await?)
    }

    /// Makes a new secret. Sign-in does not change until a code from it is confirmed.
    pub async fn begin_enrolment(
        &self,
        viewer: &Viewer,
        password: &str,
        client: &ClientInfo,
    ) -> Result<Enrolment> {
        self.confirm_password(viewer, password, client).await?;
        let mut secret = [0u8; 20];
        getrandom::fill(&mut secret).map_err(AppError::internal)?;
        let sealed = self.secrets.seal(&secret, &owner(&viewer.user_id)).map_err(AppError::internal)?;
        let saved = sqlx::query(
            "INSERT INTO totp (user_id, secret, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (user_id) DO UPDATE SET secret = ?2, created_at = ?3 WHERE confirmed_at IS NULL",
        )
        .bind(&viewer.user_id)
        .bind(sealed)
        .bind(now_ms())
        .execute(&self.db.write)
        .await?;
        if saved.rows_affected() == 0 {
            return Err(already_on());
        }
        let secret = totp::base32(&secret);
        let uri = totp::uri(&secret, &viewer.username);
        let (qr_size, qr_path) = qr_path(&uri)?;
        Ok(Enrolment { secret, uri, qr_size, qr_path })
    }

    /// Turns two-step sign-in on, signs out other devices and returns the recovery codes,
    /// which can't be read again.
    pub async fn confirm_enrolment(
        &self,
        viewer: &Viewer,
        code: &str,
        client: &ClientInfo,
    ) -> Result<Vec<String>> {
        if !self.limiter.allows(client.ip, &viewer.username) {
            return Err(AppError::too_many_attempts());
        }
        let expired = || {
            AppError::conflict("enrolment_expired", "Setting up took too long. Start again for a new code.")
        };
        let mut tx = self.db.write.begin().await?;
        let pending: Option<(Vec<u8>, Option<i64>, i64)> =
            sqlx::query_as("SELECT secret, confirmed_at, created_at FROM totp WHERE user_id = ?")
                .bind(&viewer.user_id)
                .fetch_optional(&mut *tx)
                .await?;
        let now = now_ms();
        let secret = match pending {
            Some((_, Some(_), _)) => return Err(already_on()),
            Some((sealed, None, created)) if now - created < ENROLMENT_MS => {
                self.secrets.open(&sealed, &owner(&viewer.user_id)).ok_or_else(expired)?
            }
            _ => return Err(expired()),
        };
        let Some(step) = totp::matching_step(&secret, &normalise(code), now / 1000, 0) else {
            self.limiter.record_failure(client.ip, &viewer.username);
            return Err(AppError::invalid(
                "wrong_code",
                "That code isn't right. Check that your device's clock is correct, then type the newest code.",
            ));
        };
        sqlx::query("UPDATE totp SET confirmed_at = ?, last_step = ? WHERE user_id = ?")
            .bind(now)
            .bind(step)
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        let codes = replace_recovery_codes(&mut tx, &viewer.user_id).await?;
        // They were signed in with a password alone.
        sqlx::query(
            "UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL AND id <> ?",
        )
        .bind(now)
        .bind(&viewer.user_id)
        .bind(&viewer.session_id)
        .execute(&mut *tx)
        .await?;
        // These need no second step either, so none made before this may stay.
        sqlx::query("DELETE FROM app_passwords WHERE user_id = ?")
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        // Nor may a passkey made with the password alone. An account with no password has
        // nothing else it could have been made with, and may have no other way in.
        sqlx::query(
            "DELETE FROM passkeys WHERE user_id = ?1
             AND (SELECT password_hash FROM users WHERE id = ?1) <> ?2",
        )
        .bind(&viewer.user_id)
        .bind(NO_PASSWORD)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM api_keys WHERE user_id = ?").bind(&viewer.user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "two_factor.enabled", None, Some(client)).await;
        Ok(codes)
    }

    /// Replaces the recovery codes, after the password and a code.
    pub async fn renew_recovery_codes(
        &self,
        viewer: &Viewer,
        password: &str,
        code: &str,
        client: &ClientInfo,
    ) -> Result<Vec<String>> {
        self.reauthenticate(viewer, password, code, client).await?;
        let mut tx = self.db.write.begin().await?;
        let codes = replace_recovery_codes(&mut tx, &viewer.user_id).await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "two_factor.recovery_renewed", None, Some(client)).await;
        Ok(codes)
    }

    /// Turns two-step sign-in off, after the password and a code.
    pub async fn disable_two_factor(
        &self,
        viewer: &Viewer,
        password: &str,
        code: &str,
        client: &ClientInfo,
    ) -> Result<()> {
        self.reauthenticate(viewer, password, code, client).await?;
        sqlx::query("DELETE FROM totp WHERE user_id = ?")
            .bind(&viewer.user_id)
            .execute(&self.db.write)
            .await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "two_factor.disabled", None, Some(client)).await;
        Ok(())
    }

    /// Removes someone's second factor without a code, for an administrator or the person
    /// at the command line, and signs that account out. False if there was none.
    pub async fn reset_two_factor(
        &self,
        user_id: &str,
        actor: Option<(&str, &str)>,
        client: Option<&ClientInfo>,
    ) -> Result<bool> {
        let mut tx = self.db.write.begin().await?;
        let removed: Option<Option<i64>> =
            sqlx::query_scalar("DELETE FROM totp WHERE user_id = ? RETURNING confirmed_at")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;
        if removed.flatten().is_none() {
            tx.commit().await?;
            return Ok(false);
        }
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL")
            .bind(now_ms())
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        // One may have been made by whoever is being shut out.
        sqlx::query("DELETE FROM app_passwords WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM api_keys WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        audit::record(&self.db, actor, "two_factor.reset", Some(user_id), client).await;
        Ok(true)
    }

    async fn reauthenticate(
        &self,
        viewer: &Viewer,
        password: &str,
        code: &str,
        client: &ClientInfo,
    ) -> Result<()> {
        if !self.two_factor_enabled(&viewer.user_id).await? {
            return Err(not_on());
        }
        self.confirm_password(viewer, password, client).await?;
        match self.use_code(&viewer.user_id, code).await? {
            Ok(_) => Ok(()),
            Err(refusal) => {
                self.limiter.record_failure(client.ip, &viewer.username);
                Err(refusal.when_signed_in())
            }
        }
    }

    /// Accepts a code once. The single writer connection makes checking and using it one
    /// step, so two requests can't both spend it.
    pub(super) async fn use_code(
        &self,
        user_id: &str,
        code: &str,
    ) -> Result<std::result::Result<Factor, Refusal>> {
        let code = normalise(code);
        let mut tx = self.db.write.begin().await?;
        let stored: Option<Stored> = sqlx::query_as(
            "SELECT secret, last_step, failed_codes, locked_until FROM totp
             WHERE user_id = ? AND confirmed_at IS NOT NULL",
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(stored) = stored else { return Ok(Err(Refusal::Wrong)) };
        let now = now_ms();
        let (factor, step) = if is_authenticator_code(&code) {
            if stored.locked_until > now {
                return Ok(Err(Refusal::Locked));
            }
            let Some(secret) = self.secrets.open(&stored.secret, &owner(user_id)) else {
                tracing::error!("a two-step secret can't be read; secrets.key is missing or was replaced");
                return Ok(Err(Refusal::Unreadable));
            };
            let Some(step) = totp::matching_step(&secret, &code, now / 1000, stored.last_step) else {
                let failures = stored.failed_codes + 1;
                let locked = if failures % TRIES == 0 { now + lock_ms(failures) } else { 0 };
                sqlx::query("UPDATE totp SET failed_codes = ?, locked_until = ? WHERE user_id = ?")
                    .bind(failures)
                    .bind(locked)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                return Ok(Err(Refusal::Wrong));
            };
            (Factor::Authenticator, step)
        } else {
            // Too long to guess, so these keep working while authenticator codes are locked.
            let used = sqlx::query("DELETE FROM recovery_codes WHERE user_id = ? AND code_hash = ?")
                .bind(user_id)
                .bind(recovery_hash(&code))
                .execute(&mut *tx)
                .await?;
            if used.rows_affected() == 0 {
                return Ok(Err(Refusal::Wrong));
            }
            (Factor::RecoveryCode, stored.last_step)
        };
        sqlx::query("UPDATE totp SET last_step = ?, failed_codes = 0, locked_until = 0 WHERE user_id = ?")
            .bind(step)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Ok(factor))
    }
}

async fn replace_recovery_codes(conn: &mut sqlx::SqliteConnection, user_id: &str) -> Result<Vec<String>> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let code = recovery_code()?;
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(user_id)
            .bind(recovery_hash(&code))
            .execute(&mut *conn)
            .await?;
        codes.push(grouped(&code));
    }
    Ok(codes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_grow_to_a_day() {
        assert_eq!(lock_ms(5), FIRST_LOCK_MS);
        assert_eq!(lock_ms(10), 2 * FIRST_LOCK_MS);
        assert_eq!(lock_ms(5_000), LONGEST_LOCK_MS);
    }

    #[test]
    fn codes_are_read_however_they_were_typed() {
        assert_eq!(normalise(" 123 456 "), "123456");
        assert_eq!(normalise("ABCD-efgh-2345-6723"), "abcdefgh23456723");
        assert_eq!(grouped("abcdefgh23456723"), "abcd-efgh-2345-6723");
        assert_eq!(recovery_code().ok().map(|c| c.len()), Some(16));
    }
}
