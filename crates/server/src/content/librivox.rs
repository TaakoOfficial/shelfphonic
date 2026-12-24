//! LibriVox, through the API it publishes for programs, with the several seconds between
//! requests it asks for. Its recordings are kept at the Internet Archive, which is asked for
//! one file at a time, under the application's name.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Deserializer};
use shelfphonic_media::text::clean;
use shelfphonic_storage::{Fetched, Outbound, Url};
use tokio::time::Instant;

use super::{
    About, ContentItem, ContentKind, ContentProvider, ContentResults, Failure, FileKind, PAGE, Plan,
    PlanFile, SearchBy, Service, file_name, lock, short,
};
use crate::config::Config;

static ABOUT: About = About {
    id: "librivox",
    name: "LibriVox",
    kind: ContentKind::Audiobooks,
    note: "Public domain audiobooks read by volunteers. A title search matches the start of \
           the title; an author search, the whole family name.",
    search_by: &[SearchBy::Title, SearchBy::Author],
    daily_limit: 50,
};

/// "Separate their requests by several seconds."
const SPACING: Duration = Duration::from_secs(5);
/// Between files from the Internet Archive.
const FILE_SPACING: Duration = Duration::from_secs(1);
const MAX_JSON: u64 = 4 * 1024 * 1024;
const WITHIN: Duration = Duration::from_secs(60);
const CACHE_FOR: Duration = Duration::from_secs(10 * 60);
const CACHE_ENTRIES: usize = 32;
const MAX_SECTIONS: usize = 1000;
const ARCHIVE: &[&str] = &["archive.org"];

/// The API writes numbers as text, and leaves things out or null.
fn text<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(from)? {
        serde_json::Value::String(text) => text,
        serde_json::Value::Number(number) => number.to_string(),
        _ => String::new(),
    })
}

fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(from)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct Books {
    #[serde(default, deserialize_with = "list")]
    books: Vec<Book>,
}

#[derive(Deserialize)]
struct Book {
    #[serde(default, deserialize_with = "text")]
    id: String,
    #[serde(default, deserialize_with = "text")]
    title: String,
    #[serde(default, deserialize_with = "text")]
    language: String,
    #[serde(default, deserialize_with = "text")]
    totaltime: String,
    #[serde(default, deserialize_with = "text")]
    url_librivox: String,
    #[serde(default, deserialize_with = "text")]
    coverart_jpg: String,
    #[serde(default, deserialize_with = "list")]
    authors: Vec<Person>,
    #[serde(default, deserialize_with = "list")]
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Person {
    #[serde(default, deserialize_with = "text")]
    first_name: String,
    #[serde(default, deserialize_with = "text")]
    last_name: String,
}

#[derive(Deserialize)]
struct Section {
    #[serde(default, deserialize_with = "text")]
    section_number: String,
    #[serde(default, deserialize_with = "text")]
    title: String,
    #[serde(default, deserialize_with = "text")]
    listen_url: String,
}

impl Book {
    fn authors(&self) -> Vec<String> {
        self.authors
            .iter()
            .filter_map(|p| short(&format!("{} {}", p.first_name, p.last_name)))
            .take(10)
            .collect()
    }

    fn item(&self) -> Option<ContentItem> {
        if !is_id(&self.id) {
            return None;
        }
        Some(ContentItem {
            id: self.id.clone(),
            title: short(&self.title)?,
            authors: self.authors(),
            language: short(&self.language),
            detail: short(&self.totaltime).map(|time| format!("Runs {time}")),
            page_url: Some(self.url_librivox.clone()).filter(|u| u.starts_with("https://librivox.org/")),
        })
    }
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 9 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Recent answers, by the address that was asked.
type Cached = HashMap<String, (Instant, Arc<Vec<u8>>)>;

pub struct Librivox {
    /// The API and the files, so that both keep to one pace and stop together.
    service: Service,
    cache: Mutex<Cached>,
}

impl Librivox {
    pub fn new(config: &Config, outbound: &Outbound) -> anyhow::Result<Self> {
        let service = Service::new(
            outbound,
            ABOUT.name,
            &config.librivox_url,
            "SHELFPHONIC_LIBRIVOX_URL",
            SPACING,
            ARCHIVE,
        )?;
        Ok(Self { service, cache: Mutex::default() })
    }

