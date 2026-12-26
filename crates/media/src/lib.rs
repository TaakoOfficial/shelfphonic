//! Reads metadata out of untrusted media files.

mod archive;
pub mod audio;
pub mod calibre;
pub mod comic;
pub mod cover;
pub mod epub;
pub mod fb2;
pub mod fb2_pages;
pub mod feed;
pub mod fingerprint;
pub mod font;
pub mod launcher;
pub mod mobi;
mod mobi_huff;
pub mod mobi_pages;
pub mod naming;
pub mod overlay;
pub mod pdf;
pub mod pdf_cover;
pub mod rating;
pub mod reading;
mod sevenz;
pub mod text;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("{0} is not installed or could not be started")]
    ToolUnavailable(&'static str),
    #[error("timed out while reading the file")]
    Timeout,
    #[error("this book is protected by its seller and can't be opened")]
    Protected,
    #[error("this book is compressed in a way that can't be read here")]
    Unsupported,
    #[error("unreadable or corrupt file: {0}")]
    Corrupt(String),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// What an ebook file holds about itself.
#[derive(Debug, Default)]
pub struct EbookInfo {
    pub tags: BookTags,
    /// The picture as stored in the file, not yet checked.
    pub cover: Option<Vec<u8>>,
}

/// What a file says about the book it belongs to. Everything is optional.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BookTags {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    pub narrators: Vec<String>,
    pub series: Option<SeriesTag>,
    pub description: Option<String>,
    pub publisher: Option<String>,
    pub published_year: Option<i32>,
    pub language: Option<String>,
    pub isbn: Option<String>,
    pub asin: Option<String>,
    pub genres: Vec<String>,
    /// The youngest age the book suits, if the file says.
    pub age_rating: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesTag {
    pub name: String,
    pub sequence: Option<String>,
}

/// `und` is how files say that nobody filled the language in.
fn is_language(code: &str) -> bool {
    !code.trim().eq_ignore_ascii_case("und")
}

impl BookTags {
    /// Keeps every value already present and takes the rest from `other`.
    pub fn or(self, other: BookTags) -> BookTags {
        fn list(a: Vec<String>, b: Vec<String>) -> Vec<String> {
            if a.is_empty() { b } else { a }
        }
        BookTags {
            title: self.title.or(other.title),
            subtitle: self.subtitle.or(other.subtitle),
            authors: list(self.authors, other.authors),
            narrators: list(self.narrators, other.narrators),
            series: self.series.or(other.series),
            description: self.description.or(other.description),
            publisher: self.publisher.or(other.publisher),
            published_year: self.published_year.or(other.published_year),
            language: self.language.or(other.language),
            isbn: self.isbn.or(other.isbn),
            asin: self.asin.or(other.asin),
            genres: list(self.genres, other.genres),
            // Where two sources disagree the stricter one holds.
            age_rating: self.age_rating.max(other.age_rating),
        }
    }
}
