//! Reads FictionBook 2 metadata. An FB2 book is one XML document, often not in UTF-8, with its
//! pictures written into it as base64. It is often passed around as the one file in a ZIP.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::epub::attribute;
use crate::text::{self, clean};
use crate::{BookTags, EbookInfo, MediaError, SeriesTag, archive, cover};

/// Real books with their pictures are a few megabytes. A larger one is left undescribed.
const MAX_FILE: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_DEPTH: usize = 100;
const MAX_PEOPLE: usize = 50;
const MAX_NAME: usize = 1_000;
const MAX_DESCRIPTION: usize = 64 * 1024;
/// Base64 of the largest picture that would be used, with line breaks.
const MAX_ENCODED_COVER: usize = cover::MAX_SOURCE_BYTES as usize * 3 / 2;

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<EbookInfo, MediaError> {
    match text_of(path)? {
        Some(text) => parse(&text),
        None => {
            tracing::warn!(path = %path.display(), "too large to read details from");
            Ok(EbookInfo::default())
        }
    }
}

/// The whole file as text, or None if it is too large to take into memory.
pub(crate) fn text_of(path: &Path) -> Result<Option<String>, MediaError> {
    let mut bytes = Vec::new();
    let mut file = File::open(path)?;
    file.by_ref().take(4).read_to_end(&mut bytes)?;
    // Told by how it starts, whatever it is called.
    if bytes == b"PK\x03\x04" {
        bytes = zipped(path)?;
    } else {
        file.take(MAX_FILE + 1 - bytes.len() as u64).read_to_end(&mut bytes)?;
    }
    Ok((bytes.len() as u64 <= MAX_FILE).then(|| decode(&bytes).into_owned()))
}

/// The one FictionBook in a ZIP, or one byte more of it than is read. Never more, whatever
/// size the archive gives for it.
fn zipped(path: &Path) -> Result<Vec<u8>, MediaError> {
    let mut archive = archive::open(path)?;
    let mut books = archive
        .file_names()
        .filter(|name| name.as_ref().is_ok_and(|name| name.to_ascii_lowercase().ends_with(".fb2")));
    // Several books in one archive can't be shown as one.
    let (Some(Ok(name)), None) = (books.next(), books.next()) else {
        return Err(MediaError::Corrupt("the archive does not hold one FictionBook".into()));
    };
    let name = name.into_owned();
    drop(books);
    let entry = archive.by_name(&name).map_err(|e| MediaError::Corrupt(e.to_string()))?;
    let mut bytes = Vec::new();
    entry.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// By its byte order mark, else by what the XML declaration says, else as UTF-8.
fn decode(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let declared = || {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]);
        let declaration = head.split_once("?>")?.0;
        let value = declaration.split_once("encoding=")?.1;
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        encoding_rs::Encoding::for_label(value[1..].split(quote).next()?.as_bytes())
    };
    declared().unwrap_or(encoding_rs::UTF_8).decode(bytes).0
}

#[derive(Default)]
struct Found {
    tags: BookTags,
    /// First, middle, last and nickname of the author being read.
    person: [String; 4],
    annotation: String,
    date: String,
    year: String,
    cover_id: Option<String>,
}

