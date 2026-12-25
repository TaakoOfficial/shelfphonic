//! Opens the storage a library's folder lives in. For storage elsewhere that also means its
//! settings, its encrypted keys and the local copies of its files.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shelfphonic_storage::{
    Breaker, Cache, Cached, Guarded, LocalStorage, Outbound, Resting, S3Config, S3Error, S3Storage,
    StorageError, StorageProvider, WebDavConfig, WebDavError, WebDavStorage,
};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::Mutex;

use crate::config::Config;
use crate::secrets::Secrets;

const LOST_KEYS: &str = "the stored keys for this bucket can't be read; enter them again";
const LOST_LOGIN: &str = "the stored sign-in for this server can't be read; enter it again";

pub struct Remotes {
    cache: Arc<Cache>,
    outbound: Outbound,
    secrets: Secrets,
    /// Providers in use, by location.
    open: Mutex<HashMap<String, Open>>,
}

struct Open {
    storage: Arc<dyn StorageProvider>,
    breaker: Arc<Breaker>,
}

#[derive(Serialize, Deserialize)]
struct Keys {
    access_key: String,
    secret_key: String,
}

#[derive(Serialize, Deserialize)]
struct Login {
    username: String,
    password: String,
}

#[derive(FromRow)]
struct Row {
    endpoint: String,
    region: String,
    bucket: String,
    prefix: String,
    credentials: Vec<u8>,
}

impl Remotes {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Ok(Self {
            cache: Arc::new(Cache::new(config.cache_dir(), config.cache_mb.saturating_mul(1024 * 1024))),
            outbound: Outbound::new(config.outbound_networks()?),
            secrets: Secrets::new(&config.secrets_key_path())?,
            open: Mutex::default(),
        })
    }

    /// What the local copies of remote files take, and how often one was already there.
    pub fn cache(&self) -> Arc<Cache> {
        self.cache.clone()
    }

    /// A provider for settings that are not saved, to see whether they work.
    pub fn try_out(&self, config: &S3Config) -> Result<S3Storage, S3Error> {
        S3Storage::new(config, &self.outbound)
    }

    /// The keys as they go into the database.
    pub fn seal(&self, location_id: &str, config: &S3Config) -> anyhow::Result<Vec<u8>> {
        let keys = Keys { access_key: config.access_key.clone(), secret_key: config.secret_key.clone() };
        self.secrets.seal(&serde_json::to_vec(&keys)?, location_id)
    }

    /// The saved settings of a bucket. The keys are empty if they can't be read.
    pub async fn settings(
        &self,
        pool: &SqlitePool,
        location_id: &str,
    ) -> Result<Option<S3Config>, sqlx::Error> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT endpoint, region, bucket, prefix, credentials FROM s3_locations WHERE location_id = ?",
        )
        .bind(location_id)
        .fetch_optional(pool)
        .await?;
        Ok(row.map(|row| {
            let keys = self
                .secrets
                .open(&row.credentials, location_id)
                .and_then(|plain| serde_json::from_slice::<Keys>(&plain).ok())
                .unwrap_or(Keys { access_key: String::new(), secret_key: String::new() });
            S3Config {
                endpoint: row.endpoint,
                region: row.region,
                bucket: row.bucket,
                prefix: row.prefix,
                access_key: keys.access_key,
                secret_key: keys.secret_key,
            }
        }))
    }

    /// A provider for a WebDAV folder that is not saved, to see whether it works.
    pub fn try_out_webdav(&self, config: &WebDavConfig) -> Result<WebDavStorage, WebDavError> {
        WebDavStorage::new(config, &self.outbound)
    }

    /// The sign-in as it goes into the database.
    pub fn seal_login(&self, location_id: &str, config: &WebDavConfig) -> anyhow::Result<Vec<u8>> {
        let login = Login { username: config.username.clone(), password: config.password.clone() };
        self.secrets.seal(&serde_json::to_vec(&login)?, location_id)
    }

    /// The saved settings of a WebDAV folder, and whether its sign-in can still be read.
    pub async fn webdav_settings(
        &self,
        pool: &SqlitePool,
        location_id: &str,
    ) -> Result<Option<(WebDavConfig, bool)>, sqlx::Error> {
        let row: Option<(String, Vec<u8>)> =
            sqlx::query_as("SELECT address, credentials FROM webdav_locations WHERE location_id = ?")
                .bind(location_id)
                .fetch_optional(pool)
                .await?;
        Ok(row.map(|(address, credentials)| {
            let login = self
                .secrets
                .open(&credentials, location_id)
                .and_then(|plain| serde_json::from_slice::<Login>(&plain).ok());
            let readable = login.is_some();
            let Login { username, password } =
                login.unwrap_or(Login { username: String::new(), password: String::new() });
            (WebDavConfig { address, username, password }, readable)
        }))
    }

    pub async fn open(
        &self,
        pool: &SqlitePool,
        location_id: &str,
        provider: &str,
        path: &str,
    ) -> Result<Arc<dyn StorageProvider>, StorageError> {
        let unavailable = |reason: String| StorageError::Unavailable(reason);
        match provider {
            "local" => Ok(Arc::new(LocalStorage::new(path))),
            "s3" | "webdav" => {
                // Held while loading, so that `reload` can't be overtaken by old settings.
                let mut open = self.open.lock().await;
                if let Some(found) = open.get(location_id) {
                    return Ok(found.storage.clone());
                }
                let database = |e: sqlx::Error| unavailable(e.to_string());
                let inner: Arc<dyn StorageProvider> = if provider == "s3" {
                    let config = self
                        .settings(pool, location_id)
                        .await
                        .map_err(database)?
                        .ok_or(StorageError::NotFound)?;
                    if config.secret_key.is_empty() {
                        return Err(unavailable(LOST_KEYS.into()));
                    }
                    Arc::new(self.try_out(&config).map_err(|e| unavailable(e.to_string()))?)
                } else {
                    let (config, readable) = self
                        .webdav_settings(pool, location_id)
                        .await
                        .map_err(database)?
                        .ok_or(StorageError::NotFound)?;
                    if !readable {
                        return Err(unavailable(LOST_LOGIN.into()));
                    }
                    Arc::new(self.try_out_webdav(&config).map_err(|e| unavailable(e.to_string()))?)
                };
                let breaker = Arc::new(Breaker::default());
                let guarded = Arc::new(Guarded::new(inner, breaker.clone()));
                let storage: Arc<dyn StorageProvider> =
                    Arc::new(Cached::new(guarded, self.cache.clone(), location_id));
                open.insert(location_id.to_owned(), Open { storage: storage.clone(), breaker });
                Ok(storage)
            }
            other => Err(unavailable(format!("unknown provider {other}"))),
        }
    }

    /// Why a location is being left alone and for how long, if it is.
    pub async fn resting(&self, location_id: &str) -> Option<Resting> {
        self.open.lock().await.get(location_id)?.breaker.resting()
    }

    /// Tries a location again at once, as someone who asks for a scan expects.
    pub async fn wake(&self, location_id: &str) {
        if let Some(found) = self.open.lock().await.get(location_id) {
            found.breaker.wake();
        }
    }

    /// Takes up changed settings.
    pub async fn reload(&self, location_id: &str) {
        self.open.lock().await.remove(location_id);
    }

    /// Drops everything held for a location that is gone.
    pub async fn forget(&self, location_id: &str) {
        self.reload(location_id).await;
        let (cache, id) = (self.cache.clone(), location_id.to_owned());
        // Only a shortcut is lost if this fails.
        let _ = tokio::task::spawn_blocking(move || cache.discard(&id)).await;
    }
}
