//! Opens the storage a library's folder lives in. For storage elsewhere that also means its
//! settings, its encrypted keys and the local copies of its files.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shelfphonic_storage::{
    Cache, Cached, LocalStorage, Outbound, S3Config, S3Error, S3Storage, StorageError, StorageProvider,
};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::Mutex;

use crate::config::Config;
use crate::secrets::Secrets;

const LOST_KEYS: &str = "the stored keys for this bucket can't be read; enter them again";

pub struct Remotes {
    cache: Arc<Cache>,
    outbound: Outbound,
    secrets: Secrets,
    /// Providers in use, by location.
    open: Mutex<HashMap<String, Arc<dyn StorageProvider>>>,
}

#[derive(Serialize, Deserialize)]
struct Keys {
    access_key: String,
    secret_key: String,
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
            "s3" => {
                // Held while loading, so that `reload` can't be overtaken by old settings.
                let mut open = self.open.lock().await;
                if let Some(storage) = open.get(location_id) {
                    return Ok(storage.clone());
                }
                let config = self
                    .settings(pool, location_id)
                    .await
                    .map_err(|e| unavailable(e.to_string()))?
                    .ok_or(StorageError::NotFound)?;
                if config.secret_key.is_empty() {
                    return Err(unavailable(LOST_KEYS.into()));
                }
                let inner = self.try_out(&config).map_err(|e| unavailable(e.to_string()))?;
                let storage: Arc<dyn StorageProvider> =
                    Arc::new(Cached::new(Arc::new(inner), self.cache.clone(), location_id));
                open.insert(location_id.to_owned(), storage.clone());
                Ok(storage)
            }
            other => Err(unavailable(format!("unknown provider {other}"))),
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
