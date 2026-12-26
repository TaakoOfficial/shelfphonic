//! Reads EPUB package metadata. Nothing is unpacked to disk, and every entry read is
//! capped no matter what size the archive claims.

use std::collections::HashMap;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::archive::{self, entry};
use crate::text::{self, clean};
use crate::{BookTags, EbookInfo, MediaError, SeriesTag, cover};

pub(crate) const MAX_XML: u64 = 8 * 1024 * 1024;

/// Far more than a real book says about itself. What comes after is ignored.
const MAX_ELEMENTS: usize = 5_000;
const MAX_PEOPLE: usize = 50;
/// The longest title or name that is believed, in bytes.
const MAX_NAME: usize = 1_000;

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<EbookInfo, MediaError> {
    let mut archive = archive::open(path)?;
    let container = entry(&mut archive, "META-INF/container.xml", MAX_XML)?;
    let opf_path = find_opf(&container)?;
    let package = Package::parse(&entry(&mut archive, &opf_path, MAX_XML)?)?;

    let cover = package.cover_href().and_then(|href| {
        let name = resolve(&opf_path, &href)?;
        entry(&mut archive, &name, cover::MAX_SOURCE_BYTES).ok()
    });
    Ok(EbookInfo { tags: package.into_tags(), cover })
}

/// Resolves a manifest link against the package file, inside the archive.
pub(crate) fn resolve(opf_path: &str, href: &str) -> Option<String> {
    let href = percent_decode(href.split('#').next()?);
    let mut parts: Vec<&str> = match opf_path.rsplit_once('/') {
        Some((dir, _)) if !href.starts_with('/') => dir.split('/').collect(),
        _ => Vec::new(),
    };
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

pub(crate) fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn corrupt(error: impl std::fmt::Display) -> MediaError {
    MediaError::Corrupt(error.to_string())
}

pub(crate) fn attribute(tag: &BytesStart, name: &str) -> Option<String> {
    let attribute = tag.attributes().flatten().find(|a| a.key.local_name().as_ref() == name)?;
    let raw = attribute.value.into_owned();
    Some(quick_xml::escape::unescape(&raw).map(|v| v.into_owned()).unwrap_or(raw))
}

pub(crate) fn find_opf(container: &[u8]) -> Result<String, MediaError> {
    let mut reader = Reader::from_reader(container);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer).map_err(corrupt)? {
            Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == "rootfile" => {
                if let Some(path) = attribute(&tag, "full-path") {
                    return Ok(path);
                }
            }
            Event::Eof => return Err(MediaError::Corrupt("the EPUB names no package file".into())),
            _ => {}
        }
        buffer.clear();
    }
}

#[derive(Debug, Default)]
struct Element {
    name: String,
    id: Option<String>,
    role: Option<String>,
    property: Option<String>,
    refines: Option<String>,
    scheme: Option<String>,
    text: String,
}

#[derive(Debug, Default)]
pub(crate) struct ManifestItem {
    pub(crate) id: String,
    pub(crate) href: String,
    pub(crate) media_type: String,
    pub(crate) properties: String,
    /// The id of the media overlay that reads it, or "".
    pub(crate) overlay: String,
}

#[derive(Debug, Default)]
pub(crate) struct Package {
    elements: Vec<Element>,
    /// EPUB 3 `<meta refines="#id" property="...">`, looked up by id and property.
    refinements: HashMap<(String, String), String>,
    /// EPUB 2 `<meta name="..." content="..."/>`
    named: Vec<(String, String)>,
    pub(crate) manifest: Vec<ManifestItem>,
    /// Manifest ids in reading order.
    pub(crate) spine: Vec<String>,
    pub(crate) right_to_left: bool,
}

