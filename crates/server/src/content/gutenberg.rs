//! Project Gutenberg. Its website is for people only, so nothing is asked of it: the
//! catalogue file it publishes for programs, and the books, both come from its own mirror,
//! one request at a time and no more than it counts as a few in a day.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use shelfphonic_media::text::name_key;
use shelfphonic_storage::{Fetched, Outbound, Url};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{
    About, ContentItem, ContentKind, ContentProvider, ContentResults, Failure, FileKind, PAUSE, Plan,
    PlanFile, SEARCH_WAIT, SearchBy, Service, file_name, lock, page_of, short,
};
use crate::config::Config;

const NAME: &str = "Project Gutenberg";

static ABOUT: About = About {
    id: Cow::Borrowed("gutenberg"),
    name: Cow::Borrowed(NAME),
    kind: ContentKind::Ebooks,
    note: Cow::Borrowed(
        "Ebooks that are free in the United States. Check the law where you are. \
           The first search fetches the whole catalogue, which can take a minute.",
    ),
    search_by: &[SearchBy::Any],
    // Its terms call more than about this many "many books".
    daily_limit: 100,
};

/// The mirror's own example of polite fetching waits this long.
const SPACING: Duration = Duration::from_secs(2);
const MAX_CATALOG: u64 = 96 * 1024 * 1024;
const CATALOG_WITHIN: Duration = Duration::from_secs(10 * 60);
/// The catalogue is published once a week.
const FRESH: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const TRY_AGAIN: Duration = Duration::from_secs(60 * 60);
const MAX_BOOKS: usize = 500_000;

struct Book {
    id: u32,
    title: String,
    authors: Vec<String>,
    language: String,
    /// Title and authors, as searches compare them.
    key: String,
}

struct Loaded {
    books: Arc<Vec<Book>>,
    /// When to look for a newer catalogue.
    until: Instant,
}

pub struct Gutenberg {
    service: Service,
    catalog_file: PathBuf,
    catalog: Mutex<Option<Loaded>>,
    /// Why there is no catalogue at all, and until when not to ask again.
    failed: std::sync::Mutex<Option<(Instant, Failure)>>,
}

/// `Carroll, Lewis, 1832-1898; Tenniel, John, 1820-1914 [Illustrator]`, without those whose
/// part is named in brackets, and with names the right way round.
fn authors(raw: &str) -> Vec<String> {
    raw.split(';')
        .filter(|person| !person.contains('['))
        .filter_map(|person| {
            let parts: Vec<&str> = person
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty() && !part.contains(|c: char| c.is_ascii_digit()))
                .collect();
            match parts.as_slice() {
                [] => None,
                [one] => short(one),
                [family, given, ..] => {
                    // "Lewis, C. S. (Clive Staples)"
                    let given = given.split('(').next().unwrap_or_default().trim();
                    short(&format!("{given} {family}"))
                }
            }
        })
        .take(10)
        .collect()
}

fn read(path: &Path) -> Option<Vec<Book>> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path).ok()?;
    let headers = reader.headers().ok()?.clone();
    let column = |name: &str| headers.iter().position(|h| h == name);
    let (id, kind, title, language, people) =
        (column("Text#")?, column("Type")?, column("Title")?, column("Language")?, column("Authors")?);
    let mut books: Vec<Book> = reader
        .records()
        .filter_map(Result::ok)
        .filter(|record| record.get(kind) == Some("Text"))
        .filter_map(|record| {
            let title = short(record.get(title)?)?;
            let authors = authors(record.get(people).unwrap_or_default());
            Some(Book {
                id: record.get(id)?.parse().ok()?,
                key: name_key(&format!("{title} {}", authors.join(" "))),
                language: short(record.get(language).unwrap_or_default()).unwrap_or_default(),
                title,
                authors,
            })
        })
        .take(MAX_BOOKS)
        .collect();
    // Newest first, which is how they are browsed.
    books.sort_unstable_by_key(|book| std::cmp::Reverse(book.id));
    (!books.is_empty()).then_some(books)
}

async fn parse(path: PathBuf) -> Option<Vec<Book>> {
    tokio::task::spawn_blocking(move || read(&path)).await.ok().flatten()
}

async fn age(path: &Path) -> Option<Duration> {
    let written = tokio::fs::metadata(path).await.ok()?.modified().ok()?;
    Some(SystemTime::now().duration_since(written).unwrap_or_default())
}

impl Gutenberg {
    pub fn new(config: &Config, outbound: &Outbound) -> anyhow::Result<Self> {
        Ok(Self {
            service: Service::new(
                outbound,
                NAME,
                &config.gutenberg_mirror_url,
                "SHELFPHONIC_GUTENBERG_MIRROR_URL",
                SPACING,
                &[],
            )?,
            catalog_file: config.content_dir().join("gutenberg.csv"),
            catalog: Mutex::new(None),
            failed: std::sync::Mutex::default(),
        })
    }

