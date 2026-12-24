//! Open Library (openlibrary.org), used within the rules it publishes for callers who don't
//! give a contact address: one request a second, answers cached, covers only as a person
//! looks at them. See docs/architecture/external-assumptions.md.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use shelfphonic_media::cover::MAX_SOURCE_BYTES;
use shelfphonic_media::text::{clean, html_to_text};
use shelfphonic_storage::{Limits, Outbound, OutboundError, Url};
use tokio::time::Instant;
use utoipa::ToSchema;

use crate::config::Config;
use crate::error::{AppError, Result};

pub const ID: &str = "openlibrary";

/// Names the application, and neither who runs it nor who is asking.
const AGENT: &str = concat!("Shelfphonic/", env!("CARGO_PKG_VERSION"));
const SPACING: Duration = Duration::from_secs(1);
/// Longer than this in the queue and the person is told to try again.
const MAX_WAIT: Duration = Duration::from_secs(5);
const TIME: Duration = Duration::from_secs(20);
const MAX_JSON: u64 = 2 * 1024 * 1024;
const MAX_COVER: u64 = MAX_SOURCE_BYTES / 2;
const CACHE_FOR: Duration = Duration::from_secs(600);
const CACHE_ENTRIES: usize = 32;
const RESULTS: usize = 8;
/// Lookups one person may have waiting at once, so that nobody fills the queue.
const PER_PERSON: u8 = 2;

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
    /// Its Open Library work key, such as `OL45883W`.
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    /// When it was first published.
    pub published_year: Option<i64>,
    pub genres: Vec<String>,
    /// Ask `/metadata/covers/{cover_id}` to see it.
    pub cover_id: Option<u64>,
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    docs: Vec<Doc>,
}

#[derive(Deserialize)]
struct Doc {
    key: String,
    title: Option<String>,
    subtitle: Option<String>,
    #[serde(default)]
    author_name: Vec<String>,
    first_publish_year: Option<i64>,
    cover_i: Option<i64>,
    #[serde(default)]
    subject: Vec<String>,
}

#[derive(Deserialize)]
struct Work {
    description: Option<Text>,
}

/// Open Library writes a text either as it is or wrapped with its type.
#[derive(Deserialize)]
#[serde(untagged)]
enum Text {
    Plain(String),
    Typed { value: String },
}

type Cached = HashMap<String, (Instant, Arc<Vec<u8>>)>;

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

pub struct OpenLibrary {
    /// How many lookups each person has in progress.
    waiting: Waiting,
    outbound: Outbound,
    api: Url,
    covers: Url,
    /// When the next request may go.
    next: Mutex<Instant>,
    cache: Mutex<Cached>,
}

