use std::sync::Arc;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use tokio::sync::Semaphore;

use crate::error::{AppError, Result};

const MIN_CHARS: usize = 10;
/// Bounds the work one request can cause.
const MAX_BYTES: usize = 256;

pub fn check_policy(password: &str) -> Result<()> {
    if password.chars().count() < MIN_CHARS {
        return Err(AppError::invalid("weak_password", "Use a password of at least 10 characters."));
    }
    if password.len() > MAX_BYTES {
        return Err(AppError::invalid("long_password", "Use a password of at most 256 bytes."));
    }
    Ok(())
}

/// Argon2id with the crate's defaults (19 MiB, 2 passes), limited to a few at a time.
pub struct Passwords {
    permits: Arc<Semaphore>,
    /// Compared against when an account does not exist.
    decoy: String,
}

fn hash_now(password: &str) -> argon2::password_hash::Result<String> {
    Ok(Argon2::default().hash_password(password.as_bytes())?.to_string())
}

impl Passwords {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            permits: Arc::new(Semaphore::new(4)),
            decoy: hash_now("decoy").map_err(|e| anyhow::anyhow!("argon2: {e}"))?,
        })
    }

    async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let permit = self.permits.clone().acquire_owned().await.map_err(AppError::internal)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(AppError::internal)
    }

    pub async fn hash(&self, password: &str) -> Result<String> {
        let password = password.to_owned();
        self.run(move || hash_now(&password)).await?.map_err(AppError::internal)
    }

    pub async fn verify(&self, password: &str, stored: Option<String>) -> Result<bool> {
        if password.len() > MAX_BYTES {
            return Ok(false);
        }
        let known = stored.is_some();
        let stored = stored.unwrap_or_else(|| self.decoy.clone());
        let password = password.to_owned();
        self.run(move || {
            let hash = PasswordHash::new(&stored).map_err(|e| e.to_string())?;
            let matches = Argon2::default().verify_password(password.as_bytes(), &hash).is_ok();
            Ok::<_, String>(matches && known)
        })
        .await?
        .map_err(AppError::internal)
    }
}
