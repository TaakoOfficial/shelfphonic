//! Standard Ebooks. Only its feed of new releases is open to everyone; its full catalogue
//! feeds are for its supporters, who sign in with an email address, which this server does
//! not hold or send. So the newest releases are what can be offered.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use shelfphonic_media::text::name_key;
use shelfphonic_storage::{Fetched, Outbound, Url};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{
    About, ContentItem, ContentKind, ContentProvider, ContentResults, Failure, FileKind, Plan, PlanFile,
    SearchBy, Service, file_name, page_of, short,
};
use crate::config::Config;

const NAME: &str = "Standard Ebooks";

static ABOUT: About = About {
    id: Cow::Borrowed("standard_ebooks"),
    name: Cow::Borrowed(NAME),
    kind: ContentKind::Ebooks,
    note: Cow::Borrowed(
        "Only the newest releases, which is the feed Standard Ebooks opens to everyone. \
           Its whole catalogue is for its supporters.",
    ),
    search_by: &[SearchBy::Any],
    daily_limit: 100,
};

const SPACING: Duration = Duration::from_secs(5);
const FEED_FOR: Duration = Duration::from_secs(60 * 60);
const MAX_FEED: u64 = 2 * 1024 * 1024;
const WITHIN: Duration = Duration::from_secs(30);
const MAX_ENTRIES: usize = 100;

#[derive(Default, Clone)]
struct Entry {
    /// `author/title`, the rest of its page's address.
    id: String,
    title: String,
    authors: Vec<String>,
    summary: Option<String>,
    /// The address of the EPUB, as the feed gives it.
    epub: String,
}

pub struct StandardEbooks {
    service: Service,
    feed: Mutex<Option<(Instant, Arc<Vec<Entry>>)>>,
}

/// The part of an ebook's address after `/ebooks/`, if it is made of plain names.
fn slug(address: &str) -> Option<String> {
    let (_, rest) = address.split_once("/ebooks/")?;
    let plain = rest.len() <= 300
        && rest.split('/').count() >= 2
        && rest.split('/').all(|part| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
        });
    plain.then(|| rest.to_owned())
}

fn attribute(tag: &BytesStart, name: &str) -> Option<String> {
    let found = tag.attributes().flatten().find(|a| a.key.as_ref() == name)?;
    let raw = found.value.into_owned();
    Some(quick_xml::escape::unescape(&raw).map(|v| v.into_owned()).unwrap_or(raw))
}

/// Reads an Atom feed of ebooks. Entities the document defines are not expanded.
fn parse(text: &str) -> Vec<Entry> {
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    let mut found = Vec::new();
    let mut entry: Option<Entry> = None;
    // The elements around the text being read, inside an entry.
    let mut path: Vec<String> = Vec::new();
    let mut field = String::new();
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(tag) if entry.is_none() => {
                if tag.name().as_ref() == "entry" {
                    entry = Some(Entry::default());
                }
            }
            Event::Start(tag) => {
                if path.len() < 8 {
                    path.push(tag.name().as_ref().to_owned());
                }
                field.clear();
            }
            Event::Empty(tag) => {
                if let Some(entry) = &mut entry
                    && path.is_empty()
                    && tag.name().as_ref() == "link"
                    && attribute(&tag, "rel").as_deref() == Some("enclosure")
                    && attribute(&tag, "type").as_deref() == Some("application/epub+zip")
                    && let Some(href) = attribute(&tag, "href")
                    // The other is for devices that handle more of the standard.
                    && entry.epub.is_empty()
                    && !href.contains("_advanced")
                {
                    entry.epub = href;
                }
            }
            Event::Text(part) if field.len() < 4096 => field.push_str(&part),
            Event::GeneralRef(part) if field.len() < 4096 => {
                if let Ok(Some(c)) = part.resolve_char_ref() {
                    field.push(c);
                } else if let Some(text) = quick_xml::escape::resolve_predefined_entity(&part) {
                    field.push_str(text);
                }
            }
            Event::End(tag) => {
                let Some(current) = &mut entry else { continue };
                if path.is_empty() {
                    if tag.name().as_ref() == "entry" {
                        let done = entry.take().unwrap_or_default();
                        if !done.id.is_empty() && !done.title.is_empty() && !done.epub.is_empty() {
                            found.push(done);
                        }
                        if found.len() >= MAX_ENTRIES {
                            break;
                        }
                    }
                    continue;
                }
                match path.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                    ["id"] => current.id = slug(field.trim()).unwrap_or_default(),
                    ["title"] => current.title = short(&field).unwrap_or_default(),
                    ["summary"] => current.summary = short(&field),
                    ["author", "name"] if current.authors.len() < 10 => {
                        current.authors.extend(short(&field));
                    }
                    _ => {}
                }
                path.pop();
                field.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    found
}

