//! Reads MOBI and AZW3 metadata. Both are a Palm database: a list of records, of which the
//! first holds the book's details and others its pictures. Only those are read, and nothing
//! is decompressed or decrypted. The text is read by [`crate::mobi_pages`].

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::text::{self, clean};
use crate::{BookTags, EbookInfo, MediaError, cover};

const MAX_HEADER_RECORD: u64 = 1024 * 1024;
const MAX_ENTRIES: u32 = 1_000;
const MAX_PEOPLE: usize = 50;
const MAX_NAME: usize = 1_000;
pub(crate) const NONE: u32 = u32::MAX;

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<EbookInfo, MediaError> {
    let mut database = Database::open(File::open(path)?)?;
    let header = database.record(0, MAX_HEADER_RECORD)?;
    let (tags, picture) = parse(&header)?;
    let cover = picture.and_then(|index| database.record(index, cover::MAX_SOURCE_BYTES).ok());
    Ok(EbookInfo { tags, cover })
}

pub(crate) struct Database {
    file: File,
    offsets: Vec<u64>,
    length: u64,
}

impl Database {
    pub(crate) fn open(mut file: File) -> Result<Self, MediaError> {
        let length = file.metadata()?.len();
        let mut header = [0; 78];
        file.read_exact(&mut header).map_err(|_| not_a_book())?;
        if &header[60..68] != b"BOOKMOBI" {
            return Err(not_a_book());
        }
        let count = usize::from(u16::from_be_bytes([header[76], header[77]]));
        let mut list = vec![0; count * 8];
        file.read_exact(&mut list).map_err(|_| not_a_book())?;
        let offsets =
            list.as_chunks::<8>().0.iter().filter_map(|entry| number(entry, 0)).map(u64::from).collect();
        Ok(Self { file, offsets, length })
    }