pub fn is_work_key(id: &str) -> bool {
    id.strip_prefix("OL")
        .and_then(|rest| rest.strip_suffix('W'))
        .is_some_and(|n| !n.is_empty() && n.len() <= 12 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `base` with more of a path. `base` was checked when the server started.
fn below(base: &Url, parts: &[&str]) -> Url {
    let mut url = base.clone();
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(parts);
    }
    url
}

fn short(value: &str) -> Option<String> {
    clean(value).filter(|v| v.len() <= 500)
}

fn read(doc: Doc) -> Option<Match> {
    let id = doc.key.strip_prefix("/works/")?.to_owned();
    let title = short(doc.title.as_deref()?)?;
    is_work_key(&id).then(|| Match {
        id,
        title,
        subtitle: doc.subtitle.as_deref().and_then(short),
        authors: doc.author_name.iter().filter_map(|a| short(a)).take(20).collect(),
        published_year: doc.first_publish_year.filter(|y| (-4000..=2200).contains(y)),
        // Subjects also carry list names such as "nyt:…", which are not genres.
        genres: doc
            .subject
            .iter()
            .filter_map(|s| short(s))
            .filter(|s| s.len() <= 40 && !s.contains([':', '=', ';']))
            .take(8)
            .collect(),
        cover_id: doc.cover_i.and_then(|c| u64::try_from(c).ok()).filter(|&c| c > 0),
    })
}

fn unusable() -> AppError {
    AppError::upstream("lookup_failed", "Open Library sent an answer that can't be read. Try again later.")
}

fn failed(error: OutboundError) -> AppError {
    match error {
        OutboundError::Status(404) => {
            AppError::not_found("match_not_found", "Open Library no longer has that.")
        }
        OutboundError::Status(403 | 429) => AppError::unavailable(
            "lookup_limited",
            "Open Library is limiting how often this server may ask. Wait a few minutes and try again.",
        ),
        error => {
            tracing::warn!(%error, "cannot reach Open Library");
            AppError::upstream(
                "lookup_unreachable",
                "Open Library can't be reached. Check the server's connection and try again.",
            )
        }
    }
}

impl OpenLibrary {
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        let outbound = Outbound::new(config.outbound_networks()?);
        let base =
            |address: &str, name: &str| outbound.check(address).map_err(|e| anyhow::anyhow!("{name}: {e}"));
        Ok(Self {
            api: base(&config.openlibrary_url, "SHELFPHONIC_OPENLIBRARY_URL")?,
            covers: base(&config.openlibrary_covers_url, "SHELFPHONIC_OPENLIBRARY_COVERS_URL")?,
            outbound,
            next: Mutex::new(Instant::now()),
            cache: Mutex::default(),
            waiting: Waiting::default(),
        })
    }

    /// Claims a place for `person`, to be held for as long as the lookup runs.
    pub fn turn(&self, person: &str) -> Result<Turn> {
        take_turn(&self.waiting, person)
    }

    pub async fn search(&self, title: &str, author: Option<&str>, pace: Pace) -> Result<Vec<Match>> {
        let mut url = below(&self.api, &["search.json"]);
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("title", title);
            if let Some(author) = author {
                query.append_pair("author", author);
            }
            query
                .append_pair("fields", "key,title,subtitle,author_name,first_publish_year,cover_i,subject")
                .append_pair("limit", &RESULTS.to_string());
        }
        let found: Search = serde_json::from_slice(&self.cached(url, pace).await?).map_err(|_| unusable())?;
        Ok(found.docs.into_iter().filter_map(read).take(RESULTS).collect())
    }

    /// The description of one work, which a search does not give. `id` is a work key.
    pub async fn description(&self, id: &str, pace: Pace) -> Result<Option<String>> {
        let url = below(&self.api, &["works", &format!("{id}.json")]);
        let work: Work = serde_json::from_slice(&self.cached(url, pace).await?).map_err(|_| unusable())?;
        let text = match work.description {
            Some(Text::Plain(text) | Text::Typed { value: text }) => text,
            None => return Ok(None),
        };
        // Line breaks are the paragraphs; anything written as HTML is reduced to text.
        let text = html_to_text(&text.replace("\r\n", "\n"));
        Ok(text.filter(|t| t.len() <= 50_000))
    }

    /// The bytes of a cover, small for looking at or large for keeping.
    pub async fn cover(&self, id: u64, large: bool, pace: Pace) -> Result<Vec<u8>> {
        let size = if large { "L" } else { "M" };
        let mut url = below(&self.covers, &["b", "id", &format!("{id}-{size}.jpg")]);
        // Without this a missing cover comes as a blank picture.
        url.query_pairs_mut().append_pair("default", "false");
        self.fetch(url, MAX_COVER, pace).await
    }

    async fn cached(&self, url: Url, pace: Pace) -> Result<Arc<Vec<u8>>> {
        let key = url.as_str().to_owned();
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, body)) = cache.get(&key)
                && at.elapsed() < CACHE_FOR
            {
                return Ok(body.clone());
            }
        }
        let body = Arc::new(self.fetch(url, MAX_JSON, pace).await?);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
        if cache.len() >= CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), body.clone()));
        Ok(body)
    }

    /// Waits until the queue is empty and takes the next place, so that a run never stands
    /// in front of a person.
    async fn behind_everyone(&self) {
        loop {
            let wait = {
                let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                if *next <= now {
                    *next = now + SPACING;
                    return;
                }
                *next - now
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// A person's place in the queue: a second after the one before.
    async fn in_line(&self) -> Result<()> {
        let at = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            let at = (*next).max(now);
            if at - now > MAX_WAIT {
                return Err(busy());
            }
            *next = at + SPACING;
            at
        };
        tokio::time::sleep_until(at).await;
        Ok(())
    }

    async fn fetch(&self, url: Url, max_bytes: u64, pace: Pace) -> Result<Vec<u8>> {
        match pace {
            Pace::Person => self.in_line().await?,
            Pace::Batch => self.behind_everyone().await,
        }
        // Covers may be handed on to the Internet Archive, which runs Open Library.
        let origin = url.origin();
        let follow = move |to: &Url| {
            to.origin() == origin
                || to.host_str().is_some_and(|host| {
                    ["archive.org", "openlibrary.org"]
                        .iter()
                        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
                })
        };
        let limits = Limits { agent: AGENT, max_bytes, time: TIME, follow: &follow };
        self.outbound.download(url, &limits).await.map_err(failed)
    }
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

    #[test]
    fn keeps_only_what_is_usable() {
        for good in ["OL1W", "OL45883W"] {
            assert!(is_work_key(good), "{good}");
        }
        for bad in ["OL1M", "OLW", "../OL1W", "OL1W/x", "OL1.jsonW", ""] {
            assert!(!is_work_key(bad), "{bad}");
        }
        let found: Search = serde_json::from_str(
            r#"{"docs":[{"key":"/works/OL1W","title":" Emma ","author_name":["Jane Austen"],
                 "first_publish_year":99999,"cover_i":-1,
                 "subject":["Romance","nyt:paperback=2011","A subject far too long to be anybody's genre at all"]},
                {"key":"/authors/OL1A","title":"not a work"},{"key":"/works/OL2W"}]}"#,
        )
        .unwrap();
        let found: Vec<Match> = found.docs.into_iter().filter_map(read).collect();
        let [emma] = found.as_slice() else { panic!("{found:?}") };
        assert_eq!((emma.title.as_str(), emma.published_year, emma.cover_id), ("Emma", None, None));
        assert_eq!(emma.genres, ["Romance"]);
    }

    #[test]
    fn adds_to_an_address_without_losing_its_folder() {
        let base = Url::parse("http://host/books/").unwrap();
        assert_eq!(below(&base, &["works", "OL1W.json"]).as_str(), "http://host/books/works/OL1W.json");
    }
}
