//! Two national libraries' catalogues, asked over SRU, which answers in MARC 21. Neither needs
//! a key or names an account. The German National Library gives its records away under CC0
//! and states no limit, so it is asked once a second. The Library of Congress asks programs
//! for no more than ten requests a minute. See docs/architecture/external-assumptions.md.

use std::time::Duration;

use shelfphonic_storage::{Outbound, Url};

use super::polite::Polite;
use super::{Match, Pace, Source, marc};
use crate::config::Config;
use crate::error::Result;

/// Editions of one book are separate records, so more are asked for than are shown.
const RECORDS: usize = 40;

pub(super) struct Catalogue {
    source: Source,
    polite: Polite,
    api: Url,
}

impl Catalogue {
    fn new(
        source: Source,
        address: &str,
        setting: &str,
        outbound: Outbound,
        spacing: Duration,
    ) -> anyhow::Result<Self> {
        let api = outbound.check(address).map_err(|e| anyhow::anyhow!("{setting}: {e}"))?;
        Ok(Self { source, api, polite: Polite::new(source.name(), outbound, spacing, &[]) })
    }

    pub fn dnb(config: &Config, outbound: Outbound) -> anyhow::Result<Self> {
        let spacing = Duration::from_secs(1);
        Self::new(Source::Dnb, &config.dnb_url, "SHELFPHONIC_DNB_URL", outbound, spacing)
    }

    pub fn loc(config: &Config, outbound: Outbound) -> anyhow::Result<Self> {
        let spacing = Duration::from_secs(6);
        Self::new(Source::Loc, &config.loc_url, "SHELFPHONIC_LOC_URL", outbound, spacing)
    }

    pub async fn search(&self, title: &str, author: Option<&str>, pace: Pace) -> Result<Vec<Match>> {
        let (title_index, author_index, books, schema) = match self.source {
            Source::Loc => ("dc.title", "dc.creator", "", "marcxml"),
            _ => ("tit", "per", " and mat=books", "MARC21-xml"),
        };
        let Some(title) = term(title) else { return Ok(Vec::new()) };
        let mut cql = format!("{title_index}=\"{title}\"");
        if let Some(author) = author.and_then(term) {
            cql.push_str(&format!(" and {author_index}=\"{author}\""));
        }
        cql.push_str(books);
        let mut url = self.api.clone();
        url.query_pairs_mut()
            .append_pair("version", "1.1")
            .append_pair("operation", "searchRetrieve")
            .append_pair("query", &cql)
            .append_pair("recordSchema", schema)
            .append_pair("maximumRecords", &RECORDS.to_string());
        let body = self.polite.cached(url.clone(), pace).await?;
        let text = String::from_utf8_lossy(&body);
        marc::matches(&text, self.source).map_err(|problem| {
            self.polite.forget(&url);
            match problem {
                // Sent in place of an answer to callers who ask too much.
                marc::Unread::Page => self.polite.limited(),
                marc::Unread::Answer => self.polite.unusable(),
            }
        })
    }
}

/// The words of a search as they go between quotes, without what the query language reads.
fn term(text: &str) -> Option<String> {
    let words: String = text
        .chars()
        .map(|c| if matches!(c, '"' | '\\' | '*' | '^' | '?') || c.is_control() { ' ' } else { c })
        .collect();
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    (!words.is_empty()).then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_cannot_change_the_query() {
        assert_eq!(term("A \"B\" or tit=*\\"), Some("A B or tit=".to_owned()));
        assert_eq!(term("\"*\""), None);
    }
}
