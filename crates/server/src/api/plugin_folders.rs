//! A library's folder that a storage plugin offers.

use axum::extract::State;
use serde::Deserialize;
use shelfphonic_storage::StorageProvider;
use utoipa::ToSchema;

use super::libraries::{Library, load_one};
use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::extract::{Admin, ClientInfo};
use crate::db::{self, Conn, new_id, now_ms};
use crate::error::{AppError, ErrorBody, Result};
use crate::plugins::path_key;
use crate::plugins::{Permission, Status};

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPluginFolder {
    /// A storage plugin that is on.
    plugin: String,
    /// The folder in what it offers, such as `books/audio`. All of it if left empty.
    #[serde(default)]
    folder: String,
}

/// A plugin folder that was shown to work.
pub(super) struct CheckedFolder {
    plugin_id: String,
    folder: String,
    /// How it is shown, and what makes it the same folder as another.
    path: String,
}

fn unusable(reason: impl std::fmt::Display) -> AppError {
    AppError::invalid("plugin_folder_unreachable", format!("The folder can't be used: {reason}."))
}

/// Asks the plugin, to see that the folder is there.
pub(super) async fn check(app: &Shared, new: &NewPluginFolder) -> Result<CheckedFolder> {
    let folder = new.folder.trim().trim_matches('/').to_owned();
    if !folder.is_empty() && path_key(&folder).is_none() || folder.len() > 1024 {
        return Err(AppError::invalid("invalid_folder", "Enter a folder such as books/audio, or nothing."));
    }
    let plugin = app.plugins.get(&new.plugin).await?;
    if plugin.status != Status::On || !plugin.permissions.contains(&Permission::StorageRead) {
        return Err(AppError::conflict("plugin_off", "That plugin is not ready to hold a library."));
    }
    app.storage.plugin_folder(&new.plugin, &folder).health().await.map_err(unusable)?;
    let path = format!("plugin://{}/{folder}", plugin.plugin_key).trim_end_matches('/').to_owned();
    Ok(CheckedFolder { plugin_id: new.plugin.clone(), folder, path })
}

pub(super) async fn insert(tx: &mut Conn, library_id: &str, folder: &CheckedFolder) -> Result<()> {
    let id = new_id();
    db::query(
        "INSERT INTO storage_locations (id, library_id, provider, path, created_at)
         VALUES (?, ?, 'plugin', ?, ?)",
    )
    .bind(&id)
    .bind(library_id)
    .bind(&folder.path)
    .bind(now_ms())
    .execute(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::conflict("plugin_folder_added", "That folder is already part of this library.")
        }
        _ => e.into(),
    })?;
    db::query("INSERT INTO plugin_locations (location_id, plugin_id, folder) VALUES (?, ?, ?)")
        .bind(&id)
        .bind(&folder.plugin_id)
        .bind(&folder.folder)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Add a folder of a storage plugin to a library and scan it
#[utoipa::path(post, path = "/libraries/{id}/plugin-folder", tag = "libraries", params(("id" = String, Path)),
    request_body = NewPluginFolder,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn add_plugin_folder(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<NewPluginFolder>,
) -> Result<Private<Library>> {
    load_one(&app, &admin, &id).await?;
    let folder = check(&app, &body).await?;
    let mut tx = app.db.write.begin().await?;
    insert(&mut tx, &id, &folder).await?;
    tx.commit().await?;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    let actor = Some((admin.user_id.as_str(), admin.username.as_str()));
    audit::record(&app.db, actor, "storage.added", Some(&id), Some(&client)).await;
    load_one(&app, &admin, &id).await
}
