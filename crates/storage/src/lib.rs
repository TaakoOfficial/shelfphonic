//! Read-only access to media, wherever it lives.
//!
//! Callers address objects by [`ObjectKey`] and never build paths themselves.

mod breaker;
mod cache;
mod exact;
mod fetch;
mod key;
mod local;
mod net;
mod s3;
mod webdav;

pub use breaker::{Breaker, Guarded, Resting};
pub use cache::{Cache, CacheStats, Cached};
pub use exact::exact;
pub use fetch::{FetchError, Fetched};
pub use key::{InvalidKey, ObjectKey};
pub use local::LocalStorage;
pub use net::{Limits, Outbound, OutboundError};
pub use reqwest::Url;
pub use s3::{S3Config, S3Error, S3Storage};
pub use webdav::{WebDavConfig, WebDavError, WebDavStorage};

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::stream::BoxStream;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The provider answered, and the object is not there.
    #[error("object not found")]
    NotFound,
    /// The provider itself could not be reached. Says nothing about the object.
    #[error("storage unavailable: {0}")]
    Unavailable(String),
    /// The provider kept failing and is left alone for now. Says nothing about the object.
    #[error(
        "storage unavailable: {reason}. It failed several times in a row, so it is left alone for now \
         and tried again in {}",
        in_words(*retry_in)
    )]
    Resting { retry_in: Duration, reason: String },
    #[error("access denied by storage")]
    Denied,
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

/// A wait, roughly, for a message to a person.
fn in_words(wait: Duration) -> String {
    match wait.as_secs().div_ceil(60) {
        0 | 1 => "about a minute".into(),
        minutes => format!("about {minutes} minutes"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMeta {
    pub key: ObjectKey,
    pub size: u64,
    /// Milliseconds since the Unix epoch, or 0 if the provider does not know.
    pub modified_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListEntry {
    Object(ObjectMeta),
    /// Part of the tree could not be read. `prefix` is `None` when it could be anywhere.
    Unreadable {
        prefix: Option<String>,
        reason: String,
    },
}

/// Half-open byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub range_reads: bool,
    pub local_paths: bool,
    pub change_events: bool,
    /// A local path is a copy fetched from elsewhere, so failing to get one says nothing
    /// about the file.
    pub copies: bool,
}

pub type ByteStream = BoxStream<'static, std::io::Result<Bytes>>;

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn capabilities(&self) -> Capabilities;

    /// Confirms the root is reachable now.
    async fn health(&self) -> Result<(), StorageError>;

    /// Streams every object below the root, in no particular order.
    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError>;

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError>;

    /// Streams an object. The caller must have checked `range` against [`Self::stat`].
    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError>;

    /// A path other programs can open, for providers that have one.
    async fn local_path(&self, key: &ObjectKey) -> Result<Option<PathBuf>, StorageError>;
}
