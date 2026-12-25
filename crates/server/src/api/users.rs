use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::{FromRow, SqliteConnection};
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::extract::{Admin, ClientInfo};
use crate::auth::{Role, check_username};
use crate::db::{new_id, now_ms};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Serialize, ToSchema)]
pub struct User {
    #[serde(flatten)]
    account: Account,
    /// Libraries this account may see when `all_libraries` is false.
    library_ids: Vec<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
struct Account {
    id: String,
    username: String,
    role: Role,
    is_active: bool,
    can_download: bool,
    can_edit: bool,
    all_libraries: bool,
    /// Whether they may add podcasts and download episodes.
    can_manage_podcasts: bool,
    /// Whether they may add books from the sources that are on.
    can_add_books: bool,
    /// When the account stops working, in milliseconds. Null is never.
    expires_at: Option<i64>,
    /// How many things it may play at once. Null is no limit.
    max_streams: Option<i64>,
    /// The highest age rating it may see. Null is no limit.
    max_age_rating: Option<i64>,
    /// Whether, with such a limit, it sees books that have no rating.
    allow_unrated: bool,
    /// Whether signing in also asks for a code.
    two_factor: bool,
    /// How many passkeys they have.
    passkeys: i64,
    /// Whether their account is linked to the sign-in provider.
    provider_linked: bool,
    created_at: i64,
    last_seen_at: Option<i64>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewUser {
    username: String,
    #[schema(min_length = 10)]
    password: String,
    role: Role,
    can_download: bool,
    can_edit: bool,
    all_libraries: bool,
    #[serde(default)]
    can_manage_podcasts: bool,
    #[serde(default)]
    can_add_books: bool,
    #[serde(default)]
    library_ids: Vec<String>,
    /// When the account stops working, in milliseconds. Left out or null is never.
    #[serde(default)]
    expires_at: Option<i64>,
    #[serde(default)]
    #[schema(minimum = 1, maximum = 100)]
    max_streams: Option<i64>,
    #[serde(default)]
    #[schema(minimum = 0, maximum = 18)]
    max_age_rating: Option<i64>,
    #[serde(default)]
    allow_unrated: bool,
}

/// Tells an absent field (leave it) from an explicit null (clear it).
fn present<'de, D>(deserializer: D) -> std::result::Result<Option<Option<i64>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<i64>::deserialize(deserializer).map(Some)
}

fn check_limits(
    expires_at: Option<i64>,
    max_streams: Option<i64>,
    max_age_rating: Option<i64>,
) -> Result<()> {
    if expires_at.is_some_and(|at| at <= 0) {
        return Err(AppError::invalid("invalid_expiry", "That date doesn't look right."));
    }
    if max_streams.is_some_and(|most| !(1..=100).contains(&most)) {
        return Err(AppError::invalid("invalid_stream_limit", "Allow from 1 to 100 at once."));
    }
    if max_age_rating.is_some_and(|age| !(0..=18).contains(&age)) {
        return Err(AppError::invalid("invalid_age_rating", "An age rating is from 0 to 18."));
    }
    Ok(())
}

/// Fields left out stay as they are.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UserPatch {
    username: Option<String>,
    /// Signs the account out everywhere and revokes its app passwords and API keys.
    password: Option<String>,
    role: Option<Role>,
    is_active: Option<bool>,
    can_download: Option<bool>,
    can_edit: Option<bool>,
    all_libraries: Option<bool>,
    can_manage_podcasts: Option<bool>,
    can_add_books: Option<bool>,
    library_ids: Option<Vec<String>>,
    /// Null clears it.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    expires_at: Option<Option<i64>>,
    /// Null takes the limit off.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    max_streams: Option<Option<i64>>,
    /// Null takes the limit off.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<i64>)]
    max_age_rating: Option<Option<i64>>,
    allow_unrated: Option<bool>,
}

fn not_found() -> AppError {
    AppError::not_found("user_not_found", "That account does not exist.")
}

fn name_taken(error: sqlx::Error) -> AppError {
    match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            AppError::conflict("username_taken", "Another account already uses that username.")
        }
        _ => error.into(),
    }
}