    pub(crate) fn record(&mut self, index: usize, limit: u64) -> Result<Vec<u8>, MediaError> {
        let start = *self.offsets.get(index).ok_or_else(not_a_book)?;
        let end = self.offsets.get(index + 1).copied().unwrap_or(self.length);
        if end < start || end > self.length || end - start > limit {
            return Err(not_a_book());
        }
        self.file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        (&mut self.file).take(end - start).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

pub(crate) fn not_a_book() -> MediaError {
    MediaError::Corrupt("this is not a readable MOBI book".into())
}

pub(crate) fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The details in the first record, and which record holds the cover.
fn parse(record: &[u8]) -> Result<(BookTags, Option<usize>), MediaError> {
    if record.get(16..20) != Some(b"MOBI") {
        return Err(not_a_book());
    }
    let header = number(record, 20).ok_or_else(not_a_book)? as usize;
    let utf8 = number(record, 28) == Some(65001);
    let decode = |bytes: &[u8]| {
        let encoding = if utf8 { encoding_rs::UTF_8 } else { encoding_rs::WINDOWS_1252 };
        encoding.decode_without_bom_handling(bytes).0.into_owned()
    };
    let short = |bytes: &[u8]| clean(&decode(bytes)).filter(|v| v.len() <= MAX_NAME);
    // A field only counts if the header is long enough to hold it.
    let field = |at: usize| number(record, at).filter(|_| at + 4 <= header.saturating_add(16));

    let mut tags = BookTags::default();
    let mut updated_title = None;
    let mut cover_offset = None;
    if field(128).is_some_and(|flags| flags & 0x40 != 0) {
        let exth = header.checked_add(16).and_then(|at| record.get(at..)).unwrap_or_default();
        let count = number(exth, 8).filter(|_| exth.starts_with(b"EXTH")).unwrap_or(0);
        let mut at = 12;
        for _ in 0..count.min(MAX_ENTRIES) {
            let (Some(kind), Some(size)) = (number(exth, at), number(exth, at + 4)) else { break };
            let end = at.saturating_add(size as usize);
            let Some(data) = exth.get(at + 8..end) else { break };
            at = end;
            match kind {
                100 if tags.authors.len() < MAX_PEOPLE => tags.authors.extend(short(data)),
                101 => tags.publisher = short(data),
                103 => tags.description = text::html_to_text(&decode(data)),
                104 => tags.isbn = text::isbn(&decode(data)),
                105 if tags.genres.len() < 20 => tags.genres.extend(short(data)),
                // Mobipocket's "Adult only" box. It names no age, so it counts as adults only.
                117 if decode(data).trim().eq_ignore_ascii_case("yes") => tags.age_rating = Some(18),
                106 => tags.published_year = text::year(&decode(data)),
                113 | 504 => tags.asin = tags.asin.take().or_else(|| text::asin(&decode(data))),
                201 => cover_offset = number(data, 0).filter(|o| *o != NONE),
                503 => updated_title = short(data),
                524 => tags.language = short(data).filter(|l| crate::is_language(l)),
                _ => {}
            }
        }
    }

    let full_name = field(84).zip(field(88)).and_then(|(at, length)| {
        let end = (at as usize).checked_add(length as usize)?;
        short(record.get(at as usize..end)?)
    });
    tags.title = updated_title.or(full_name);
    let picture = field(108)
        .filter(|first| *first != NONE)
        .zip(cover_offset)
        .and_then(|(first, offset)| first.checked_add(offset))
        .map(|index| index as usize);
    Ok((tags, picture))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// The first record of a book: its header, its details and its full name.
    fn header(entries: &[(u32, &[u8])], name: &str) -> Vec<u8> {
        const LENGTH: usize = 232;
        let mut record = vec![0; 16 + LENGTH];
        let mut put = |at: usize, value: u32| record[at..at + 4].copy_from_slice(&value.to_be_bytes());
        put(20, LENGTH as u32);
        put(28, 65001);
        put(108, 1);
        put(128, 0x40);
        record[16..20].copy_from_slice(b"MOBI");
        let mut exth = Vec::new();
        for (kind, data) in entries {
            exth.extend_from_slice(&kind.to_be_bytes());
            exth.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
            exth.extend_from_slice(data);
        }
        record.extend_from_slice(b"EXTH");
        record.extend_from_slice(&(exth.len() as u32 + 12).to_be_bytes());
        record.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        record.extend_from_slice(&exth);
        let at = record.len() as u32;
        record[84..88].copy_from_slice(&at.to_be_bytes());
        record[88..92].copy_from_slice(&(name.len() as u32).to_be_bytes());
        record.extend_from_slice(name.as_bytes());
        record
    }

    fn book(records: &[&[u8]]) -> tempfile::NamedTempFile {
        let mut bytes = vec![0; 78];
        bytes[60..68].copy_from_slice(b"BOOKMOBI");
        bytes[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
        let mut at = 78 + records.len() * 8;
        for record in records {
            bytes.extend_from_slice(&(at as u32).to_be_bytes());
            bytes.extend_from_slice(&[0; 4]);
            at += record.len();
        }
        records.iter().for_each(|r| bytes.extend_from_slice(r));
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn details_and_cover() {
        let cover = 1_u32.to_be_bytes();
        let first = header(
            &[
                (100, b"Lee, Ann"),
                (100, b"Bo Kim"),
                (101, b"Hearth"),
                (103, b"<p>Fire.</p>"),
                (104, b"9780306406157"),
                (105, b"Fantasy"),
                (106, b"2001-05-01"),
                (113, b"B000FC11GW"),
                (201, &cover),
                (503, b"Ash and Ember"),
                (524, b"en"),
            ],
            "Ash",
        );
        let file = book(&[&first, b"an inner picture", b"PNG", b"end"]);
        let info = read(file.path()).unwrap();
        let tags = info.tags;
        assert_eq!(tags.title.as_deref(), Some("Ash and Ember"));
        assert_eq!(tags.authors, ["Lee, Ann", "Bo Kim"]);
        assert_eq!(tags.publisher.as_deref(), Some("Hearth"));
        assert_eq!(tags.description.as_deref(), Some("Fire."));
        assert_eq!(tags.isbn.as_deref(), Some("9780306406157"));
        assert_eq!(tags.asin.as_deref(), Some("B000FC11GW"));
        assert_eq!(tags.genres, ["Fantasy"]);
        assert_eq!((tags.published_year, tags.language.as_deref()), (Some(2001), Some("en")));
        assert_eq!(info.cover.as_deref(), Some(&b"PNG"[..]));

        // Without an updated title the full name stands.
        let file = book(&[&header(&[], "Plain")]);
        assert_eq!(read(file.path()).unwrap().tags.title.as_deref(), Some("Plain"));
    }

    #[test]
    fn only_the_adult_mark_rates_a_book() {
        for (mark, age) in [(&b"yes"[..], Some(18)), (b"no", None), (b"", None)] {
            let file = book(&[&header(&[(117, mark)], "T")]);
            assert_eq!(read(file.path()).unwrap().tags.age_rating, age);
        }
        let file = book(&[&header(&[], "T")]);
        assert_eq!(read(file.path()).unwrap().tags.age_rating, None);
    }

    #[test]
    fn damage_is_reported_and_never_panics() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"not a book").unwrap();
        assert!(matches!(read(file.path()), Err(MediaError::Corrupt(_))));

        let cover = u32::MAX.to_be_bytes();
        let whole = header(&[(201, &cover), (100, b"Ann")], "T");
        // Cut anywhere, and with every byte turned to the largest number in turn.
        for length in 0..whole.len() {
            let _ = parse(&whole[..length]);
        }
        for at in 0..whole.len() {
            let mut broken = whole.clone();
            broken[at] = 0xff;
            let _ = parse(&broken);
        }
    }
}