    async fn download_catalog(&self) -> Result<Vec<Book>, Failure> {
        let failed = |error: std::io::Error| {
            tracing::warn!(%error, "cannot keep the Project Gutenberg catalogue");
            Failure::Unusable(NAME)
        };
        let url = self.service.url(&["cache", "epub", "feeds", "pg_catalog.csv"]);
        let mut found = self.service.get(&url, Some(SEARCH_WAIT)).await?;
        if let Some(dir) = self.catalog_file.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(failed)?;
        }
        let partial = self.catalog_file.with_extension("part");
        let exchange = async {
            let mut file = tokio::fs::File::create(&partial).await.map_err(failed)?;
            let mut written = 0u64;
            while let Some(piece) = found.chunk().await.map_err(|_| Failure::Unreachable(NAME))? {
                written += piece.len() as u64;
                if written > MAX_CATALOG {
                    return Err(Failure::Unusable(NAME));
                }
                file.write_all(&piece).await.map_err(failed)?;
            }
            file.flush().await.map_err(failed)
        };
        tokio::time::timeout(CATALOG_WITHIN, exchange).await.map_err(|_| Failure::Unreachable(NAME))??;
        // Only a catalogue that can be read replaces the one before.
        let books = parse(partial.clone()).await.ok_or(Failure::Unusable(NAME))?;
        tokio::fs::rename(&partial, &self.catalog_file).await.map_err(failed)?;
        Ok(books)
    }

    /// The catalogue, fetched when there is none or the one here is a week old. An old one
    /// is used where a newer can't be had.
    async fn books(&self) -> Result<Arc<Vec<Book>>, Failure> {
        let mut catalog = self.catalog.lock().await;
        if let Some(loaded) = &*catalog
            && loaded.until > Instant::now()
        {
            return Ok(loaded.books.clone());
        }
        let age = age(&self.catalog_file).await;
        let kept = match (&*catalog, age) {
            (Some(loaded), _) => Some(loaded.books.clone()),
            (None, Some(_)) => parse(self.catalog_file.clone()).await.map(Arc::new),
            (None, None) => None,
        };
        let fresh_for = age.and_then(|age| FRESH.checked_sub(age));
        let (books, fresh_for) = match (kept, fresh_for) {
            (Some(books), Some(left)) => (books, left),
            (None, _) if let Some(failure) = self.still_failing() => return Err(failure),
            (kept, _) => match (self.download_catalog().await, kept) {
                (Ok(books), _) => (Arc::new(books), FRESH),
                (Err(failure), Some(books)) => {
                    tracing::warn!(%failure, "using an older Project Gutenberg catalogue");
                    (books, TRY_AGAIN)
                }
                (Err(failure), None) => {
                    // Being too busy to ask says nothing about the source.
                    if !matches!(failure, Failure::Busy(_)) {
                        *lock(&self.failed) = Some((Instant::now() + PAUSE, failure.clone()));
                    }
                    return Err(failure);
                }
            },
        };
        *catalog = Some(Loaded { books: books.clone(), until: Instant::now() + fresh_for });
        Ok(books)
    }

    fn still_failing(&self) -> Option<Failure> {
        lock(&self.failed).as_ref().filter(|(until, _)| *until > Instant::now()).map(|(_, why)| why.clone())
    }

    fn item(book: &Book) -> ContentItem {
        ContentItem {
            id: book.id.to_string(),
            title: book.title.clone(),
            authors: book.authors.clone(),
            language: Some(book.language.clone()).filter(|l| !l.is_empty()),
            detail: None,
            page_url: Some(format!("https://www.gutenberg.org/ebooks/{}", book.id)),
        }
    }
}

#[async_trait]
impl ContentProvider for Gutenberg {
    fn about(&self) -> &About {
        &ABOUT
    }

    async fn search(&self, query: &str, _: SearchBy, page: u32) -> Result<ContentResults, Failure> {
        let books = self.books().await?;
        let words: Vec<String> = query.split_whitespace().map(name_key).collect();
        let matching = books.iter().filter(|b| words.iter().all(|word| b.key.contains(word)));
        let (found, has_more) = page_of(matching, page);
        Ok(ContentResults { items: found.into_iter().map(Self::item).collect(), has_more })
    }

    async fn plan(&self, id: &str) -> Result<Plan, Failure> {
        let books = self.books().await?;
        // Only as a search spells it, so that one book has one name in the queue.
        let book = id
            .parse::<u32>()
            .ok()
            .filter(|number| number.to_string() == id)
            .and_then(|id| books.iter().find(|b| b.id == id))
            .ok_or(Failure::NotFound(NAME))?;
        let number = book.id.to_string();
        let at = |ending: &str| self.service.url(&["cache", "epub", &number, &format!("pg{number}{ending}")]);
        Ok(Plan {
            title: book.title.clone(),
            authors: book.authors.clone(),
            files: vec![PlanFile {
                name: format!("{}.epub", file_name(&book.title, 100)),
                // With pictures where there are any, in the newest form first.
                urls: vec![at("-images-3.epub"), at("-images.epub"), at(".epub")],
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
    fn names_people_and_leaves_out_other_parts() {
        assert_eq!(
            authors("Carroll, Lewis, 1832-1898; Tenniel, John, 1820-1914 [Illustrator]"),
            ["Lewis Carroll"]
        );
        assert_eq!(
            authors("Lewis, C. S. (Clive Staples), 1898-1963; Homer, 750? BCE-650? BCE"),
            ["C. S. Lewis", "Homer"]
        );
        assert_eq!(authors(""), Vec::<String>::new());
    }
}
