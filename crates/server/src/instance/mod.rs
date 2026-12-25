//! What applies to this whole server and is set from outside it: limits, suspension and
//! branding. Accounts, administrators included, can read it and can't change it.
//!
//! The server knows nothing about who sets these. See
//! docs/decisions/0043-hosting-management.md.

pub mod gate;
mod transfer;
pub mod usage;

use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection};
use tokio::sync::watch;
use utoipa::ToSchema;

use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use transfer::{Pace, Transfer};

const MAX_NAME: usize = 60;
const MAX_MESSAGE: usize = 300;
const MAX_URL: usize = 500;
/// The largest logo file that is accepted.
pub const MAX_LOGO_BYTES: usize = 256 * 1024;
/// Slower than this, and a page of a comic would take minutes.
const MIN_RATE: u64 = 16 * 1024;

/// A limit that is absent is no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Accounts, administrators and accounts that are turned off included. At least 1.
    pub max_users: Option<u64>,
    pub max_libraries: Option<u64>,
    /// Bytes of books, downloaded episodes, fonts and made audio files.
    pub max_storage_bytes: Option<u64>,
    /// Bytes this server may send in a calendar month (UTC). Beyond it, no books, pages or
    /// audio are sent until the next month.
    pub monthly_transfer_bytes: Option<u64>,
    /// How fast books, pages and audio are sent, all of them together.
    pub max_bytes_per_second: Option<u64>,
    /// Audio conversions for listeners at once. Never more than the server's own setting.
    pub max_conversions: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Branding {
    /// Shown in place of "Shelfphonic".
    pub name: Option<String>,
    /// Such as `#2f6f4f`.
    pub accent_color: Option<String>,
    /// Where people are sent for help. An `https` or `mailto` address.
    pub support_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Suspension {
    pub since: i64,
    /// What to tell people.
    pub message: Option<String>,
}

/// Everything set from outside, as it is now.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub limits: Limits,
    pub suspension: Option<Suspension>,
    pub branding: Branding,
    /// Changes when the logo does.
    pub logo_hash: Option<String>,
}

#[derive(FromRow)]
struct Row {
    max_users: Option<i64>,
    max_libraries: Option<i64>,
    max_storage_bytes: Option<i64>,
    monthly_transfer_bytes: Option<i64>,
    max_bytes_per_second: Option<i64>,
    max_conversions: Option<i64>,
    suspended_at: Option<i64>,
    suspension_message: Option<String>,
    name: Option<String>,
    accent_color: Option<String>,
    support_url: Option<String>,
    logo_hash: Option<String>,
}

pub struct Instance {
    db: Db,
    settings: watch::Sender<Arc<Settings>>,
    transfer: Transfer,
    pace: Pace,
    /// Conversions for listeners that are running.
    converting: Arc<Mutex<usize>>,
}

/// One conversion, counted until it is dropped.
pub struct Conversion(Arc<Mutex<usize>>);

impl Drop for Conversion {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
    }
}

impl Instance {
    pub async fn load(db: Db) -> anyhow::Result<Self> {
        let row: Row = sqlx::query_as(
            "SELECT max_users, max_libraries, max_storage_bytes, monthly_transfer_bytes,
                    max_bytes_per_second, max_conversions, suspended_at, suspension_message, name,
                    accent_color, support_url, logo_hash FROM instance",
        )
        .fetch_one(&db.read)
        .await?;
        let count = |value: Option<i64>| value.and_then(|v| u64::try_from(v).ok());
        let settings = Settings {
            limits: Limits {
                max_users: count(row.max_users),
                max_libraries: count(row.max_libraries),
                max_storage_bytes: count(row.max_storage_bytes),
                monthly_transfer_bytes: count(row.monthly_transfer_bytes),
                max_bytes_per_second: count(row.max_bytes_per_second),
                max_conversions: count(row.max_conversions),
            },
            suspension: row.suspended_at.map(|since| Suspension { since, message: row.suspension_message }),
            branding: Branding {
                name: row.name,
                accent_color: row.accent_color,
                support_url: row.support_url,
            },
            logo_hash: row.logo_hash,
        };
        let transfer = Transfer::default();
        transfer.flush(&db).await?;
        Ok(Self {
            db,
            settings: watch::Sender::new(Arc::new(settings)),
            transfer,
            pace: Pace::default(),
            converting: Arc::default(),
        })
    }

