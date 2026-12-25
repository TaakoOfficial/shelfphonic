//! Sources of free books that a person can add to a library. See
//! docs/decisions/0019-content-sources.md, and docs/architecture/external-assumptions.md
//! for the published rules each source is used within.
//!
//! Every source is off until an administrator turns it on. Everything a source sends is
//! hostile. All of it is fetched through [`Outbound`].

use crate::db;
mod download;
mod gutenberg;
mod librivox;
mod standard_ebooks;

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use shelfphonic_media::text::clean;
use shelfphonic_storage::{FetchError, Fetched, Outbound, Url};
use tokio::sync::Notify;
use tokio::time::Instant;
use utoipa::ToSchema;

use crate::config::Config;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::metadata::{self, Turn, Waiting};
use crate::plugins::Plugins;

pub use download::{
    Destination, NewDownload, QueuedBook, destinations, dismiss, list, queue, set_destination,
    work as download_work,
};

/// Names the application, and neither who runs it nor who is asking.
const AGENT: &str = concat!("Shelfphonic/", env!("CARGO_PKG_VERSION"));
/// Results shown at once.
pub const PAGE: usize = 20;
/// Longer than this behind other people's searches and the person is told to try again.
const SEARCH_WAIT: Duration = Duration::from_secs(15);
const MAX_QUERY: usize = 200;
/// When a source says to stop without saying for how long.
const PAUSE: Duration = Duration::from_secs(600);
const MAX_PAUSE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    Ebooks,
    Audiobooks,
}

/// What a search looks at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchBy {
    /// Title and author together, or the source's only way of searching.
    #[default]
    Any,
    Title,
    Author,
}

pub struct About {
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub kind: ContentKind,
    /// What someone should know before using it.
    pub note: Cow<'static, str>,
    /// How to search, the usual way first.
    pub search_by: &'static [SearchBy],
    /// Books fetched from it in any 24 hours, by everyone together.
    pub daily_limit: i64,
}

/// One book a source offers.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ContentItem {
    /// How the source names it.
    pub id: String,
    pub title: String,
    pub authors: Vec<String>,
    pub language: Option<String>,
    /// A line about it, such as how long a recording lasts.
    pub detail: Option<String>,
    /// The source's own page about it, for a person to read.
    pub page_url: Option<String>,
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct ContentResults {
    pub items: Vec<ContentItem>,
    pub has_more: bool,
}

/// What has to be fetched to have one book.
pub struct Plan {
    pub title: String,
    pub authors: Vec<String>,
    pub files: Vec<PlanFile>,
}

