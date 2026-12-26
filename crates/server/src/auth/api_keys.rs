//! Keys for scripts. A key acts for its owner on parts of the native API, never with more
//! than the owner has now, and never on anything that decides who may sign in. See ADR 0032.

use crate::db;
use axum::http::Method;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use super::extract::ClientInfo;
use super::{Auth, Viewer, random_token, token_hash};
use crate::audit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, Result};

/// Tells a key apart from an access token, and helps tools that look for leaked secrets.
pub const PREFIX: &str = "shp_";
const PER_USER: i64 = 50;
const MAX_NAME: usize = 100;
pub const MAX_DAYS: u32 = 3650;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The parts of `/api/v1` a key reaches, by their first segment. A part that isn't here is
/// refused, so that a new one is closed to keys until somebody decides otherwise.
const OPEN_TO_KEYS: &[&str] = &[
    "annotations",
    "audio-jobs",
    "authors",
    "content",
    "editions",
    "episodes",
    "files",
    "genres",
    "home",
    "goals",
    "jobs",
    "languages",
    "libraries",
    "listening",
    "lists",
    "matching",
    "metadata",
    "narrators",
    "podcast-listening",
    "podcasts",
    "requests",
    "series",
    "smart-collections",
    "statistics",
    "streams",
    "system",
    "works",
];

/// Whether a key may be used on a route, given as the router matched it.
pub fn reaches(route: &str) -> bool {
    let Some(route) = route.strip_prefix("/api/v1/") else { return false };
    // Who the key belongs to, and nothing else about signing in.
    route == "auth/me" || route.split('/').next().is_some_and(|part| OPEN_TO_KEYS.contains(&part))
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct ApiKey {
    pub id: String,
    /// What its owner calls it.
    pub name: String,
    /// Only reads.
    pub read_only: bool,
    pub created_at: i64,
    /// Null if it lasts until it is revoked.
    pub expires_at: Option<i64>,
    /// Null until it has been used. Kept to within a minute.
    pub last_used_at: Option<i64>,
}

pub struct NewKey<'a> {
    pub name: &'a str,
    pub read_only: bool,
    pub expires_in_days: Option<u32>,
    pub current_password: &'a str,
    pub code: Option<&'a str>,
}

impl Auth {
    pub async fn api_keys(&self, viewer: &Viewer) -> Result<Vec<ApiKey>> {
        Ok(db::query_as(
            "SELECT id, name, read_only, created_at, expires_at, last_used_at FROM api_keys
             WHERE user_id = ? ORDER BY created_at DESC, id DESC",
        )
        .bind(&viewer.user_id)
        .fetch_all(&self.db.read)
        .await?)
    }