    pub fn settings(&self) -> Arc<Settings> {
        self.settings.borrow().clone()
    }

    /// Tells whoever keeps a connection open when the settings change.
    pub fn watch(&self) -> watch::Receiver<Arc<Settings>> {
        self.settings.subscribe()
    }

    pub fn suspended(&self) -> bool {
        self.settings.borrow().suspension.is_some()
    }

    fn change(&self, change: impl FnOnce(&mut Settings)) {
        self.settings.send_modify(|settings| change(Arc::make_mut(settings)));
    }

    pub async fn set_limits(&self, limits: Limits) -> Result<()> {
        if limits.max_users == Some(0) {
            return Err(invalid("A server needs room for at least its administrator."));
        }
        if limits.max_bytes_per_second.is_some_and(|rate| rate < MIN_RATE) {
            return Err(invalid("A bandwidth limit is at least 16384 bytes a second."));
        }
        let stored = |value: Option<u64>| {
            value.map(i64::try_from).transpose().map_err(|_| invalid("A limit is too large."))
        };
        sqlx::query(
            "UPDATE instance SET max_users = ?, max_libraries = ?, max_storage_bytes = ?,
                    monthly_transfer_bytes = ?, max_bytes_per_second = ?, max_conversions = ?",
        )
        .bind(stored(limits.max_users)?)
        .bind(stored(limits.max_libraries)?)
        .bind(stored(limits.max_storage_bytes)?)
        .bind(stored(limits.monthly_transfer_bytes)?)
        .bind(stored(limits.max_bytes_per_second)?)
        .bind(stored(limits.max_conversions)?)
        .execute(&self.db.write)
        .await?;
        self.change(|settings| settings.limits = limits);
        Ok(())
    }

    pub async fn suspend(&self, message: Option<&str>) -> Result<()> {
        let message = text(message, MAX_MESSAGE, "The message is too long.")?;
        // A second request keeps the time of the first.
        let since: i64 = sqlx::query_scalar(
            "UPDATE instance SET suspended_at = COALESCE(suspended_at, ?), suspension_message = ?
             RETURNING suspended_at",
        )
        .bind(now_ms())
        .bind(&message)
        .fetch_one(&self.db.write)
        .await?;
        self.change(|settings| settings.suspension = Some(Suspension { since, message }));
        Ok(())
    }

    pub async fn reactivate(&self) -> Result<()> {
        sqlx::query("UPDATE instance SET suspended_at = NULL, suspension_message = NULL")
            .execute(&self.db.write)
            .await?;
        self.change(|settings| settings.suspension = None);
        Ok(())
    }