async fn load(app: &Shared, id: Option<&str>) -> Result<Vec<User>> {
    let accounts: Vec<Account> = sqlx::query_as(
        "SELECT u.id, u.username, u.role, u.is_active, u.can_download, u.can_edit, u.all_libraries, u.can_manage_podcasts,
                u.can_add_books, u.expires_at, u.max_streams, u.max_age_rating, u.allow_unrated,
                EXISTS (SELECT 1 FROM totp WHERE user_id = u.id AND confirmed_at IS NOT NULL) AS two_factor,
                (SELECT COUNT(*) FROM passkeys WHERE user_id = u.id) AS passkeys,
                EXISTS (SELECT 1 FROM oidc_links WHERE user_id = u.id) AS provider_linked,
                u.created_at, (SELECT MAX(last_used_at) FROM sessions WHERE user_id = u.id) AS last_seen_at
         FROM users u WHERE ?1 IS NULL OR u.id = ?1 ORDER BY u.username",
    )
    .bind(id)
    .fetch_all(&app.db.write)
    .await?;
    let access: Vec<(String, String)> =
        sqlx::query_as("SELECT user_id, library_id FROM user_libraries").fetch_all(&app.db.write).await?;
    Ok(accounts
        .into_iter()
        .map(|account| User {
            library_ids: access.iter().filter(|a| a.0 == account.id).map(|a| a.1.clone()).collect(),
            account,
        })
        .collect())
}

async fn set_libraries(conn: &mut SqliteConnection, user_id: &str, ids: &[String]) -> Result<()> {
    sqlx::query("DELETE FROM user_libraries WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    for id in ids.iter().collect::<std::collections::BTreeSet<_>>() {
        let added = sqlx::query(
            "INSERT INTO user_libraries (user_id, library_id) SELECT ?, id FROM libraries WHERE id = ?",
        )
        .bind(user_id)
        .bind(id)
        .execute(&mut *conn)
        .await?;
        if added.rows_affected() == 0 {
            return Err(AppError::invalid("library_not_found", "One of those libraries does not exist."));
        }
    }
    Ok(())
}

/// Refuses a change that would leave nobody able to manage the server, now or later: an
/// administrator whose account is to expire does not count.
async fn require_an_admin(conn: &mut SqliteConnection) -> Result<()> {
    let remains: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE role = 'admin' AND is_active = 1 AND expires_at IS NULL)",
    )
    .fetch_one(conn)
    .await?;
    if remains {
        Ok(())
    } else {
        Err(AppError::conflict(
            "last_admin",
            "The server needs at least one active administrator whose account does not expire.",
        ))
    }
}

/// All accounts
#[utoipa::path(get, path = "/users", tag = "users", responses((status = 200, body = [User])))]
pub async fn list(State(app): State<Shared>, _: Admin) -> Result<Private<Vec<User>>> {
    load(&app, None).await.map(Private)
}

/// Create an account
#[utoipa::path(post, path = "/users", tag = "users", request_body = NewUser,
    responses((status = 200, body = User), (status = 409, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<NewUser>,
) -> Result<Private<User>> {
    let username = check_username(&body.username)?;
    check_limits(body.expires_at, body.max_streams, body.max_age_rating)?;
    let hash = app.auth.hash_password(&body.password).await?;
    let (id, now) = (new_id(), now_ms());
    let mut tx = app.db.write.begin().await?;
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, can_download, can_edit, all_libraries,
                            created_at, updated_at, can_manage_podcasts, can_add_books, expires_at,
                            max_streams, max_age_rating, allow_unrated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )
    .bind(&id)
    .bind(username)
    .bind(hash)
    .bind(body.role)
    .bind(body.can_download)
    .bind(body.can_edit)
    .bind(body.all_libraries)
    .bind(now)
    .bind(body.can_manage_podcasts)
    .bind(body.can_add_books)
    .bind(body.expires_at)
    .bind(body.max_streams)
    .bind(body.max_age_rating)
    .bind(body.allow_unrated)
    .execute(&mut *tx)
    .await
    .map_err(name_taken)?;
    crate::instance::check_users(&mut tx).await?;
    set_libraries(&mut tx, &id, &body.library_ids).await?;
    tx.commit().await?;
    audit::record(&app.db, Some((&admin.user_id, &admin.username)), "user.created", Some(&id), Some(&client))
        .await;
    load(&app, Some(&id)).await?.pop().map(Private).ok_or_else(not_found)
}

