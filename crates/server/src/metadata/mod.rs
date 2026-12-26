//! Asks outside services about books. Nothing is sent until an administrator turns a source
//! on, and then only what a person typed into a search, or the titles and authors of books
//! they asked to have looked up. See docs/decisions/0015-metadata.md and 0049-lookup-sources.md.

mod catalogue;
mod marc;
mod openlibrary;
mod polite;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use shelfphonic_storage::Outbound;
use utoipa::ToSchema;

use crate::config::Config;
use crate::db::{self, Db};
use crate::error::{AppError, Result};

pub use openlibrary::is_work_key as is_match_id;

/// Lookups one person may have waiting at once, so that nobody fills the queue.
const PER_PERSON: u8 = 2;

/// A built-in source of book details.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Openlibrary,
    /// The German National Library's catalogue.
    Dnb,
    /// The Library of Congress catalogue.
    Loc,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::Openlibrary, Self::Dnb, Self::Loc];

    pub fn id(self) -> &'static str {
        match self {
            Self::Openlibrary => "openlibrary",
            Self::Dnb => "dnb",
            Self::Loc => "loc",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Openlibrary => "Open Library",
            Self::Dnb => "Deutsche Nationalbibliothek",
            Self::Loc => "Library of Congress",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.id() == id)
    }
}

/// Who is waiting for the answer. A person's own lookup always goes before a run over many
/// books, which only takes a place in the queue when nobody else is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    Person,
    Batch,
}

/// One book that might be the one searched for.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Match {
    #[serde(default)]
    pub source: Source,
    /// The source's own number for it, such as the Open Library work key `OL45883W`.
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    /// When it was first published. For a library catalogue, the earliest edition it listed.
    pub published_year: Option<i64>,
    pub genres: Vec<String>,
    /// Ask `/metadata/covers/{cover_id}` to see it. Open Library only.
    pub cover_id: Option<u64>,
    /// Given with the search by a library catalogue. For Open Library, ask for the match.
    #[serde(default)]
    pub description: Option<String>,
    /// The youngest age the source says the book is for. A suggestion, never applied by itself.
    #[serde(default)]
    pub age_rating: Option<i64>,
    /// The source's own words that the age was read from.
    #[serde(default)]
    pub age_statement: Option<String>,
}

pub type Waiting = Arc<Mutex<HashMap<String, u8>>>;

/// One of a person's places in the queue, given back when dropped.
#[derive(Debug)]
pub struct Turn {
    waiting: Waiting,
    person: String,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = waiting.get_mut(&self.person) {
            *count -= 1;
            if *count == 0 {
                waiting.remove(&self.person);
            }
        }
    }
}

pub fn take_turn(waiting: &Waiting, person: &str) -> Result<Turn> {
    let mut counts = waiting.lock().unwrap_or_else(PoisonError::into_inner);
    let count = counts.entry(person.to_owned()).or_default();
    if *count >= PER_PERSON {
        return Err(busy());
    }
    *count += 1;
    Ok(Turn { waiting: waiting.clone(), person: person.to_owned() })
}

fn busy() -> AppError {
    AppError::unavailable("lookup_busy", "Several lookups are waiting. Try again in a few seconds.")
}

/// Every built-in source, each with its own queue.
pub struct Lookup {
    /// How many lookups each person has in progress.
    waiting: Waiting,
    open_library: openlibrary::OpenLibrary,
    dnb: catalogue::Catalogue,
    loc: catalogue::Catalogue,
}

impl Lookup {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let outbound = Outbound::new(config.outbound_networks()?);
        Ok(Self {
            open_library: openlibrary::OpenLibrary::new(config, outbound.clone())?,
            dnb: catalogue::Catalogue::dnb(config, outbound.clone())?,
            loc: catalogue::Catalogue::loc(config, outbound)?,
            waiting: Waiting::default(),
        })
    }

    /// Claims a place for `person`, to be held for as long as the lookup runs.
    pub fn turn(&self, person: &str) -> Result<Turn> {
        take_turn(&self.waiting, person)
    }

    pub async fn search(
        &self,
        source: Source,
        title: &str,
        author: Option<&str>,
        pace: Pace,
    ) -> Result<Vec<Match>> {
        match source {
            Source::Openlibrary => self.open_library.search(title, author, pace).await,
            Source::Dnb => self.dnb.search(title, author, pace).await,
            Source::Loc => self.loc.search(title, author, pace).await,
        }
    }

    /// The description of one Open Library work, which its search does not give.
    pub async fn description(&self, id: &str, pace: Pace) -> Result<Option<String>> {
        self.open_library.description(id, pace).await
    }

    /// The bytes of an Open Library cover, small for looking at or large for keeping.
    pub async fn cover(&self, id: u64, large: bool, pace: Pace) -> Result<Vec<u8>> {
        self.open_library.cover(id, large, pace).await
    }
}

pub async fn enabled(db: &Db, source: Source) -> sqlx::Result<bool> {
    let enabled: Option<bool> = db::query_scalar("SELECT enabled FROM metadata_providers WHERE id = ?")
        .bind(source.id())
        .fetch_optional(&db.read)
        .await?;
    Ok(enabled.unwrap_or(false))
}

/// The sources an administrator has turned on, Open Library first.
pub async fn enabled_sources(db: &Db) -> sqlx::Result<Vec<Source>> {
    let mut on = Vec::new();
    for source in Source::ALL {
        if enabled(db, source).await? {
            on.push(source);
        }
    }
    Ok(on)
}

pub async fn set_enabled(db: &Db, source: Source, enabled: bool) -> sqlx::Result<()> {
    db::query(
        "INSERT INTO metadata_providers (id, enabled) VALUES (?, ?)
         ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled",
    )
    .bind(source.id())
    .bind(enabled)
    .execute(&db.write)
    .await
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_person_cannot_fill_the_queue() {
        let waiting = Waiting::default();
        let first = take_turn(&waiting, "a").unwrap();
        let _second = take_turn(&waiting, "a").unwrap();
        assert!(take_turn(&waiting, "a").is_err());
        assert!(take_turn(&waiting, "b").is_ok());
        drop(first);
        assert!(take_turn(&waiting, "a").is_ok());
    }
}