    pub async fn set_branding(&self, branding: Branding) -> Result<Branding> {
        let name = text(branding.name.as_deref(), MAX_NAME, "The name is too long.")?;
        let accent_color = match branding.accent_color.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(colour) => {
                let hex = colour
                    .strip_prefix('#')
                    .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
                hex.ok_or_else(|| invalid("Write the colour as #rrggbb."))?;
                Some(colour.to_ascii_lowercase())
            }
        };
        let support_url = text(branding.support_url.as_deref(), MAX_URL, "The address is too long.")?;
        if let Some(address) = &support_url {
            // Put in a link that people press, so only these kinds.
            let safe =
                url::Url::parse(address).is_ok_and(|url| matches!(url.scheme(), "https" | "http" | "mailto"));
            if !safe {
                return Err(invalid("The support address starts with https:// or mailto:."));
            }
        }
        let branding = Branding { name, accent_color, support_url };
        sqlx::query("UPDATE instance SET name = ?, accent_color = ?, support_url = ?")
            .bind(&branding.name)
            .bind(&branding.accent_color)
            .bind(&branding.support_url)
            .execute(&self.db.write)
            .await?;
        self.change(|settings| settings.branding = branding.clone());
        Ok(branding)
    }

    /// `None` takes the logo away. The image must have been made safe already.
    pub async fn set_logo(&self, png: Option<Vec<u8>>) -> Result<()> {
        let hash = png.as_deref().map(|png| blake3::hash(png).to_hex()[..16].to_owned());
        sqlx::query("UPDATE instance SET logo = ?, logo_hash = ?")
            .bind(png)
            .bind(&hash)
            .execute(&self.db.write)
            .await?;
        self.change(|settings| settings.logo_hash = hash);
        Ok(())
    }

    pub async fn logo(&self) -> Result<Vec<u8>> {
        sqlx::query_scalar::<_, Option<Vec<u8>>>("SELECT logo FROM instance")
            .fetch_one(&self.db.read)
            .await?
            .ok_or_else(|| AppError::not_found("logo_not_found", "There is no logo of your own."))
    }

    /// Bytes sent this month.
    pub fn transferred(&self) -> u64 {
        self.transfer.used()
    }

    /// Counts bytes that were sent.
    pub fn sent(&self, bytes: u64) {
        self.transfer.add(bytes);
    }

    /// Whether nothing more of a book may be sent this month.
    pub fn transfer_exceeded(&self) -> bool {
        let limit = self.settings.borrow().limits.monthly_transfer_bytes;
        limit.is_some_and(|limit| self.transfer.used() >= limit)
    }

    /// The error for that, if so.
    pub fn check_transfer(&self) -> Result<()> {
        if self.transfer_exceeded() { Err(AppError::transfer_limit()) } else { Ok(()) }
    }

    /// Writes down what has been counted. Returns the month it went to.
    pub async fn flush(&self) -> sqlx::Result<String> {
        self.transfer.flush(&self.db).await
    }

    /// Waits until `bytes` may be sent under the bandwidth limit, if there is one.
    pub async fn pace(&self, bytes: usize) {
        let rate = self.settings.borrow().limits.max_bytes_per_second;
        if let Some(rate) = rate {
            self.pace.wait(bytes, rate).await;
        }
    }

    /// A place for one more conversion, unless the limit on them is reached.
    pub fn conversion(&self) -> Option<Conversion> {
        let most = self.settings.borrow().limits.max_conversions.unwrap_or(u64::MAX);
        let mut running = self.converting.lock().unwrap_or_else(PoisonError::into_inner);
        ((*running as u64) < most).then(|| {
            *running += 1;
            Conversion(self.converting.clone())
        })
    }
}

fn invalid(message: &str) -> AppError {
    AppError::invalid("invalid_setting", message)
}

/// Trimmed, and `None` when empty.
fn text(value: Option<&str>, most: usize, too_long: &str) -> Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else { return Ok(None) };
    if value.chars().count() > most || value.chars().any(char::is_control) {
        return Err(invalid(too_long));
    }
    Ok(Some(value.to_owned()))
}

/// Run in the transaction that added an account, after adding it, so that requests sent at
/// once can't pass the limit. Failing undoes the addition.
pub async fn check_users(conn: &mut SqliteConnection) -> Result<()> {
    let within: bool = sqlx::query_scalar(
        "SELECT max_users IS NULL OR (SELECT COUNT(*) FROM users) <= max_users FROM instance",
    )
    .fetch_one(conn)
    .await?;
    if within {
        Ok(())
    } else {
        Err(AppError::conflict(
            "user_limit",
            "This server has as many accounts as it may. Remove one, or ask your provider for more.",
        ))
    }
}

/// The same for libraries.
pub async fn check_libraries(conn: &mut SqliteConnection) -> Result<()> {
    let within: bool = sqlx::query_scalar(
        "SELECT max_libraries IS NULL OR (SELECT COUNT(*) FROM libraries) <= max_libraries FROM instance",
    )
    .fetch_one(conn)
    .await?;
    if within {
        Ok(())
    } else {
        Err(AppError::conflict(
            "library_limit",
            "This server has as many libraries as it may. Remove one, or ask your provider for more.",
        ))
    }
}
