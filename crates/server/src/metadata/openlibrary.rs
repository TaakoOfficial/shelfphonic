//! Open Library (openlibrary.org), used within the rules it publishes for callers who don't
//! give a contact address: one request a second, answers cached, covers only as a person
//! looks at them. See docs/architecture/external-assumptions.md.

use std::time::Duration;

use serde::Deserialize;
use shelfphonic_media::cover::MAX_SOURCE_BYTES;
use shelfphonic_media::text::{clean, html_to_text};
use shelfphonic_storage::{Outbound, Url};

use super::polite::{Polite, below};
use super::{Match, Pace, Source};
use crate::config::Config;
use crate::error::Result;

const SPACING: Duration = Duration::from_secs(1);
const MAX_COVER: u64 = MAX_SOURCE_BYTES / 2;
const RESULTS: usize = 8;
/// Covers may be handed on to the Internet Archive, which runs Open Library.
const ELSEWHERE: &[&str] = &["archive.org", "openlibrary.org"];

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

pub(super) struct OpenLibrary {
    polite: Polite,
    api: Url,
    covers: Url,
}

pub fn is_work_key(id: &str) -> bool {
    id.strip_prefix("OL")
        .and_then(|rest| rest.strip_suffix('W'))
        .is_some_and(|n| !n.is_empty() && n.len() <= 12 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn short(value: &str) -> Option<String> {
    clean(value).filter(|v| v.len() <= 500)
}

fn read(doc: Doc) -> Option<Match> {
    let id = doc.key.strip_prefix("/works/")?.to_owned();
    let title = short(doc.title.as_deref()?)?;
    is_work_key(&id).then(|| Match {
        source: Source::Openlibrary,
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
        description: None,
        age_rating: None,
        age_statement: None,
    })
}

impl OpenLibrary {
    pub fn new(config: &Config, outbound: Outbound) -> anyhow::Result<Self> {
        let base =
            |address: &str, name: &str| outbound.check(address).map_err(|e| anyhow::anyhow!("{name}: {e}"));
        Ok(Self {
            api: base(&config.openlibrary_url, "SHELFPHONIC_OPENLIBRARY_URL")?,
            covers: base(&config.openlibrary_covers_url, "SHELFPHONIC_OPENLIBRARY_COVERS_URL")?,
            polite: Polite::new(Source::Openlibrary.name(), outbound, SPACING, ELSEWHERE),
        })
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
        let found: Search = serde_json::from_slice(&self.polite.cached(url, pace).await?)
            .map_err(|_| self.polite.unusable())?;
        Ok(found.docs.into_iter().filter_map(read).take(RESULTS).collect())
    }

    /// The description of one work, which a search does not give. `id` is a work key.
    pub async fn description(&self, id: &str, pace: Pace) -> Result<Option<String>> {
        let url = below(&self.api, &["works", &format!("{id}.json")]);
        let work: Work = serde_json::from_slice(&self.polite.cached(url, pace).await?)
            .map_err(|_| self.polite.unusable())?;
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
        self.polite.fetch(url, MAX_COVER, pace).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
