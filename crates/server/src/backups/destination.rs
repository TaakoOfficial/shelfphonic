//! A WebDAV folder that gets the encrypted copies, set up by an administrator. The password
//! is sealed with `secrets.key`. The public key the copies are encrypted to stays in the
//! server's environment, so whoever changes the folder can't read what is sent there.
//! See docs/decisions/0031-backup-uploads.md.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use shelfphonic_storage::{Outbound, StorageProvider, WebDavConfig, WebDavStorage};
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::secrets::Secrets;
use crate::{App, db};

const SECRET_OWNER: &str = "backup-webdav-password";
const MAX_LINE: usize = 2000;

#[derive(FromRow)]
struct Row {
    address: String,
    username: String,
    password: Option<Vec<u8>>,
    prune: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BackupFolder {
    pub address: String,
    pub username: String,
    /// Whether a password is stored and can still be read.
    pub has_password: bool,
    /// Whether old copies are removed there.
    pub prune: bool,
    /// When the snapshot that the newest copy there holds was taken. Null until one was
    /// sent or found there since the server started.
    pub copied_at: Option<i64>,
    /// Why the last attempt since the server started failed.
    pub error: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BackupDestination {
    /// Whether the server is set to take scheduled snapshots and has a public key to encrypt
    /// them to. Without both, nothing can be sent.
    pub ready: bool,
    pub folder: Option<BackupFolder>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BackupFolderInput {
    /// The folder, which has to exist, such as `https://cloud.example.com/dav/backups`.
    #[schema(max_length = 2000)]
    pub address: String,
    /// Left empty, with the password, for a server that asks for neither.
    #[serde(default)]
    pub username: String,
    /// Leave out to keep the stored one, which is only done while the address and the user
    /// name stay as they are.
    #[serde(default)]
    pub password: Option<String>,
    pub prune: bool,
}

fn secrets(app: &App) -> anyhow::Result<Secrets> {
    Secrets::new(&app.config.secrets_key_path())
}

async fn row(app: &App) -> Result<Option<Row>> {
    Ok(db::query_as("SELECT address, username, password, prune FROM backup_webdav WHERE id = 1")
        .fetch_optional(&app.db.read)
        .await?)
}

fn ready(app: &App) -> bool {
    app.config.backup_interval_hours > 0 && app.config.backup_recipient().is_ok()
}

fn password_of(app: &App, row: &Row) -> Option<String> {
    String::from_utf8(secrets(app).ok()?.open(row.password.as_deref()?, SECRET_OWNER)?).ok()
}

fn unusable(reason: impl std::fmt::Display) -> AppError {
    AppError::invalid("webdav_unreachable", format!("The WebDAV folder can't be used: {reason}."))
}

/// The same rules as for a library's folder.
fn storage(app: &App, config: &WebDavConfig) -> anyhow::Result<WebDavStorage> {
    let outbound = Outbound::new(app.config.outbound_networks()?);
    Ok(WebDavStorage::new(config, &outbound)?)
}

/// The folder to send to, with whether old copies go. None if there is none.
pub(super) async fn open(app: &App) -> anyhow::Result<Option<(WebDavStorage, bool)>> {
    let Some(row) = row(app).await? else { return Ok(None) };
    let password = if row.password.is_some() {
        password_of(app, &row).ok_or_else(|| {
            anyhow::anyhow!("the stored WebDAV password can no longer be read; enter it again")
        })?
    } else {
        String::new()
    };
    let config = WebDavConfig { address: row.address, username: row.username, password };
    Ok(Some((storage(app, &config)?, row.prune)))
}

pub async fn get(app: &App) -> Result<BackupDestination> {
    let folder = row(app).await?.map(|row| {
        let at = app.backups.webdav_ms.load(Ordering::Relaxed);
        BackupFolder {
            has_password: password_of(app, &row).is_some(),
            copied_at: (at > 0).then_some(at),
            error: app.backups.webdav_error.lock().unwrap_or_else(PoisonError::into_inner).clone(),
            address: row.address,
            username: row.username,
            prune: row.prune,
        }
    });
    Ok(BackupDestination { ready: ready(app), folder })
}

pub async fn save(app: &App, input: BackupFolderInput) -> Result<BackupDestination> {
    if !ready(app) {
        return Err(AppError::conflict(
            "backups_not_scheduled",
            "Set SHELFPHONIC_BACKUP_INTERVAL_HOURS and SHELFPHONIC_BACKUP_RECIPIENT first.",
        ));
    }
    let address = input.address.trim().to_owned();
    let username = input.username.trim().to_owned();
    let password = input.password.filter(|password| !password.is_empty());
    for text in [Some(&address), Some(&username), password.as_ref()].into_iter().flatten() {
        if text.len() > MAX_LINE || text.chars().any(char::is_control) {
            return Err(unusable("something typed is too long or has characters that can't be used"));
        }
    }
    let password = match password {
        Some(password) => password,
        // Kept only while it would still go to the same place, so that changing the address
        // can't be used to have the password sent somewhere else.
        None => match row(app).await? {
            Some(old) if old.address == address && old.username == username && old.password.is_some() => {
                password_of(app, &old).ok_or_else(|| unusable("type the password again"))?
            }
            _ if username.is_empty() => String::new(),
            _ => return Err(unusable("type the password")),
        },
    };
    let config = WebDavConfig { address, username, password };
    let folder = storage(app, &config).map_err(unusable)?;
    folder.health().await.map_err(unusable)?;
    let sealed = (!config.password.is_empty())
        .then(|| secrets(app)?.seal(config.password.as_bytes(), SECRET_OWNER))
        .transpose()
        .map_err(AppError::internal)?;
    db::query(
        "INSERT INTO backup_webdav (id, address, username, password, prune, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET address = ?1, username = ?2, password = ?3, prune = ?4,
             updated_at = ?5",
    )
    .bind(&config.address)
    .bind(&config.username)
    .bind(sealed)
    .bind(input.prune)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    forget(app);
    // Sends the newest snapshot now rather than when the next one is due.
    app.backups.changed.notify_one();
    get(app).await
}

/// What is known about the folder that was there before says nothing about the new one.
fn forget(app: &App) {
    app.backups.webdav_ms.store(0, Ordering::Relaxed);
    *app.backups.webdav_error.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub async fn remove(app: &App) -> Result<()> {
    db::query("DELETE FROM backup_webdav").execute(&app.db.write).await?;
    forget(app);
    Ok(())
}

/// Writes a small file there and removes it again. What went wrong, if anything did.
pub async fn test(app: &App) -> Result<Option<String>> {
    let (folder, _) = match open(app).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return Err(AppError::conflict("no_backup_folder", "Save the folder first."));
        }
        Err(error) => return Ok(Some(format!("{error:#}"))),
    };
    let file = tempfile::NamedTempFile::new().map_err(AppError::internal)?;
    std::fs::write(file.path(), b"A test from Shelfphonic, which can be deleted.\n")
        .map_err(AppError::internal)?;
    let name = format!("shelfphonic-test-{}.txt", db::new_id());
    if let Err(error) = folder.upload(&name, file.path()).await {
        return Ok(Some(error.to_string()));
    }
    Ok(folder
        .remove(&name)
        .await
        .err()
        .map(|error| format!("A file could be written but not removed: {error}")))
}
