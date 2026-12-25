//! Passkeys (WebAuthn): adding, naming and removing them, and signing in with one instead
//! of a username and password. The checks are webauthn-rs's. See ADR 0016.

use serde::Serialize;
use sqlx::FromRow;
use url::{Host, Url};
use utoipa::ToSchema;
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, DiscoverableKey, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential,
};
use webauthn_rs::{Webauthn, WebauthnBuilder};
use webauthn_rs_proto::ResidentKeyRequirement;

use super::extract::ClientInfo;
use super::{Auth, IssuedTokens, NO_PASSWORD, Proof, Viewer};
use crate::audit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};

const PER_USER: i64 = 20;
const MAX_NAME: usize = 100;

/// A passkey as its owner sees it.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct PasskeyInfo {
    pub id: String,
    /// What its owner calls it.
    pub name: String,
    pub created_at: i64,
    /// Null until it has signed someone in.
    pub last_used_at: Option<i64>,
}

pub struct Registration {
    user_id: String,
    session_id: String,
    state: PasskeyRegistration,
}

pub type SignIn = DiscoverableAuthentication;

/// Browsers offer passkeys only to a name, over https, or on this computer. `None` where
/// the public address is not such a place.
pub fn relying_party(public: &Url) -> Option<Webauthn> {
    let Some(Host::Domain(host)) = public.host() else { return None };
    let local = host == "localhost" || host.ends_with(".localhost");
    if public.scheme() != "https" && !local {
        return None;
    }
    WebauthnBuilder::new(host, public).ok()?.rp_name("Shelfphonic").build().ok()
}

fn unavailable() -> AppError {
    AppError::conflict(
        "passkeys_unavailable",
        "Passkeys aren't available on this server. They need SHELFPHONIC_PUBLIC_URL set to the \
         https address people use.",
    )
}

fn expired() -> AppError {
    AppError::conflict("ceremony_expired", "That took too long. Try again.")
}

fn refused() -> AppError {
    AppError::refused("passkey_refused", "That passkey didn't work. Try again, or sign in another way.")
}

fn not_found() -> AppError {
    AppError::not_found("passkey_not_found", "That passkey is already gone.")
}

fn check_name(raw: &str) -> Result<&str> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(AppError::invalid("invalid_name", "Give it a name of up to 100 characters."));
    }
    Ok(name)
}

impl Auth {
    fn webauthn(&self) -> Result<&Webauthn> {
        self.webauthn.as_ref().ok_or_else(unavailable)
    }

    /// Whether this server can use passkeys at all.
    pub fn passkeys_available(&self) -> bool {
        self.webauthn.is_some()
    }

    pub async fn passkeys(&self, user_id: &str) -> Result<Vec<PasskeyInfo>> {
        Ok(sqlx::query_as(
            "SELECT id, name, created_at, last_used_at FROM passkeys WHERE user_id = ?
             ORDER BY created_at, id",
        )
        .bind(user_id)
        .fetch_all(&self.db.read)
        .await?)
    }

