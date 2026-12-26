//! Asking an outside service within its rules: a pause between requests, people ahead of
//! runs over many books, and answers kept for ten minutes so that nothing is asked twice.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use shelfphonic_storage::{Limits, Outbound, OutboundError, Url};
use tokio::time::Instant;

use super::{Pace, busy};
use crate::error::{AppError, Result};

/// Names the application, and neither who runs it nor who is asking.
const AGENT: &str = concat!("Shelfphonic/", env!("CARGO_PKG_VERSION"));
const TIME: Duration = Duration::from_secs(20);
pub(super) const MAX_ANSWER: u64 = 2 * 1024 * 1024;
const CACHE_FOR: Duration = Duration::from_secs(600);
const CACHE_ENTRIES: usize = 32;
/// Longer than this in the queue, or two turns if that is longer, and the person is told to
/// try again.
const MAX_WAIT: Duration = Duration::from_secs(5);

type Cached = HashMap<String, (Instant, Arc<Vec<u8>>)>;

pub(super) struct Polite {
    /// The service's name, for what people are told.
    name: &'static str,
    outbound: Outbound,
    spacing: Duration,
    /// Hosts that redirects may lead to, beside the address asked.
    elsewhere: &'static [&'static str],
    /// When the next request may go.
    next: Mutex<Instant>,
    cache: Mutex<Cached>,
}

impl Polite {
    pub fn new(
        name: &'static str,
        outbound: Outbound,
        spacing: Duration,
        elsewhere: &'static [&'static str],
    ) -> Self {
        Self { name, outbound, spacing, elsewhere, next: Mutex::new(Instant::now()), cache: Mutex::default() }
    }

    pub fn unusable(&self) -> AppError {
        let name = self.name;
        AppError::upstream(
            "lookup_failed",
            format!("{name} sent an answer that can't be read. Try again later."),
        )
    }

    pub fn limited(&self) -> AppError {
        let name = self.name;
        AppError::unavailable(
            "lookup_limited",
            format!("{name} is limiting how often this server may ask. Wait a few minutes and try again."),
        )
    }

    fn failed(&self, error: OutboundError) -> AppError {
        let name = self.name;
        match error {
            OutboundError::Status(404) => {
                AppError::not_found("match_not_found", format!("{name} no longer has that."))
            }
            OutboundError::Status(403 | 429) => self.limited(),
            error => {
                tracing::warn!(%error, "cannot reach {name}");
                AppError::upstream(
                    "lookup_unreachable",
                    format!("{name} can't be reached. Check the server's connection and try again."),
                )
            }
        }
    }

    pub async fn cached(&self, url: Url, pace: Pace) -> Result<Arc<Vec<u8>>> {
        let key = url.as_str().to_owned();
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, body)) = cache.get(&key)
                && at.elapsed() < CACHE_FOR
            {
                return Ok(body.clone());
            }
        }
        let body = Arc::new(self.fetch(url, MAX_ANSWER, pace).await?);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
        if cache.len() >= CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), body.clone()));
        Ok(body)
    }

    /// Drops an answer that turned out to be none, so that it is asked for again.
    pub fn forget(&self, url: &Url) {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).remove(url.as_str());
    }

    /// Waits until the queue is empty and takes the next place, so that a run never stands
    /// in front of a person.
    async fn behind_everyone(&self) {
        loop {
            let wait = {
                let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                if *next <= now {
                    *next = now + self.spacing;
                    return;
                }
                *next - now
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// A person's place in the queue: one pause after the one before.
    async fn in_line(&self) -> Result<()> {
        let at = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            let at = (*next).max(now);
            if at - now > MAX_WAIT.max(self.spacing * 2) {
                return Err(busy());
            }
            *next = at + self.spacing;
            at
        };
        tokio::time::sleep_until(at).await;
        Ok(())
    }

    pub async fn fetch(&self, url: Url, max_bytes: u64, pace: Pace) -> Result<Vec<u8>> {
        match pace {
            Pace::Person => self.in_line().await?,
            Pace::Batch => self.behind_everyone().await,
        }
        let origin = url.origin();
        let follow = move |to: &Url| {
            to.origin() == origin
                || to.host_str().is_some_and(|host| {
                    self.elsewhere.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
                })
        };
        let limits = Limits { agent: AGENT, max_bytes, time: TIME, follow: &follow };
        self.outbound.download(url, &limits).await.map_err(|error| self.failed(error))
    }
}

/// `base` with more of a path. `base` was checked when the server started.
pub(super) fn below(base: &Url, parts: &[&str]) -> Url {
    let mut url = base.clone();
    if let Ok(mut path) = url.path_segments_mut() {
        path.pop_if_empty().extend(parts);
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_to_an_address_without_losing_its_folder() {
        let base = Url::parse("http://host/books/").unwrap();
        assert_eq!(below(&base, &["works", "OL1W.json"]).as_str(), "http://host/books/works/OL1W.json");
    }
}