impl StandardEbooks {
    pub fn new(config: &Config, outbound: &Outbound) -> anyhow::Result<Self> {
        Ok(Self {
            service: Service::new(
                outbound,
                NAME,
                &config.standard_ebooks_url,
                "SHELFPHONIC_STANDARD_EBOOKS_URL",
                SPACING,
                &[],
            )?,
            feed: Mutex::new(None),
        })
    }

    async fn entries(&self) -> Result<Arc<Vec<Entry>>, Failure> {
        let mut feed = self.feed.lock().await;
        if let Some((at, entries)) = &*feed
            && at.elapsed() < FEED_FOR
        {
            return Ok(entries.clone());
        }
        let url = self.service.url(&["feeds", "atom", "new-releases"]);
        let body = self.service.read(&url, MAX_FEED, WITHIN).await?;
        let entries = parse(&String::from_utf8_lossy(&body));
        if entries.is_empty() {
            return Err(Failure::Unusable(NAME));
        }
        let entries = Arc::new(entries);
        *feed = Some((Instant::now(), entries.clone()));
        Ok(entries)
    }
}

#[async_trait]
impl ContentProvider for StandardEbooks {
    fn about(&self) -> &About {
        &ABOUT
    }

    async fn search(&self, query: &str, _: SearchBy, page: u32) -> Result<ContentResults, Failure> {
        let entries = self.entries().await?;
        let words: Vec<String> = query.split_whitespace().map(name_key).collect();
        let matching = entries.iter().filter(|e| {
            let key = name_key(&format!("{} {}", e.title, e.authors.join(" ")));
            words.iter().all(|word| key.contains(word))
        });
        let (found, has_more) = page_of(matching, page);
        let items = found
            .into_iter()
            .map(|e| ContentItem {
                id: e.id.clone(),
                title: e.title.clone(),
                authors: e.authors.clone(),
                language: None,
                detail: e.summary.clone(),
                page_url: Some(format!("https://standardebooks.org/ebooks/{}", e.id)),
            })
            .collect();
        Ok(ContentResults { items, has_more })
    }

    async fn plan(&self, id: &str) -> Result<Plan, Failure> {
        let entries = self.entries().await?;
        let entry = entries.iter().find(|e| e.id == id).ok_or(Failure::NotFound(NAME))?;
        let url = Url::parse(&entry.epub).map_err(|_| Failure::Unusable(NAME))?;
        Ok(Plan {
            title: entry.title.clone(),
            authors: entry.authors.clone(),
            files: vec![PlanFile {
                name: format!("{}.epub", file_name(&entry.title, 100)),
                urls: vec![url],
                kind: FileKind::Epub,
                optional: false,
            }],
        })
    }

    async fn file(&self, url: &Url) -> Result<Fetched, Failure> {
        self.service.get(url, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_feed_and_only_what_is_usable() {
        let found = parse(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Newest</title>
            <author><name>The publisher</name></author>
            <entry><id>https://standardebooks.org/ebooks/jane-austen/emma</id><title>Emma &amp; Co</title>
              <author><name>Jane Austen</name><uri>https://x</uri></author>
              <summary type="text">A match.</summary><content type="html">&lt;p&gt;x&lt;/p&gt;</content>
              <link href="https://standardebooks.org/a_advanced.epub" rel="enclosure" type="application/epub+zip"/>
              <link href="https://standardebooks.org/a.epub?source=feed" rel="enclosure" type="application/epub+zip"/>
            </entry>
            <entry><id>https://standardebooks.org/ebooks/../x</id><title>Bad</title>
              <link href="https://standardebooks.org/b.epub" rel="enclosure" type="application/epub+zip"/></entry>
            <entry><id>https://standardebooks.org/ebooks/a/b</id><title>No file</title></entry></feed>"#,
        );
        let [emma] = found.as_slice() else { panic!("{}", found.len()) };
        assert_eq!((emma.id.as_str(), emma.title.as_str()), ("jane-austen/emma", "Emma & Co"));
        assert_eq!(emma.authors, ["Jane Austen"]);
        assert_eq!(emma.epub, "https://standardebooks.org/a.epub?source=feed");
    }
}