pub struct PlanFile {
    /// A safe file name, ending included.
    pub name: String,
    /// The same thing at other addresses, tried in turn where the one before isn't there.
    pub urls: Vec<Url>,
    pub kind: FileKind,
    /// A book is still added without it, such as a cover.
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Epub,
    Mp3,
    Jpeg,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum Failure {
    #[error("{0} no longer offers that book.")]
    NotFound(&'static str),
    #[error("{0} has asked this server to wait. Try again in {1} minutes.")]
    Limited(&'static str, u64),
    #[error("Several requests to {0} are waiting. Try again in a few seconds.")]
    Busy(&'static str),
    #[error("{0} can't be reached. Check the server's connection and try again.")]
    Unreachable(&'static str),
    #[error("{0} sent an answer that can't be used. Try again later.")]
    Unusable(&'static str),
    /// From a plugin, whose name is only known while running.
    #[error("{0}")]
    Plugin(String),
}

impl From<Failure> for AppError {
    fn from(failure: Failure) -> Self {
        let message = failure.to_string();
        match failure {
            Failure::NotFound(_) => AppError::not_found("content_not_found", message),
            Failure::Limited(..) => AppError::unavailable("content_limited", message),
            Failure::Busy(_) => AppError::unavailable("content_busy", message),
            Failure::Unreachable(_) => AppError::upstream("content_unreachable", message),
            Failure::Unusable(_) => AppError::upstream("content_unusable", message),
            Failure::Plugin(_) => AppError::upstream("plugin_failed", message),
        }
    }
}

/// A source of books.
#[async_trait]
pub trait ContentProvider: Send + Sync {
    fn about(&self) -> &About;

    /// Books matching `query`, or what there is to browse when it is empty. `page` is from 0.
    async fn search(&self, query: &str, by: SearchBy, page: u32) -> Result<ContentResults, Failure>;

    /// What to fetch for one book. `id` is as a search gave it, but came from a browser.
    async fn plan(&self, id: &str) -> Result<Plan, Failure>;

    /// Asks for one of the files of a plan, at the pace the source allows.
    async fn file(&self, url: &Url) -> Result<Fetched, Failure>;
}

/// Where one source is, and how often it may be asked.
struct Service {
    name: &'static str,
    outbound: Outbound,
    base: Url,
    /// Between the start of one request and the next.
    spacing: Duration,
    next: Mutex<Instant>,
    /// Set when the source says to stop.
    paused_until: Mutex<Option<Instant>>,
    /// Other places its files may be, besides the address of the source itself.
    elsewhere: &'static [&'static str],
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Service {
    fn new(
        outbound: &Outbound,
        name: &'static str,
        base: &str,
        setting: &str,
        spacing: Duration,
        elsewhere: &'static [&'static str],
    ) -> anyhow::Result<Self> {
        let base = outbound.check(base).map_err(|e| anyhow::anyhow!("{setting}: {e}"))?;
        Ok(Self {
            name,
            outbound: outbound.clone(),
            base,
            spacing,
            next: Mutex::new(Instant::now()),
            paused_until: Mutex::default(),
            elsewhere,
        })
    }

    /// The base address with more of a path.
    fn url(&self, parts: &[&str]) -> Url {
        let mut url = self.base.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(parts);
        }
        url
    }

    /// Whether something may be fetched from there: the source itself, or over https one of
    /// the places it is known to keep its files.
    fn owns(&self, url: &Url) -> bool {
        url.origin() == self.base.origin()
            || url.scheme() == "https"
                && url.host_str().is_some_and(|host| {
                    self.elsewhere.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
                })
    }

    /// Waits for this request's turn. With `max_wait`, gives up where it would be longer.
    async fn turn(&self, spacing: Duration, max_wait: Option<Duration>) -> Result<(), Failure> {
        let at = {
            let now = Instant::now();
            if let Some(until) = *lock(&self.paused_until)
                && until > now
            {
                return Err(Failure::Limited(self.name, (until - now).as_secs().div_ceil(60)));
            }
            let mut next = lock(&self.next);
            let at = (*next).max(now);
            if max_wait.is_some_and(|max| at - now > max) {
                return Err(Failure::Busy(self.name));
            }
            *next = at + spacing;
            at
        };
        tokio::time::sleep_until(at).await;
        Ok(())
    }

    /// Asks for something. Anything but success is a failure.
    async fn get(&self, url: &Url, max_wait: Option<Duration>) -> Result<Fetched, Failure> {
        self.get_paced(url, self.spacing, max_wait).await
    }

    /// As [`Self::get`], keeping `spacing` before whatever is asked next.
    async fn get_paced(
        &self,
        url: &Url,
        spacing: Duration,
        max_wait: Option<Duration>,
    ) -> Result<Fetched, Failure> {
        if !self.owns(url) {
            tracing::warn!(source = self.name, "refused an address outside the source");
            return Err(Failure::Unusable(self.name));
        }
        self.turn(spacing, max_wait).await?;
        let follow = |to: &Url| self.owns(to);
        let found = self.outbound.fetch_within(url.as_str(), AGENT, &[], &follow).await.map_err(|error| {
            // The address is left out: it may hold what someone searched for.
            tracing::warn!(source = self.name, %error, "cannot reach a source");
            match error {
                FetchError::Refused(_) | FetchError::Downgrade | FetchError::Encoded => {
                    Failure::Unusable(self.name)
                }
                _ => Failure::Unreachable(self.name),
            }
        })?;
        match found.status() {
            200 => Ok(found),
            404 | 410 => Err(Failure::NotFound(self.name)),
            status @ (403 | 429 | 503) => {
                let wait = found.header("retry-after").and_then(retry_after).unwrap_or(PAUSE).min(MAX_PAUSE);
                tracing::warn!(source = self.name, status, seconds = wait.as_secs(), "asked to wait");
                *lock(&self.paused_until) = Some(Instant::now() + wait);
                Err(Failure::Limited(self.name, wait.as_secs().div_ceil(60)))
            }
            status => {
                tracing::warn!(source = self.name, status, "a source answered with an error");
                Err(Failure::Unreachable(self.name))
            }
        }
    }

    /// Reads a whole answer, within a size and a time.
    async fn read(&self, url: &Url, max_bytes: u64, time: Duration) -> Result<Vec<u8>, Failure> {
        let mut found = self.get(url, Some(SEARCH_WAIT)).await?;
        let exchange = async {
            let mut body = Vec::new();
            while let Some(piece) = found.chunk().await.map_err(|_| Failure::Unreachable(self.name))? {
                if body.len() as u64 + piece.len() as u64 > max_bytes {
                    return Err(Failure::Unusable(self.name));
                }
                body.extend_from_slice(&piece);
            }
            Ok(body)
        };
        tokio::time::timeout(time, exchange).await.map_err(|_| Failure::Unreachable(self.name))?
    }
}

/// How long a `Retry-After` header asks for, given in seconds or as a date.
fn retry_after(value: &str) -> Option<Duration> {
    match value.trim().parse() {
        Ok(seconds) => Some(Duration::from_secs(seconds)),
        Err(_) => {
            let at = httpdate::parse_http_date(value.trim()).ok()?;
            Some(at.duration_since(SystemTime::now()).unwrap_or_default())
        }
    }
}

/// Text from a source, on one line and not without end.
fn short(value: &str) -> Option<String> {
    let text = clean(value)?;
    Some(match text.char_indices().nth(300) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    })
}

/// A name that is safe as one file or folder on any system, of at most `max` bytes.
pub fn file_name(raw: &str, max: usize) -> String {
    let mut name: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut end = max.min(name.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name.truncate(end);
    // A leading dot would hide it from scans; Windows drops a trailing one.
    let name = name.trim_matches(|c: char| c == '.' || c == ' ').to_owned();
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|rest| {
        let mut rest = rest.chars();
        matches!(rest.next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
    });
    let reserved = numbered || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$");
    match (name.is_empty(), reserved) {
        (true, _) => "Unknown".into(),
        (false, true) => format!("_{name}"),
        _ => name,
    }
}

/// The part of `items` on one page.
fn page_of<T>(items: impl Iterator<Item = T>, page: u32) -> (Vec<T>, bool) {
    let mut found: Vec<T> = items.skip(page as usize * PAGE).take(PAGE + 1).collect();
    let more = found.len() > PAGE;
    found.truncate(PAGE);
    (found, more)
}

/// What the server holds for sources while it runs.
pub struct Content {
    /// The sources built in. Plugins add more.
    providers: [Arc<dyn ContentProvider>; 3],
    plugins: Arc<Plugins>,
    /// Searches each person has in progress.
    waiting: Waiting,
    /// Separate from the rest, so that a waiting worker does not keep the server alive.
    pub downloads_waiting: Arc<Notify>,
}

impl Content {
    pub fn new(config: &Config, plugins: Arc<Plugins>) -> anyhow::Result<Self> {
        let outbound = Outbound::new(config.outbound_networks()?);
        Ok(Self {
            providers: [
                Arc::new(gutenberg::Gutenberg::new(config, &outbound)?),
                Arc::new(standard_ebooks::StandardEbooks::new(config, &outbound)?),
                Arc::new(librivox::Librivox::new(config, &outbound)?),
            ],
            plugins,
            waiting: Waiting::default(),
            downloads_waiting: Arc::default(),
        })
    }

    fn built_in(&self, id: &str) -> Option<Arc<dyn ContentProvider>> {
        self.providers.iter().find(|provider| provider.about().id == id).cloned()
    }

    /// One of a person's places for searching. Given back when dropped.
    pub fn turn(&self, person: &str) -> Result<Turn> {
        metadata::take_turn(&self.waiting, person)
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ContentProviderInfo {
    pub id: String,
    pub name: String,
    pub kind: ContentKind,
    pub note: String,
    pub search_by: Vec<SearchBy>,
    pub enabled: bool,
    /// Added by a plugin, and turned on and off with it.
    pub plugin: bool,
}

async fn enabled_ids(db: &Db) -> sqlx::Result<Vec<String>> {
    db::query_scalar("SELECT id FROM content_providers WHERE enabled").fetch_all(&db.read).await
}

fn info(about: &About, enabled: bool, plugin: bool) -> ContentProviderInfo {
    ContentProviderInfo {
        id: about.id.to_string(),
        name: about.name.to_string(),
        kind: about.kind,
        note: about.note.to_string(),
        search_by: about.search_by.to_vec(),
        enabled,
        plugin,
    }
}

/// Every source, or with `only_enabled` those that are on.
pub async fn providers(content: &Content, db: &Db, only_enabled: bool) -> Result<Vec<ContentProviderInfo>> {
    let enabled = enabled_ids(db).await?;
    let mut found: Vec<ContentProviderInfo> = content
        .providers
        .iter()
        .map(|provider| {
            let about = provider.about();
            info(about, enabled.iter().any(|id| *id == about.id), false)
        })
        .filter(|info| info.enabled || !only_enabled)
        .collect();
    // Only those that are ready: the rest are dealt with under Plugins.
    found.extend(content.plugins.content_sources().await?.iter().map(|p| info(p.about(), true, true)));
    Ok(found)
}

pub async fn set_enabled(content: &Content, db: &Db, id: &str, enabled: bool) -> Result<()> {
    if content.built_in(id).is_none() {
        return Err(AppError::not_found("source_not_found", "There is no such source."));
    }
    db::query(
        "INSERT INTO content_providers (id, enabled) VALUES (?, ?)
         ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled",
    )
    .bind(id)
    .bind(enabled)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// The source, if an administrator has turned it on.
pub async fn enabled_provider(content: &Content, db: &Db, id: &str) -> Result<Arc<dyn ContentProvider>> {
    let Some(provider) = content.built_in(id) else {
        // A plugin's source exists only while the plugin is ready.
        return content.plugins.content_source(id).await;
    };
    if enabled_ids(db).await?.iter().any(|on| on == id) {
        Ok(provider)
    } else {
        Err(AppError::conflict(
            "source_off",
            "That source is off. An administrator can turn it on in Settings, under Content sources.",
        ))
    }
}

pub async fn search(
    provider: &dyn ContentProvider,
    query: &str,
    by: SearchBy,
    page: u32,
) -> Result<ContentResults> {
    let query = clean(query).unwrap_or_default();
    if query.chars().count() > MAX_QUERY || page > 500 {
        return Err(AppError::invalid("invalid_search", "Search for something shorter."));
    }
    let by = if provider.about().search_by.contains(&by) { by } else { provider.about().search_by[0] };
    Ok(provider.search(&query, by, page).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_their_folder() {
        for (raw, safe) in [
            ("../../etc/passwd", "etc passwd"),
            ("a\\b:c*d?", "a b c d"),
            ("  .hidden. ", "hidden"),
            ("..", "Unknown"),
            ("", "Unknown"),
            ("con", "_con"),
            ("LPT1.txt", "_LPT1.txt"),
            ("com¹", "_com¹"),
            ("CONOUT$", "_CONOUT$"),
            ("Comet", "Comet"),
            ("Emma\u{0}\n", "Emma"),
        ] {
            assert_eq!(file_name(raw, 100), safe, "{raw:?}");
        }
        assert!(file_name(&"é".repeat(200), 101).len() <= 101);
    }

    #[test]
    fn a_wait_can_be_seconds_or_a_date() {
        assert_eq!(retry_after("90"), Some(Duration::from_secs(90)));
        assert_eq!(retry_after("Thu, 01 Jan 1970 00:00:00 GMT"), Some(Duration::ZERO));
        assert!(retry_after("Fri, 01 Jan 2100 00:00:00 GMT").is_some_and(|wait| wait > MAX_PAUSE));
        assert_eq!(retry_after("soon"), None);
    }

    #[test]
    fn files_come_only_from_the_source_and_its_hosts() {
        let strict = Outbound::default();
        let service =
            Service::new(&strict, "Test", "https://librivox.org", "URL", Duration::ZERO, &["archive.org"])
                .unwrap();
        for good in ["https://librivox.org/api", "https://archive.org/x", "https://ia800.us.archive.org/x"] {
            assert!(service.owns(&Url::parse(good).unwrap()), "{good}");
        }
        for bad in ["http://archive.org/x", "https://evilarchive.org/x", "https://archive.org.example.com/x"]
        {
            assert!(!service.owns(&Url::parse(bad).unwrap()), "{bad}");
        }
    }
}
