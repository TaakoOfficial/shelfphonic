//! Library folders on a WebDAV server.

use axum::extract::State;
use serde::Deserialize;
use shelfphonic_storage::{StorageProvider, WebDavConfig};
use utoipa::ToSchema;

use super::libraries::{Library, load_one};
use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::extract::{Admin, ClientInfo};
use crate::db::{new_id, now_ms};
use crate::error::{AppError, ErrorBody, Result};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewWebDav {
    /// The folder that holds the media, such as `https://cloud.example.com/dav/books`.
    address: String,
    /// Left empty, with the password, for a server that asks for neither.
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WebDavLogin {
    username: String,
    password: String,
}

/// A folder whose settings were shown to work.
pub struct CheckedWebDav {
    config: WebDavConfig,
    /// How it is shown, and what makes it the same folder as another.
    path: String,
}

fn unusable(reason: impl std::fmt::Display) -> AppError {
    AppError::invalid("webdav_unreachable", format!("The WebDAV folder can't be used: {reason}."))
}

/// Asks the server, to see whether these settings work.
async fn try_out(app: &Shared, config: &WebDavConfig) -> Result<()> {
    let storage = app.storage.try_out_webdav(config).map_err(unusable)?;
    storage.health().await.map_err(|error| match error {
        shelfphonic_storage::StorageError::Unavailable(reason) => unusable(reason),
        other => unusable(other),
    })
}

pub async fn check(app: &Shared, new: &NewWebDav) -> Result<CheckedWebDav> {
    let config = WebDavConfig {
        address: new.address.trim().to_owned(),
        // Kept as typed: a password may begin or end with a space.
        username: new.username.trim().to_owned(),
        password: new.password.clone(),
    };
    try_out(app, &config).await?;
    let path = shelfphonic_storage::Url::parse(&config.address)
        .map_err(unusable)?
        .as_str()
        .trim_end_matches('/')
        .to_owned();
    Ok(CheckedWebDav { config: WebDavConfig { address: path.clone(), ..config }, path })
}

pub async fn insert(
    app: &Shared,
    tx: &mut sqlx::SqliteConnection,
    library_id: &str,
    folder: &CheckedWebDav,
) -> Result<()> {
    let id = new_id();
    let credentials = app.storage.seal_login(&id, &folder.config).map_err(AppError::internal)?;
    sqlx::query(
        "INSERT INTO storage_locations (id, library_id, provider, path, created_at)
         VALUES (?, ?, 'webdav', ?, ?)",
    )
    .bind(&id)
    .bind(library_id)
    .bind(&folder.path)
    .bind(now_ms())
    .execute(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::conflict("webdav_added", "That WebDAV folder is already part of this library.")
        }
        _ => e.into(),
    })?;
    sqlx::query("INSERT INTO webdav_locations (location_id, address, credentials) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(&folder.config.address)
        .bind(credentials)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Add a folder on a WebDAV server to a library and scan it
#[utoipa::path(post, path = "/libraries/{id}/webdav", tag = "libraries", params(("id" = String, Path)),
    request_body = NewWebDav,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn add_webdav(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<NewWebDav>,
) -> Result<Private<Library>> {
    load_one(&app, &admin, &id).await?;
    let folder = check(&app, &body).await?;
    let mut tx = app.db.write.begin().await?;
    insert(&app, &mut tx, &id, &folder).await?;
    tx.commit().await?;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "storage.added",
        Some(&id),
        Some(&client),
    )
    .await;
    load_one(&app, &admin, &id).await
}

/// Replace the sign-in for a WebDAV folder, after checking that the new one works
#[utoipa::path(put, path = "/libraries/{id}/locations/{location_id}/login", tag = "libraries",
    params(("id" = String, Path), ("location_id" = String, Path)), request_body = WebDavLogin,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn set_login(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path((id, location_id)): Path<(String, String)>,
    Body(body): Body<WebDavLogin>,
) -> Result<Private<Library>> {
    let missing = || AppError::not_found("location_not_found", "That folder isn't part of this library.");
    let ours: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM storage_locations WHERE id = ? AND library_id = ?)")
            .bind(&location_id)
            .bind(&id)
            .fetch_one(&app.db.read)
            .await?;
    let (saved, _) = app
        .storage
        .webdav_settings(&app.db.read, &location_id)
        .await?
        .filter(|_| ours)
        .ok_or_else(missing)?;
    let config = WebDavConfig { username: body.username.trim().to_owned(), password: body.password, ..saved };
    try_out(&app, &config).await?;
    let credentials = app.storage.seal_login(&location_id, &config).map_err(AppError::internal)?;
    sqlx::query("UPDATE webdav_locations SET credentials = ? WHERE location_id = ?")
        .bind(credentials)
        .bind(&location_id)
        .execute(&app.db.write)
        .await?;
    app.storage.reload(&location_id).await;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "storage.keys_changed",
        Some(&location_id),
        Some(&client),
    )
    .await;
    load_one(&app, &admin, &id).await
}