fn parse(xml: &str) -> Result<EbookInfo, MediaError> {
    let mut reader = Reader::from_str(xml);
    let mut path: Vec<String> = Vec::new();
    let mut found = Found::default();
    let mut text = String::new();
    let mut encoded = None::<String>;
    let mut described = false;
    let mut picture = None;
    loop {
        let event = match reader.read_event() {
            Ok(event) => event,
            // Damage after the description loses only the picture.
            Err(_) if described => break,
            Err(error) => return Err(MediaError::Corrupt(error.to_string())),
        };
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.local_name().as_ref().to_owned();
                if path.is_empty() && name != "FictionBook" {
                    return Err(MediaError::Corrupt("this is not a FictionBook".into()));
                }
                if path.len() >= MAX_DEPTH {
                    return Err(MediaError::Corrupt("the FictionBook is nested too deeply".into()));
                }
                path.push(name);
                opened(&path, &tag, &mut found, &mut encoded);
                text.clear();
                if empty {
                    path.pop();
                }
            }
            Event::End(_) => {
                closed(&path, &text, &mut found);
                text.clear();
                match path.pop().as_deref() {
                    Some("description") if path.len() == 1 => {
                        described = true;
                        if found.cover_id.is_none() {
                            break;
                        }
                    }
                    Some("binary") => {
                        if let Some(encoded) = encoded.take() {
                            let packed: String = encoded.split_ascii_whitespace().collect();
                            picture = STANDARD.decode(packed).ok();
                            break;
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(piece) => gather(&path, &piece, &mut text, &mut found, &mut encoded),
            Event::CData(piece) => gather(&path, &piece, &mut text, &mut found, &mut encoded),
            // Character references and the five predefined entities only. Entities a
            // document defines itself are never expanded.
            Event::GeneralRef(reference) => {
                let c = reference.resolve_char_ref().ok().flatten();
                let mut buffer = [0; 4];
                let resolved = match c {
                    Some(c) => Some(&*c.encode_utf8(&mut buffer)),
                    None => quick_xml::escape::resolve_predefined_entity(&reference),
                };
                if let Some(piece) = resolved {
                    gather(&path, piece, &mut text, &mut found, &mut encoded);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if path.is_empty() && !described {
        return Err(MediaError::Corrupt("this is not a FictionBook".into()));
    }

    let Found { mut tags, annotation, date, year, .. } = found;
    tags.description = text::html_to_text(&annotation);
    // The year of the edition in hand, else the one the work was written.
    tags.published_year = text::year(&year).or_else(|| text::year(&date));
    Ok(EbookInfo { tags, cover: picture })
}

/// The part of the path below `FictionBook/description`.
fn described_as(path: &[String]) -> Vec<&str> {
    match path {
        [_, description, rest @ ..] if description == "description" => {
            rest.iter().map(String::as_str).collect()
        }
        _ => Vec::new(),
    }
}

fn opened(path: &[String], tag: &BytesStart, found: &mut Found, encoded: &mut Option<String>) {
    match described_as(path)[..] {
        ["title-info", "author"] => found.person = Default::default(),
        ["title-info", "coverpage", "image"] => {
            let id = attribute(tag, "href").and_then(|h| h.strip_prefix('#').map(str::to_owned));
            found.cover_id = found.cover_id.take().or(id);
        }
        ["title-info", "annotation", ..] => found.annotation.push_str("<p>"),
        ["title-info", "sequence"] if found.tags.series.is_none() => {
            found.tags.series = attribute(tag, "name")
                .and_then(|n| short(&n))
                .map(|name| SeriesTag { name, sequence: attribute(tag, "number").and_then(|n| short(&n)) });
        }
        ["title-info", "date"] => found.date = attribute(tag, "value").unwrap_or_default(),
        _ => {}
    }
    if path.len() == 2
        && path[1] == "binary"
        && found.cover_id.is_some()
        && attribute(tag, "id") == found.cover_id
    {
        *encoded = Some(String::new());
    }
}

fn gather(path: &[String], piece: &str, text: &mut String, found: &mut Found, encoded: &mut Option<String>) {
    if let Some(encoded) = encoded {
        if encoded.len() + piece.len() <= MAX_ENCODED_COVER {
            encoded.push_str(piece);
        }
    } else if matches!(described_as(path)[..], ["title-info", "annotation", ..]) {
        if found.annotation.len() + piece.len() <= MAX_DESCRIPTION {
            // `html_to_text` reads it next, so what was text has to stay text.
            for c in piece.chars() {
                match c {
                    '&' => found.annotation.push_str("&amp;"),
                    '<' => found.annotation.push_str("&lt;"),
                    c => found.annotation.push(c),
                }
            }
        }
    } else if !described_as(path).is_empty() && text.len() + piece.len() <= MAX_NAME {
        text.push_str(piece);
    }
}

fn closed(path: &[String], text: &str, found: &mut Found) {
    let value = clean(text);
    let tags = &mut found.tags;
    match described_as(path)[..] {
        ["title-info", "book-title"] => tags.title = value,
        ["title-info", "lang"] => tags.language = value.filter(|l| crate::is_language(l)),
        ["title-info", "date"] if found.date.is_empty() => found.date = value.unwrap_or_default(),
        ["title-info", "author", part] => {
            let parts = ["first-name", "middle-name", "last-name", "nickname"];
            if let (Some(index), Some(value)) = (parts.iter().position(|p| *p == part), value) {
                found.person[index] = value;
            }
        }
        ["title-info", "author"] => {
            let [first, middle, last, nickname] = std::mem::take(&mut found.person);
            let name = short(&format!("{first} {middle} {last}")).or_else(|| short(&nickname));
            if tags.authors.len() < MAX_PEOPLE {
                tags.authors.extend(name);
            }
        }
        // Only the book's own publisher. `document-info` says who typed the file up.
        ["publish-info", "publisher"] => tags.publisher = value,
        ["publish-info", "year"] => found.year = value.unwrap_or_default(),
        ["publish-info", "isbn"] => tags.isbn = value.and_then(|v| text::isbn(&v)),
        _ => {}
    }
}

fn short(raw: &str) -> Option<String> {
    clean(raw).filter(|v| v.len() <= MAX_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &str = r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description>
 <title-info>
  <genre>sf</genre>
  <author><first-name>Ann</first-name><middle-name>B.</middle-name><last-name>Lee</last-name></author>
  <author><nickname>ghost</nickname></author>
  <book-title>Ash &amp; Ember</book-title>
  <annotation><p>A &lt;b&gt; of fire.</p><p>Second&#33;</p></annotation>
  <date value="1925-01-01">long ago</date>
  <coverpage><image l:href="#cover.png"/></coverpage>
  <lang>en</lang>
  <sequence name="Fires" number="2"/>
 </title-info>
 <src-title-info><book-title>Original</book-title></src-title-info>
 <document-info><author><nickname>typist</nickname></author></document-info>
 <publish-info><publisher>Hearth</publisher><year>2001</year><isbn>978-0-306-40615-7</isbn></publish-info>
</description>
<body><section><p>Text</p></section></body>
<binary id="other.png" content-type="image/png">bm8=</binary>
<binary id="cover.png" content-type="image/png">UE
5H</binary>
</FictionBook>"##;

    #[test]
    fn a_book_in_a_zip_is_read_as_one_outside() {
        let dir = tempfile::tempdir().unwrap();
        let zip = |names: &[&str]| {
            let path = dir.path().join("book.fb2.zip");
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            for name in names {
                zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut zip, BOOK.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            path
        };
        let info = read(&zip(&["Ash.FB2", "about.txt"])).unwrap();
        assert_eq!(info.tags.title.as_deref(), Some("Ash & Ember"));
        assert!(matches!(read(&zip(&["one.fb2", "two.fb2"])), Err(MediaError::Corrupt(_))));
        assert!(matches!(read(&zip(&["about.txt"])), Err(MediaError::Corrupt(_))));
        std::fs::write(dir.path().join("cut.fbz"), b"PK\x03\x04 and no more").unwrap();
        assert!(matches!(read(&dir.path().join("cut.fbz")), Err(MediaError::Corrupt(_))));
    }

    #[test]
    fn the_description_and_cover() {
        let info = parse(BOOK).unwrap();
        let tags = info.tags;
        assert_eq!(tags.title.as_deref(), Some("Ash & Ember"));
        assert_eq!(tags.authors, ["Ann B. Lee", "ghost"]);
        assert_eq!(tags.description.as_deref(), Some("A <b> of fire.\n\nSecond!"));
        assert_eq!(tags.publisher.as_deref(), Some("Hearth"));
        assert_eq!(tags.published_year, Some(2001));
        assert_eq!(tags.language.as_deref(), Some("en"));
        assert_eq!(tags.isbn.as_deref(), Some("9780306406157"));
        let series = tags.series.unwrap();
        assert_eq!((series.name.as_str(), series.sequence.as_deref()), ("Fires", Some("2")));
        assert_eq!(info.cover.as_deref(), Some(&b"PNG"[..]));
    }

    #[test]
    fn older_encodings_are_read() {
        let mut bytes = br#"<?xml version="1.0" encoding="windows-1251"?><FictionBook><description><title-info><book-title>"#.to_vec();
        bytes.extend_from_slice(&[0xCC, 0xE8, 0xF0]);
        bytes.extend_from_slice(b"</book-title></title-info></description></FictionBook>");
        let info = parse(&decode(&bytes)).unwrap();
        assert_eq!(info.tags.title.as_deref(), Some("\u{41c}\u{438}\u{440}"));
    }

    #[test]
    fn damage_is_reported_unless_the_description_was_read() {
        for bad in ["", "plain words", "<html></html>", "<FictionBook><description></wrong>"] {
            assert!(matches!(parse(bad), Err(MediaError::Corrupt(_))), "{bad}");
        }
        let cut = BOOK.split("<body>").next().unwrap().to_owned() + "<body></oops>";
        assert_eq!(parse(&cut).unwrap().tags.title.as_deref(), Some("Ash & Ember"));
        let deep = "<FictionBook>".to_owned() + &"<a>".repeat(MAX_DEPTH + 1);
        assert!(matches!(parse(&deep), Err(MediaError::Corrupt(_))));
    }
}