/// Change an account
#[utoipa::path(patch, path = "/users/{id}", tag = "users", params(("id" = String, Path)), request_body = UserPatch,
    responses((status = 200, body = User), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<UserPatch>,
) -> Result<Private<User>> {
    let username = body.username.as_deref().map(check_username).transpose()?;
    check_limits(body.expires_at.flatten(), body.max_streams.flatten(), body.max_age_rating.flatten())?;
    // Validated and hashed first, so a bad password changes nothing.
    let hash = match &body.password {
        Some(password) => Some(app.auth.hash_password(password).await?),
        None => None,
    };
    let now = now_ms();
    let mut tx = app.db.write.begin().await?;
    let updated = sqlx::query(
        "UPDATE users SET username = COALESCE(?2, username), role = COALESCE(?3, role),
           is_active = COALESCE(?4, is_active), can_download = COALESCE(?5, can_download),
           can_edit = COALESCE(?6, can_edit), all_libraries = COALESCE(?7, all_libraries),
           password_hash = COALESCE(?8, password_hash), updated_at = ?9,
           can_manage_podcasts = COALESCE(?10, can_manage_podcasts),
           can_add_books = COALESCE(?11, can_add_books),
           expires_at = CASE WHEN ?12 THEN ?13 ELSE expires_at END,
           max_streams = CASE WHEN ?14 THEN ?15 ELSE max_streams END,
           max_age_rating = CASE WHEN ?16 THEN ?17 ELSE max_age_rating END,
           allow_unrated = COALESCE(?18, allow_unrated)
         WHERE id = ?1",
    )
    .bind(&id)
    .bind(username)
    .bind(body.role)
    .bind(body.is_active)
    .bind(body.can_download)
    .bind(body.can_edit)
    .bind(body.all_libraries)
    .bind(&hash)
    .bind(now)
    .bind(body.can_manage_podcasts)
    .bind(body.can_add_books)
    .bind(body.expires_at.is_some())
    .bind(body.expires_at.flatten())
    .bind(body.max_streams.is_some())
    .bind(body.max_streams.flatten())
    .bind(body.max_age_rating.is_some())
    .bind(body.max_age_rating.flatten())
    .bind(body.allow_unrated)
    .execute(&mut *tx)
    .await
    .map_err(name_taken)?;
    if updated.rows_affected() == 0 {
        return Err(not_found());
    }
    require_an_admin(&mut tx).await?;
    if let Some(ids) = &body.library_ids {
        set_libraries(&mut tx, &id, ids).await?;
    }
    if hash.is_some() {
        sqlx::query("DELETE FROM app_passwords WHERE user_id = ?").bind(&id).execute(&mut *tx).await?;
    }
    // A password set for someone else may be to shut out whoever chose the recovery address.
    if hash.is_some() && id != admin.user_id {
        sqlx::query("DELETE FROM account_emails WHERE user_id = ?").bind(&id).execute(&mut *tx).await?;
    }
    if hash.is_some() || body.is_active == Some(false) {
        sqlx::query("DELETE FROM password_resets WHERE user_id = ?").bind(&id).execute(&mut *tx).await?;
    }
    if hash.is_some() || body.is_active == Some(false) {
        sqlx::query("DELETE FROM api_keys WHERE user_id = ?").bind(&id).execute(&mut *tx).await?;
    }
    if hash.is_some() || body.is_active == Some(false) {
        sqlx::query(
            "UPDATE sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL AND id <> ?",
        )
        .bind(now)
        .bind(&id)
        .bind(&admin.session_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    audit::record(&app.db, Some((&admin.user_id, &admin.username)), "user.updated", Some(&id), Some(&client))
        .await;
    load(&app, Some(&id)).await?.pop().map(Private).ok_or_else(not_found)
}

/// Delete an account
#[utoipa::path(delete, path = "/users/{id}", tag = "users", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn delete(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let mut tx = app.db.write.begin().await?;
    let deleted = sqlx::query("DELETE FROM users WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    if deleted.rows_affected() == 0 {
        return Err(not_found());
    }
    require_an_admin(&mut tx).await?;
    tx.commit().await?;
    audit::record(&app.db, Some((&admin.user_id, &admin.username)), "user.deleted", Some(&id), Some(&client))
        .await;
    Ok(StatusCode::NO_CONTENT)
}