    /// The options the browser needs to make a passkey. Asks for the password (and a code),
    /// so that a borrowed session cannot leave a lasting way in.
    pub async fn begin_passkey(
        &self,
        viewer: &Viewer,
        password: &str,
        code: Option<&str>,
        client: &ClientInfo,
    ) -> Result<(String, serde_json::Value)> {
        let webauthn = self.webauthn()?;
        self.prove(viewer, password, code, client).await?;
        let existing: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT credential_id FROM passkeys WHERE user_id = ?")
                .bind(&viewer.user_id)
                .fetch_all(&self.db.read)
                .await?;
        if existing.len() as i64 >= PER_USER {
            return Err(too_many());
        }
        let user = Uuid::parse_str(&viewer.user_id).map_err(AppError::internal)?;
        let (mut options, state) = webauthn
            .start_passkey_registration(
                user,
                &viewer.username,
                &viewer.username,
                Some(existing.into_iter().collect()),
            )
            .map_err(AppError::internal)?;
        // Signing in without typing a name needs a passkey the authenticator can find by
        // itself, which the library does not ask for.
        if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
            selection.resident_key = Some(ResidentKeyRequirement::Required);
            selection.require_resident_key = true;
        }
        let registration =
            Registration { user_id: viewer.user_id.clone(), session_id: viewer.session_id.clone(), state };
        let ceremony = self.registrations.insert(client.ip, registration)?;
        Ok((ceremony, serde_json::to_value(options.public_key).map_err(AppError::internal)?))
    }

    /// Checks what the browser made and keeps the passkey.
    pub async fn finish_passkey(
        &self,
        viewer: &Viewer,
        ceremony: &str,
        name: &str,
        credential: &RegisterPublicKeyCredential,
        client: &ClientInfo,
    ) -> Result<PasskeyInfo> {
        let webauthn = self.webauthn()?;
        let name = check_name(name)?;
        let started = self
            .registrations
            .take(ceremony)
            .filter(|r| r.user_id == viewer.user_id && r.session_id == viewer.session_id)
            .ok_or_else(expired)?;
        let passkey = webauthn.finish_passkey_registration(credential, &started.state).map_err(|error| {
            tracing::debug!(%error, "a new passkey was refused");
            AppError::invalid(
                "passkey_invalid",
                "The server couldn't accept that passkey. It must be able to check who you are, with a \
                 PIN, fingerprint or face.",
            )
        })?;
        let (id, now) = (new_id(), now_ms());
        let added = sqlx::query(
            "INSERT INTO passkeys (id, user_id, name, credential_id, credential, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE (SELECT COUNT(*) FROM passkeys WHERE user_id = ?2) < ?7",
        )
        .bind(&id)
        .bind(&viewer.user_id)
        .bind(name)
        .bind(passkey.cred_id().as_slice())
        .bind(serde_json::to_string(&passkey).map_err(AppError::internal)?)
        .bind(now)
        .bind(PER_USER)
        .execute(&self.db.write)
        .await
        .map_err(|error| match &error {
            sqlx::Error::Database(e) if e.is_unique_violation() => {
                AppError::conflict("passkey_taken", "That passkey is already on an account here.")
            }
            _ => error.into(),
        })?;
        if added.rows_affected() == 0 {
            return Err(too_many());
        }
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "passkey.added", Some(&id), Some(client)).await;
        Ok(PasskeyInfo { id, name: name.to_owned(), created_at: now, last_used_at: None })
    }

    pub async fn rename_passkey(&self, viewer: &Viewer, id: &str, name: &str) -> Result<()> {
        let done = sqlx::query("UPDATE passkeys SET name = ? WHERE id = ? AND user_id = ?")
            .bind(check_name(name)?)
            .bind(id)
            .bind(&viewer.user_id)
            .execute(&self.db.write)
            .await?;
        if done.rows_affected() == 0 { Err(not_found()) } else { Ok(()) }
    }

    /// Removes one of the caller's passkeys, unless that would leave no way to sign in.
    pub async fn remove_passkey(&self, viewer: &Viewer, id: &str, client: &ClientInfo) -> Result<()> {
        let mut tx = self.db.write.begin().await?;
        let done = sqlx::query("DELETE FROM passkeys WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(&viewer.user_id)
            .execute(&mut *tx)
            .await?;
        if done.rows_affected() == 0 {
            return Err(not_found());
        }
        self.require_a_way_in(&mut tx, &viewer.user_id).await?;
        self.end_sessions_from(&mut tx, viewer, &format!("passkey:{id}")).await?;
        // A key made while signed in with it would outlive it.
        sqlx::query("DELETE FROM api_keys WHERE user_id = ?").bind(&viewer.user_id).execute(&mut *tx).await?;
        tx.commit().await?;
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "passkey.removed", Some(id), Some(client)).await;
        Ok(())
    }

    /// Refuses, before it is committed, a change after which the account could not be
    /// signed in to.
    pub(super) async fn require_a_way_in(
        &self,
        conn: &mut sqlx::SqliteConnection,
        user_id: &str,
    ) -> Result<()> {
        let remains: bool = sqlx::query_scalar(
            "SELECT password_hash <> ?2
                 OR (?3 AND EXISTS (SELECT 1 FROM passkeys WHERE user_id = ?1))
                 OR EXISTS (SELECT 1 FROM oidc_links l JOIN oidc_provider p
                            ON p.issuer = l.issuer AND p.enabled WHERE l.user_id = ?1)
             FROM users WHERE id = ?1",
        )
        .bind(user_id)
        .bind(NO_PASSWORD)
        .bind(self.passkeys_available())
        .fetch_one(conn)
        .await?;
        if remains {
            Ok(())
        } else {
            Err(AppError::conflict(
                "last_sign_in_method",
                "That is the only way to sign in to this account. Set a password first.",
            ))
        }
    }

    /// The challenge for signing in. It names no account: the passkey does that.
    pub fn begin_passkey_sign_in(&self, client: &ClientInfo) -> Result<(String, serde_json::Value)> {
        let webauthn = self.webauthn()?;
        if !self.limiter.allows_client(client.ip) {
            return Err(AppError::too_many_attempts());
        }
        let (options, state) = webauthn.start_discoverable_authentication().map_err(AppError::internal)?;
        let ceremony = self.sign_ins.insert(client.ip, state)?;
        Ok((ceremony, serde_json::to_value(options.public_key).map_err(AppError::internal)?))
    }

    /// A passkey has checked who holds it, so no code is asked for as well.
    pub async fn finish_passkey_sign_in(
        &self,
        ceremony: &str,
        credential: &PublicKeyCredential,
        client: &ClientInfo,
    ) -> Result<IssuedTokens> {
        #[derive(FromRow)]
        struct Row {
            id: String,
            user_id: String,
            username: String,
            is_active: bool,
            credential: String,
        }
        let webauthn = self.webauthn()?;
        if !self.limiter.allows_client(client.ip) {
            return Err(AppError::too_many_attempts());
        }
        let state = self.sign_ins.take(ceremony).ok_or_else(expired)?;
        let Ok((user, credential_id)) = webauthn.identify_discoverable_authentication(credential) else {
            return Err(self.refuse_client(client, refused()).await);
        };
        let row: Option<Row> = sqlx::query_as(
            "SELECT p.id, p.user_id, u.username,
                    EXISTS (SELECT 1 FROM usable_accounts a WHERE a.id = u.id) AS is_active, p.credential
             FROM passkeys p JOIN users u ON u.id = p.user_id
             WHERE p.credential_id = ? AND p.user_id = ?",
        )
        .bind(credential_id)
        .bind(user.to_string())
        .fetch_optional(&self.db.read)
        .await?;
        let Some(row) = row else { return Err(self.refuse_client(client, refused()).await) };
        let mut passkey: Passkey = serde_json::from_str(&row.credential).map_err(AppError::internal)?;
        let checked = webauthn.finish_discoverable_authentication_v2(
            credential,
            state,
            DiscoverableKey::from(&passkey),
        );
        let result = match checked {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(%error, passkey = %row.id, "a passkey sign-in was refused");
                return Err(self.refuse_client(client, refused()).await);
            }
        };
        if !row.is_active {
            return Err(self.refuse_client(client, AppError::account_off()).await);
        }
        passkey.update_credential(&result);
        // Only if nothing else used it meanwhile, so that its counter can't go backwards.
        let saved = sqlx::query(
            "UPDATE passkeys SET credential = ?, last_used_at = ? WHERE id = ? AND credential = ?",
        )
        .bind(serde_json::to_string(&passkey).map_err(AppError::internal)?)
        .bind(now_ms())
        .bind(&row.id)
        .bind(&row.credential)
        .execute(&self.db.write)
        .await?;
        if saved.rows_affected() == 0 {
            return Err(refused());
        }
        self.signed_in(&row.user_id, &row.username, "session.passkey_login", client).await;
        self.start_session(&row.user_id, client, Proof::Passkey(&row.id)).await
    }
}

fn too_many() -> AppError {
    AppError::conflict("too_many_passkeys", "You have 20 passkeys. Remove one you no longer use first.")
}
