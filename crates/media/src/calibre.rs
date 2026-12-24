//! Reads the `metadata.opf` that Calibre keeps beside each book: an EPUB 2 package document
//! on its own, written from Calibre's database. The format is produced by `metadata_to_opf`
//! in Calibre's `ebooks/metadata/opf2.py`.

use crate::epub::{MAX_XML, Package};
use crate::text::{self, clean};
use crate::{BookTags, MediaError};

/// The most that is read of a `metadata.opf`.
pub const MAX_OPF_BYTES: u64 = MAX_XML;

/// Calibre lets people add any number of tags.
const MAX_GENRES: usize = 50;

pub fn read_opf(xml: &[u8]) -> Result<BookTags, MediaError> {
    let package = Package::parse(xml)?;
    // Only identifiers that say what they are. The UUID beside them holds enough digits to
    // pass for an ISBN now and then.
    let identifier = |schemes: &[&str], parse: fn(&str) -> Option<String>| {
        package
            .identifiers()
            .filter(|(scheme, _)| schemes.iter().any(|s| scheme.eq_ignore_ascii_case(s)))
            .find_map(|(_, value)| parse(value))
    };
    let isbn = identifier(&["isbn"], text::isbn);
    let asin = identifier(&["amazon", "asin", "mobi-asin"], text::asin);
    let genres = package.subjects().filter_map(clean).take(MAX_GENRES).collect();
    let mut tags = package.into_tags();
    if tags.title.is_none() && tags.authors.is_empty() {
        return Err(MediaError::Corrupt("this is not a Calibre metadata file".into()));
    }
    // What Calibre writes when nobody said who wrote it.
    tags.authors.retain(|a| a != "Unknown");
    Ok(BookTags { isbn, asin, genres, ..tags })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPF: &str = r#"<?xml version='1.0' encoding='utf-8'?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="uuid_id" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
    <dc:identifier opf:scheme="calibre" id="calibre_id">12</dc:identifier>
    <dc:identifier opf:scheme="uuid" id="uuid_id">9780306-4061-5700-0000-abcdefabcdef</dc:identifier>
    <dc:title>The Dispossessed</dc:title>
    <dc:creator opf:file-as="Le Guin, Ursula K. &amp; Roe, Jo" opf:role="aut">Ursula K. Le Guin</dc:creator>
    <dc:creator opf:file-as="Le Guin, Ursula K. &amp; Roe, Jo" opf:role="aut">Jo Roe</dc:creator>
    <dc:contributor opf:file-as="calibre" opf:role="bkp">calibre (7.0.0) [https://calibre-ebook.com]</dc:contributor>
    <dc:date>0101-01-01T00:00:00+00:00</dc:date>
    <dc:description>&lt;div&gt;&lt;p&gt;Two worlds.&lt;/p&gt;&lt;p&gt;One wall.&lt;/p&gt;&lt;/div&gt;</dc:description>
    <dc:publisher>Harper</dc:publisher>
    <dc:identifier opf:scheme="ISBN">9780061054884</dc:identifier>
    <dc:identifier opf:scheme="MOBI-ASIN">B000FC11GW</dc:identifier>
    <dc:language>eng</dc:language>
    <dc:subject>Science Fiction</dc:subject>
    <dc:subject>Utopias</dc:subject>
    <meta name="calibre:series" content="Hainish Cycle"/>
    <meta name="calibre:series_index" content="6.0"/>
    <meta name="calibre:title_sort" content="Dispossessed, The"/>
  </metadata>
  <guide><reference type="cover" title="Cover" href="cover.jpg"/></guide>
</package>"#;

    #[test]
    fn reads_what_calibre_writes() {
        let tags = read_opf(OPF.as_bytes()).unwrap();
        assert_eq!(tags.title.as_deref(), Some("The Dispossessed"));
        assert_eq!(tags.authors, ["Ursula K. Le Guin", "Jo Roe"]);
        assert_eq!(tags.description.as_deref(), Some("Two worlds.\n\nOne wall."));
        assert_eq!(tags.publisher.as_deref(), Some("Harper"));
        assert_eq!(tags.published_year, None, "year 101 means unknown");
        assert_eq!(tags.isbn.as_deref(), Some("9780061054884"));
        assert_eq!(tags.asin.as_deref(), Some("B000FC11GW"));
        assert_eq!(tags.language.as_deref(), Some("eng"));
        assert_eq!(tags.genres, ["Science Fiction", "Utopias"]);
        let series = tags.series.unwrap();
        assert_eq!((series.name.as_str(), series.sequence.as_deref()), ("Hainish Cycle", Some("6")));
    }

    #[test]
    fn refuses_what_is_not_one() {
        assert!(read_opf(b"<package><metadata/></package>").is_err());
        assert!(read_opf(b"<package><metadata><dc:title>x</oops>").is_err());
    }
}