    async fn ask(&self, query: &[(&str, &str)]) -> Result<Vec<Book>, Failure> {
        let mut url = self.service.url(&["api", "feed", "audiobooks"]);
        url.query_pairs_mut().extend_pairs(query).append_pair("format", "json");
        let key = url.as_str().to_owned();
        let cached = lock(&self.cache)
            .get(&key)
            .filter(|(at, _)| at.elapsed() < CACHE_FOR)
            .map(|(_, body)| body.clone());
        let body = match cached {
            Some(body) => body,
            None => {
                let body = match self.service.read(&url, MAX_JSON, WITHIN).await {
                    Ok(body) => Arc::new(body),
                    // How the API says that nothing matched.
                    Err(Failure::NotFound(_)) => Arc::new(b"{}".to_vec()),
                    Err(failure) => return Err(failure),
                };
                let mut cache = lock(&self.cache);
                cache.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
                if cache.len() >= CACHE_ENTRIES {
                    cache.clear();
                }
                cache.insert(key, (Instant::now(), body.clone()));
                body
            }
        };
        serde_json::from_slice::<Books>(&body)
            .map(|found| found.books)
            .map_err(|_| Failure::Unusable(ABOUT.name))
    }

    /// An address the API gives for a file, if it is at the source or the Internet Archive.
    fn address(&self, raw: &str) -> Option<Url> {
        let mut url = Url::parse(raw).ok()?;
        // Some are written without the s, which the Archive would redirect to anyway.
        let archive = url.host_str().is_some_and(|h| h == "archive.org" || h.ends_with(".archive.org"));
        if archive && url.scheme() == "http" {
            url.set_scheme("https").ok()?;
        }
        self.service.owns(&url).then_some(url)
    }
}

#[async_trait]
impl ContentProvider for Librivox {
    fn about(&self) -> &'static About {
        &ABOUT
    }

    async fn search(&self, query: &str, by: SearchBy, page: u32) -> Result<ContentResults, Failure> {
        // One more than a page, to know whether there is another.
        let limit = (PAGE + 1).to_string();
        let offset = (page as usize * PAGE).to_string();
        let mut wanted = vec![("limit", limit.as_str()), ("offset", offset.as_str())];
        let from_start = format!("^{}", query.trim_start_matches('^'));
        match (query.is_empty(), by) {
            // The newest recordings.
            (true, _) => wanted.push(("sort_order", "desc")),
            (false, SearchBy::Author) => wanted.push(("author", query.trim_start_matches('^'))),
            (false, _) => wanted.push(("title", from_start.as_str())),
        }
        let books = self.ask(&wanted).await?;
        let has_more = books.len() > PAGE;
        let items = books.iter().take(PAGE).filter_map(Book::item).collect();
        Ok(ContentResults { items, has_more })
    }

    async fn plan(&self, id: &str) -> Result<Plan, Failure> {
        if !is_id(id) {
            return Err(Failure::NotFound(ABOUT.name));
        }
        let books = self.ask(&[("id", id), ("extended", "1"), ("coverart", "1")]).await?;
        let book = books.into_iter().find(|b| b.id == id).ok_or(Failure::NotFound(ABOUT.name))?;
        let title = clean(&book.title).and_then(|t| short(&t)).ok_or(Failure::Unusable(ABOUT.name))?;
        if book.sections.is_empty() || book.sections.len() > MAX_SECTIONS {
            return Err(Failure::Unusable(ABOUT.name));
        }
        let width = book.sections.len().to_string().len().max(2);
        let mut files = Vec::with_capacity(book.sections.len() + 1);
        for (index, section) in book.sections.iter().enumerate() {
            let url = self.address(&section.listen_url).ok_or(Failure::Unusable(ABOUT.name))?;
            // Counted here so that no two files get one name.
            let name = format!("{:0width$}", index + 1);
            let name = match short(&section.title) {
                Some(title) => format!("{name} - {}.mp3", file_name(&title, 80)),
                None => format!("{name} - {}.mp3", file_name(&section.section_number, 8)),
            };
            files.push(PlanFile { name, urls: vec![url], kind: FileKind::Mp3, optional: false });
        }
        if let Some(cover) = self.address(&book.coverart_jpg) {
            files.push(PlanFile {
                name: "cover.jpg".into(),
                urls: vec![cover],
                kind: FileKind::Jpeg,
                optional: true,
            });
        }
        Ok(Plan { title, authors: book.authors(), files })
    }

    async fn file(&self, url: &Url) -> Result<Fetched, Failure> {
        // LibriVox asks for several seconds between requests to its own site.
        let own = url.host_str().is_some_and(|h| h == "librivox.org" || h.ends_with(".librivox.org"));
        let spacing = if own { SPACING } else { FILE_SPACING };
        self.service.get_paced(url, spacing, None).await
    }
}
