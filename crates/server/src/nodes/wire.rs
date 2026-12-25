//! What a node and the primary say to each other, under `/node/v1`.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Heartbeat {
    /// The primary's folders that the node can read now.
    pub roots: Vec<String>,
    /// Conversions it runs at once. 0 for a node that only sends files.
    pub transcodes: u32,
    /// The node is stopping, and takes nothing new.
    pub leaving: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Welcome {
    /// The node's name, as the primary has it.
    pub name: String,
    pub key: SentKey,
    pub previous: Option<SentKey>,
}

#[derive(Serialize, Deserialize)]
pub struct SentKey {
    pub id: u32,
    pub secret: String,
}

#[derive(Serialize, Deserialize)]
pub struct Open {
    pub ticket: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "as", rename_all = "lowercase")]
pub enum Convert {
    /// The rest of the file, as MP3.
    Stream { start_ms: i64 },
    /// One stretch of it, as MPEG-TS.
    Segment { start_ms: i64, length_ms: i64, at_ms: i64 },
}

#[derive(Serialize, Deserialize)]
pub struct Opened {
    /// What reports call it.
    pub transfer: String,
    /// The primary's folder, and the file within it.
    pub root: String,
    pub path: String,
    pub format: String,
    /// As the primary sees the file, so that a node with another version of it refuses.
    pub size: u64,
    pub etag: String,
    pub convert: Option<Convert>,
}

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub transfers: Vec<Progress>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Progress {
    pub transfer: String,
    /// Bytes sent for it so far.
    pub sent: u64,
    pub done: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Verdict {
    /// Transfers to cut off.
    pub stop: Vec<String>,
}