    /// Returns the new entry and the key itself, which is never available again. Asks for
    /// the password, and a code where there is one: a key outlasts the session making it.
    pub async fn create_api_key(
        &self,
        viewer: &Viewer,
        new: NewKey<'_>,
        client: &ClientInfo,
    ) -> Result<(ApiKey, String)> {
        let name = new.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            return Err(AppError::invalid("invalid_name", "Give it a name of up to 100 characters."));
        }
        if new.expires_in_days.is_some_and(|days| !(1..=MAX_DAYS).contains(&days)) {
            return Err(AppError::invalid("invalid_expiry", "Choose between 1 and 3650 days."));
        }
        self.prove(viewer, new.current_password, new.code, client).await?;
        let (id, key, now) = (new_id(), format!("{PREFIX}{}", random_token()?), now_ms());
        let expires_at = new.expires_in_days.map(|days| now + i64::from(days) * DAY_MS);
        let added = db::query(
            "INSERT INTO api_keys (id, user_id, name, hash, read_only, passkey_id, created_at, expires_at)
             SELECT ?1, ?2, ?3, ?4, ?5,
                    (SELECT substr(signed_in_with, 9) FROM sessions
                     WHERE id = ?6 AND signed_in_with LIKE 'passkey:%'),
                    ?7, ?8
             WHERE (SELECT COUNT(*) FROM api_keys WHERE user_id = ?2) < ?9
               -- Checking the password takes a while. Nothing is made if the account was
               -- reset or turned off meanwhile.
               AND EXISTS (SELECT 1 FROM sessions s JOIN usable_accounts u ON u.id = s.user_id
                           WHERE s.id = ?6 AND s.revoked_at IS NULL)",
        )
        .bind(&id)
        .bind(&viewer.user_id)
        .bind(name)
        .bind(token_hash(&key))
        .bind(new.read_only)
        .bind(&viewer.session_id)
        .bind(now)
        .bind(expires_at)
        .bind(PER_USER)
        .execute(&self.db.write)
        .await?;
        if added.rows_affected() == 0 {
            let held: i64 = db::query_scalar("SELECT COUNT(*) FROM api_keys WHERE user_id = ?")
                .bind(&viewer.user_id)
                .fetch_one(&self.db.read)
                .await?;
            if held < PER_USER {
                return Err(AppError::unauthorized());
            }
            return Err(AppError::conflict(
                "too_many_api_keys",
                "You have 50 API keys. Revoke one you no longer use first.",
            ));
        }
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "api_key.created", Some(&id), Some(client)).await;
        let entry = ApiKey {
            id,
            name: name.to_owned(),
            read_only: new.read_only,
            created_at: now,
            expires_at,
            last_used_at: None,
        };
        Ok((entry, key))
    }

    /// False if the caller has no such key.
    pub async fn revoke_api_key(&self, viewer: &Viewer, id: &str, client: &ClientInfo) -> Result<bool> {
        let done = db::query("DELETE FROM api_keys WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(&viewer.user_id)
            .execute(&self.db.write)
            .await?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        let actor = Some((viewer.user_id.as_str(), viewer.username.as_str()));
        audit::record(&self.db, actor, "api_key.revoked", Some(id), Some(client)).await;
        Ok(true)
    }

    /// The person a request made with a key acts for, if that key may make this request.
    pub async fn authenticate_key(&self, key: &str, method: &Method, route: &str) -> Result<Viewer> {
        #[derive(FromRow)]
        struct Row {
            #[sqlx(flatten)]
            viewer: Viewer,
            key_id: String,
            key_read_only: bool,
            key_used_at: Option<i64>,
        }
        let now = now_ms();
        let row: Row = db::query_as(
            "SELECT u.id AS user_id, u.username, u.role, '' AS session_id, u.created_at,
                    u.can_download, u.can_edit, u.all_libraries, u.can_manage_podcasts, u.can_add_books,
                    u.max_streams, u.max_age_rating, u.allow_unrated,
                    CAST(0 AS BIGINT) AS last_used_at, CAST(0 AS BIGINT) AS rotated_at, TRUE AS rotation_seen,
                    ?3 AND u.role = 'admin'
                        AND NOT EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL)
                        AND NOT EXISTS (SELECT 1 FROM passkeys WHERE user_id = u.id AND id = k.passkey_id)
                        AS held_back,
                    k.id AS key_id, k.read_only AS key_read_only, k.last_used_at AS key_used_at
             FROM api_keys k JOIN usable_accounts u ON u.id = k.user_id
             WHERE k.hash = ?1 AND (k.expires_at IS NULL OR k.expires_at > ?2)",
        )
        .bind(token_hash(key))
        .bind(now)
        .bind(self.admins_need_two_factor)
        .fetch_optional(&self.db.read)
        .await?
        .ok_or_else(AppError::unauthorized)?;
        if !reaches(route) {
            return Err(AppError::refused_key(
                "api_key_not_allowed",
                "API keys can't be used for this. Sign in instead.",
            ));
        }
        if row.key_read_only && !matches!(*method, Method::GET | Method::HEAD) {
            return Err(AppError::refused_key("api_key_read_only", "This API key can only read."));
        }
        if row.key_used_at.is_none_or(|at| now - at > 60_000) {
            db::query("UPDATE api_keys SET last_used_at = ? WHERE id = ?")
                .bind(now)
                .bind(&row.key_id)
                .execute(&self.db.write)
                .await?;
        }
        Ok(row.viewer)
    }
}