impl Package {
    pub(crate) fn parse(xml: &[u8]) -> Result<Self, MediaError> {
        let mut reader = Reader::from_reader(xml);
        let mut buffer = Vec::new();
        let mut package = Package::default();
        let mut in_metadata = false;
        let mut open: Option<Element> = None;
        loop {
            let event = reader.read_event_into(&mut buffer).map_err(corrupt)?;
            let has_body = matches!(event, Event::Start(_));
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    let name = tag.local_name().as_ref().to_owned();
                    match name.as_str() {
                        "metadata" => in_metadata = has_body,
                        "spine" => {
                            package.right_to_left =
                                attribute(&tag, "page-progression-direction").is_some_and(|d| d == "rtl");
                        }
                        "itemref" => package.spine.extend(attribute(&tag, "idref")),
                        "item" => package.manifest.push(ManifestItem {
                            id: attribute(&tag, "id").unwrap_or_default(),
                            href: attribute(&tag, "href").unwrap_or_default(),
                            media_type: attribute(&tag, "media-type").unwrap_or_default(),
                            properties: attribute(&tag, "properties").unwrap_or_default(),
                            overlay: attribute(&tag, "media-overlay").unwrap_or_default(),
                        }),
                        _ if in_metadata => {
                            if name == "meta"
                                && let (Some(key), Some(value)) =
                                    (attribute(&tag, "name"), attribute(&tag, "content"))
                            {
                                package.named.push((key, value));
                            } else if has_body && open.is_none() {
                                open = Some(Element {
                                    id: attribute(&tag, "id"),
                                    role: attribute(&tag, "role"),
                                    property: attribute(&tag, "property"),
                                    refines: attribute(&tag, "refines"),
                                    scheme: attribute(&tag, "scheme"),
                                    text: String::new(),
                                    name,
                                });
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(tag) => {
                    let name = tag.local_name();
                    if name.as_ref() == "metadata" {
                        in_metadata = false;
                    }
                    if open.as_ref().is_some_and(|e| e.name == name.as_ref()) {
                        let element = open.take().filter(|_| package.elements.len() < MAX_ELEMENTS);
                        package.elements.extend(element);
                    }
                }
                Event::Text(text) => {
                    if let Some(element) = &mut open {
                        element.text.push_str(&text);
                    }
                }
                Event::CData(text) => {
                    if let Some(element) = &mut open {
                        element.text.push_str(&text);
                    }
                }
                // Character references and the five predefined entities only. Entities a
                // document defines itself are never expanded.
                Event::GeneralRef(reference) => {
                    if let Some(element) = &mut open {
                        if let Ok(Some(c)) = reference.resolve_char_ref() {
                            element.text.push(c);
                        } else if let Some(c) = quick_xml::escape::resolve_predefined_entity(&reference) {
                            element.text.push_str(c);
                        }
                    }
                }
                Event::Eof => {
                    package.index_refinements();
                    return Ok(package);
                }
                _ => {}
            }
            buffer.clear();
        }
    }

    /// The media overlay that reads an item, if the manifest has one for it.
    pub(crate) fn overlay_of(&self, item: &ManifestItem) -> Option<&ManifestItem> {
        if item.overlay.is_empty() {
            return None;
        }
        self.manifest.iter().find(|i| i.id == item.overlay && i.media_type == "application/smil+xml")
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.elements.iter().filter(move |e| e.name == name)
    }

    fn first(&self, name: &str) -> Option<String> {
        self.all(name).find_map(|e| clean(&e.text))
    }

    /// Built once: searching every element for each title and person would take minutes
    /// on a file written to have thousands of them.
    fn index_refinements(&mut self) {
        for element in &self.elements {
            let id = element.refines.as_deref().and_then(|r| r.strip_prefix('#'));
            if let (Some(id), Some(property), Some(text)) = (id, &element.property, clean(&element.text)) {
                self.refinements.entry((id.to_owned(), property.clone())).or_insert(text);
            }
        }
    }

    fn refinement(&self, id: Option<&str>, property: &str) -> Option<String> {
        self.refinements.get(&(id?.to_owned(), property.to_owned())).cloned()
    }

    fn named(&self, key: &str) -> Option<String> {
        self.named.iter().find(|(k, _)| k == key).and_then(|(_, v)| clean(v))
    }

    fn cover_href(&self) -> Option<String> {
        let image = |i: &&ManifestItem| i.media_type.starts_with("image/");
        let by_property = self
            .manifest
            .iter()
            .filter(image)
            .find(|i| i.properties.split_whitespace().any(|p| p == "cover-image"));
        by_property
            .or_else(|| {
                let id = self.named("cover")?;
                self.manifest.iter().filter(image).find(|i| i.id == id)
            })
            .or_else(|| {
                self.manifest
                    .iter()
                    .filter(image)
                    .find(|i| i.id.eq_ignore_ascii_case("cover") || i.id == "cover-image")
            })
            .map(|i| i.href.clone())
    }

    fn series(&self) -> Option<SeriesTag> {
        if let Some(name) = self.named("calibre:series") {
            return Some(SeriesTag { name, sequence: self.named("calibre:series_index").map(tidy_number) });
        }
        self.elements
            .iter()
            .filter(|e| e.property.as_deref() == Some("belongs-to-collection"))
            .find(|e| self.refinement(e.id.as_deref(), "collection-type").is_none_or(|t| t == "series"))
            .and_then(|e| {
                Some(SeriesTag {
                    name: clean(&e.text)?,
                    sequence: self.refinement(e.id.as_deref(), "group-position").map(tidy_number),
                })
            })
    }

    /// schema.org's `typicalAgeRange`, which some publishers give.
    fn age_rating(&self) -> Option<u8> {
        self.elements
            .iter()
            .filter(|e| e.refines.is_none() && e.property.as_deref() == Some("schema:typicalAgeRange"))
            .filter_map(|e| crate::rating::from_age_range(&e.text))
            .max()
    }

    /// Each identifier with what it says it is, or "".
    pub(crate) fn identifiers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.all("identifier").map(|e| (e.scheme.as_deref().unwrap_or_default(), e.text.as_str()))
    }

    pub(crate) fn subjects(&self) -> impl Iterator<Item = &str> {
        self.all("subject").map(|e| e.text.as_str())
    }

    pub(crate) fn into_tags(self) -> BookTags {
        let mut authors = Vec::new();
        let mut narrators = Vec::new();
        for person in self.all("creator").chain(self.all("contributor")) {
            let role = person
                .role
                .clone()
                .or_else(|| self.refinement(person.id.as_deref(), "role"))
                .unwrap_or_else(|| if person.name == "creator" { "aut".into() } else { String::new() });
            let list = match role.as_str() {
                "aut" => &mut authors,
                "nrt" => &mut narrators,
                _ => continue,
            };
            // One element is one person, so a comma here means "Last, First".
            if list.len() < MAX_PEOPLE {
                list.extend(name(&person.text));
            }
        }

        let mut title = None;
        let mut subtitle = None;
        for element in self.all("title") {
            match self.refinement(element.id.as_deref(), "title-type").as_deref() {
                Some("subtitle") => subtitle = subtitle.or_else(|| name(&element.text)),
                Some("main") => title = name(&element.text),
                _ => title = title.or_else(|| name(&element.text)),
            }
        }

        BookTags {
            title,
            subtitle,
            authors,
            narrators,
            series: self.series(),
            description: self.all("description").find_map(|e| text::html_to_text(&e.text)),
            publisher: self.first("publisher"),
            published_year: self.first("date").and_then(|d| text::year(&d)),
            language: self.first("language").filter(|l| crate::is_language(l)),
            isbn: self.all("identifier").find_map(|e| text::isbn(&e.text)),
            asin: None,
            genres: self.all("subject").filter_map(|e| clean(&e.text)).take(20).collect(),
            age_rating: self.age_rating(),
        }
    }
}

/// A title or a person's name.
fn name(raw: &str) -> Option<String> {
    clean(raw).filter(|v| v.len() <= MAX_NAME)
}

/// Calibre writes "3.0" for the third book.
fn tidy_number(raw: String) -> String {
    raw.strip_suffix(".0").map(str::to_owned).unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const CONTAINER: &str =
        r#"<container><rootfiles><rootfile full-path="OEBPS/book.opf"/></rootfiles></container>"#;

    fn epub(files: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    #[test]
    fn epub3_metadata_and_cover() {
        let opf = r##"<?xml version="1.0"?>
<package xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata>
 <dc:title id="t">Good &amp; Evil&#33;</dc:title><meta refines="#t" property="title-type">main</meta>
 <dc:title id="s">A Study</dc:title><meta refines="#s" property="title-type">subtitle</meta>
 <dc:creator id="a">Ann Author</dc:creator><meta refines="#a" property="role">aut</meta>
 <dc:creator id="i">Ian Illustrator</dc:creator><meta refines="#i" property="role">ill</meta>
 <dc:identifier>urn:isbn:978-0-306-40615-7</dc:identifier>
 <dc:language>en</dc:language><dc:date>1999-02-03</dc:date>
 <dc:description>&lt;p&gt;Hello&lt;/p&gt;</dc:description>
 <meta property="belongs-to-collection" id="c">The Set</meta>
 <meta refines="#c" property="group-position">2</meta>
</metadata><manifest>
 <item id="x" href="img/my%20cover.png" media-type="image/png" properties="cover-image"/>
</manifest></package>"##;
        let file = epub(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/book.opf", opf.as_bytes()),
            ("OEBPS/img/my cover.png", b"PNG"),
        ]);
        let info = read(file.path()).unwrap();
        assert_eq!(info.tags.title.as_deref(), Some("Good & Evil!"));
        assert_eq!(info.tags.subtitle.as_deref(), Some("A Study"));
        assert_eq!(info.tags.authors, ["Ann Author"]);
        assert_eq!(info.tags.isbn.as_deref(), Some("9780306406157"));
        assert_eq!(info.tags.published_year, Some(1999));
        assert_eq!(info.tags.description.as_deref(), Some("Hello"));
        let series = info.tags.series.unwrap();
        assert_eq!((series.name.as_str(), series.sequence.as_deref()), ("The Set", Some("2")));
        assert_eq!(info.cover.as_deref(), Some(&b"PNG"[..]));
    }

    #[test]
    fn epub2_calibre_metadata() {
        let opf = r#"<package xmlns:opf="o"><metadata><dc:title>T</dc:title>
 <dc:creator opf:role="aut">Le Guin, Ursula K.</dc:creator>
 <meta name="calibre:series" content="Hainish &amp; Co"/><meta name="calibre:series_index" content="3.0"/>
 <meta name="cover" content="img1"/></metadata>
 <manifest><item id="img1" href="c.jpg" media-type="image/jpeg"/></manifest></package>"#;
        let package = Package::parse(opf.as_bytes()).unwrap();
        assert_eq!(package.cover_href().as_deref(), Some("c.jpg"));
        let tags = package.into_tags();
        assert_eq!(tags.authors, ["Le Guin, Ursula K."]);
        let series = tags.series.unwrap();
        assert_eq!((series.name.as_str(), series.sequence.as_deref()), ("Hainish & Co", Some("3")));
    }

    #[test]
    fn a_crowded_package_is_read_quickly_and_cut_short() {
        let people: String =
            (0..50_000).map(|i| format!(r##"<creator id="c{i}">Person {i}</creator>"##)).collect();
        let long = "x".repeat(MAX_NAME + 1);
        let opf =
            format!("<package><metadata><title>{long}</title><title>T</title>{people}</metadata></package>");
        let package = Package::parse(opf.as_bytes()).unwrap();
        assert_eq!(package.elements.len(), MAX_ELEMENTS);
        let tags = package.into_tags();
        assert_eq!(tags.title.as_deref(), Some("T"));
        assert_eq!(tags.authors.len(), MAX_PEOPLE);
    }

    #[test]
    fn a_decompression_bomb_is_refused() {
        let bomb = vec![b' '; MAX_XML as usize + 10];
        let file = epub(&[("META-INF/container.xml", CONTAINER.as_bytes()), ("OEBPS/book.opf", &bomb)]);
        assert!(file.as_file().metadata().unwrap().len() < 100_000, "it should compress well");
        assert!(matches!(read(file.path()), Err(MediaError::Corrupt(_))));
    }

    #[test]
    fn custom_entities_are_not_expanded() {
        let opf = r#"<!DOCTYPE x [<!ENTITY a "AAAA"><!ENTITY f SYSTEM "file:///etc/passwd">]>
<package><metadata><dc:title>x&a;&f;y</dc:title></metadata></package>"#;
        let tags = Package::parse(opf.as_bytes()).unwrap().into_tags();
        assert_eq!(tags.title.as_deref(), Some("xy"));
    }

    #[test]
    fn links_cannot_leave_the_archive() {
        assert_eq!(resolve("OEBPS/a.opf", "../img/c.png").as_deref(), Some("img/c.png"));
        assert_eq!(resolve("a.opf", "../../x"), None);
    }
}
