//! What a reader needs from an EPUB while it is open: the chapters in reading order, the
//! table of contents, and single entries. The files inside are passed on as they are; the
//! reader must treat them as hostile.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::archive::{self, Archive};
use crate::epub::{ManifestItem, Package, attribute, find_opf, resolve};
use crate::text::clean;
use crate::{MediaError, epub};

/// Text of a chapter or a stylesheet.
const MAX_TEXT: u64 = 8 * 1024 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_CHAPTERS: usize = 5000;
const MAX_CONTENTS: usize = 5000;
const MAX_DEPTH: usize = 8;

#[derive(Debug, PartialEq)]
pub struct Chapter {
    /// Its name inside the archive.
    pub path: String,
    /// Bytes, which is only used to weigh chapters against each other.
    pub size: u64,
    /// It has a media overlay: a recording that reads it, with times.
    pub narrated: bool,
}

#[derive(Debug, PartialEq)]
pub struct Heading {
    pub title: String,
    /// Index into the chapters.
    pub chapter: usize,
    /// The element inside the chapter, if the link names one.
    pub anchor: Option<String>,
    pub depth: usize,
}

#[derive(Debug)]
pub struct Outline {
    pub chapters: Vec<Chapter>,
    pub contents: Vec<Heading>,
    pub right_to_left: bool,
}

/// What a single entry may be sent as.
#[derive(Debug, PartialEq)]
pub enum Resource {
    /// A chapter or stylesheet. Never to be sent as anything a browser would run.
    Text(Vec<u8>),
    Image(Vec<u8>, &'static str),
}

/// Blocking: call from the blocking pool.
pub fn outline(path: &Path) -> Result<Outline, MediaError> {
    let mut archive = archive::open(path)?;
    refuse_protected(&mut archive)?;
    let container = archive::entry(&mut archive, "META-INF/container.xml", epub::MAX_XML)?;
    let opf_path = find_opf(&container)?;
    let package = Package::parse(&archive::entry(&mut archive, &opf_path, epub::MAX_XML)?)?;

    let by_id: HashMap<&str, &ManifestItem> = package.manifest.iter().map(|i| (i.id.as_str(), i)).collect();
    // Looked up once: a hostile manifest can be long, and so can its spine.
    let overlays: HashSet<&str> = package
        .manifest
        .iter()
        .filter(|i| i.media_type == "application/smil+xml")
        .filter(|i| resolve(&opf_path, &i.href).is_some_and(|name| archive.index_for_name(&name).is_some()))
        .map(|i| i.id.as_str())
        .collect();
    let mut chapters = Vec::new();
    for idref in package.spine.iter().take(MAX_CHAPTERS) {
        let Some(item) = by_id.get(idref.as_str()) else { continue };
        let Some(name) = resolve(&opf_path, &item.href) else { continue };
        if let Ok(file) = archive.by_name(&name) {
            let narrated = overlays.contains(item.overlay.as_str());
            chapters.push(Chapter { size: file.size().min(MAX_TEXT), path: name, narrated });
        }
    }
    if chapters.is_empty() {
        return Err(MediaError::Corrupt("the EPUB has nothing to read".into()));
    }

    let index: HashMap<&str, usize> =
        chapters.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect();
    // The EPUB 3 contents page first, then the EPUB 2 one.
    let nav = package.manifest.iter().find(|i| i.properties.split_whitespace().any(|p| p == "nav"));
    let ncx = package.manifest.iter().find(|i| i.media_type == "application/x-dtbncx+xml");
    let mut contents = Vec::new();
    for (item, is_ncx) in [(nav, false), (ncx, true)] {
        let Some(name) = item.and_then(|i| resolve(&opf_path, &i.href)) else { continue };
        let Ok(xml) = archive::entry(&mut archive, &name, epub::MAX_XML) else { continue };
        let links = if is_ncx { ncx_links(&xml) } else { nav_links(&xml) };
        contents = links
            .into_iter()
            .filter_map(|(title, href, depth)| {
                let target = if href.starts_with('#') { name.clone() } else { resolve(&name, &href)? };
                Some(Heading {
                    chapter: *index.get(target.as_str())?,
                    anchor: href.split_once('#').map(|(_, a)| a.to_owned()),
                    depth: depth.min(MAX_DEPTH),
                    title,
                })
            })
            .take(MAX_CONTENTS)
            .collect();
        // A damaged contents page is not worth failing the book for.
        if !contents.is_empty() {
            break;
        }
    }
    Ok(Outline { chapters, contents, right_to_left: package.right_to_left })
}

/// Blocking. One entry, or None if the book has none of that name or it is not something a
/// reader shows.
pub fn resource(path: &Path, name: &str) -> Result<Option<Resource>, MediaError> {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let text = matches!(extension.as_str(), "xhtml" | "html" | "htm" | "xml" | "css" | "txt");
    let image = matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg");
    if !text && !image {
        return Ok(None);
    }
    let mut archive = archive::open(path)?;
    refuse_protected(&mut archive)?;
    if archive.index_for_name(name).is_none() {
        return Ok(None);
    }
    if text {
        return Ok(Some(Resource::Text(archive::entry(&mut archive, name, MAX_TEXT)?)));
    }
    let bytes = archive::entry(&mut archive, name, MAX_IMAGE)?;
    let kind = match archive::image_type(&bytes) {
        Some(kind) => kind,
        None if extension == "svg" => "image/svg+xml",
        None => return Ok(None),
    };
    Ok(Some(Resource::Image(bytes, kind)))
}

/// Books locked by their seller stay locked. Scrambled fonts are not a lock: the reader
/// uses its own.
pub(crate) fn refuse_protected(archive: &mut Archive) -> Result<(), MediaError> {
    if archive.index_for_name("META-INF/encryption.xml").is_none() {
        return Ok(());
    }
    let xml = archive::entry(archive, "META-INF/encryption.xml", epub::MAX_XML)?;
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer).map_err(|e| MediaError::Corrupt(e.to_string()))? {
            Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == "EncryptionMethod" => {
                let font = attribute(&tag, "Algorithm").is_some_and(|a| {
                    a == "http://www.idpf.org/2008/embedding" || a == "http://ns.adobe.com/pdf/enc#RC"
                });
                if !font {
                    return Err(MediaError::Protected);
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
        buffer.clear();
    }
}

/// `(title, link, depth)` from `<nav epub:type="toc">`.
fn nav_links(xml: &[u8]) -> Vec<(String, String, usize)> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut links = Vec::new();
    let (mut inside, mut depth) = (false, 0_usize);
    let mut open: Option<(String, String)> = None;
    while let Ok(event) = reader.read_event_into(&mut buffer) {
        match event {
            Event::Start(tag) => match tag.local_name().as_ref() {
                "nav" => inside = attribute(&tag, "type").is_some_and(|t| t == "toc"),
                "ol" if inside => depth += 1,
                "a" if inside => open = attribute(&tag, "href").map(|h| (String::new(), h)),
                _ => {}
            },
            Event::Text(text) => {
                if let Some((title, _)) = &mut open {
                    title.push_str(&text);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some((title, _)) = &mut open {
                    push_reference(title, &reference);
                }
            }
            Event::End(tag) => match tag.local_name().as_ref() {
                "nav" => inside = false,
                "ol" if inside => depth = depth.saturating_sub(1),
                "a" => {
                    if let Some((title, href)) = open.take()
                        && let Some(title) = clean(&title)
                    {
                        links.push((title, href, depth.saturating_sub(1)));
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        if links.len() > MAX_CONTENTS {
            break;
        }
        buffer.clear();
    }
    links
}

/// The same from an EPUB 2 `toc.ncx`, where each point has a label and then a link.
fn ncx_links(xml: &[u8]) -> Vec<(String, String, usize)> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut links = Vec::new();
    let (mut depth, mut in_label) = (0_usize, false);
    let mut title = String::new();
    while let Ok(event) = reader.read_event_into(&mut buffer) {
        match event {
            Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == "content" => {
                if let (true, Some(label), Some(href)) = (depth > 0, clean(&title), attribute(&tag, "src")) {
                    links.push((label, href, depth - 1));
                }
                title.clear();
            }
            Event::Start(tag) => match tag.local_name().as_ref() {
                "navPoint" => depth += 1,
                "navLabel" => {
                    in_label = true;
                    title.clear();
                }
                _ => {}
            },
            Event::Text(text) if in_label => title.push_str(&text),
            Event::GeneralRef(reference) if in_label => push_reference(&mut title, &reference),
            Event::End(tag) => match tag.local_name().as_ref() {
                "navPoint" => depth = depth.saturating_sub(1),
                "navLabel" => in_label = false,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        if links.len() > MAX_CONTENTS {
            break;
        }
        buffer.clear();
    }
    links
}

fn push_reference(out: &mut String, reference: &quick_xml::events::BytesRef) {
    if let Ok(Some(c)) = reference.resolve_char_ref() {
        out.push(c);
    } else if let Some(text) = quick_xml::escape::resolve_predefined_entity(reference) {
        out.push_str(text);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use zip::write::SimpleFileOptions;

    const CONTAINER: &str =
        r#"<container><rootfiles><rootfile full-path="O/book.opf"/></rootfiles></container>"#;
    const OPF: &str = r#"<package><metadata/><manifest>
        <item id="n" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
        <item id="x" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
        <item id="a" href="text/a.xhtml" media-type="application/xhtml+xml"/>
        <item id="b" href="text/b.xhtml" media-type="application/xhtml+xml"/>
        <item id="gone" href="text/gone.xhtml" media-type="application/xhtml+xml"/>
      </manifest><spine page-progression-direction="rtl" toc="x">
        <itemref idref="a"/><itemref idref="gone"/><itemref idref="b"/></spine></package>"#;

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

    fn book(extra: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let mut files: Vec<(&str, &[u8])> = vec![
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("O/book.opf", OPF.as_bytes()),
            ("O/text/a.xhtml", b"<html/>"),
            ("O/text/b.xhtml", b"<html/>"),
        ];
        files.extend_from_slice(extra);
        epub(&files)
    }

    fn heading(title: &str, chapter: usize, anchor: Option<&str>, depth: usize) -> Heading {
        Heading { title: title.into(), chapter, anchor: anchor.map(str::to_owned), depth }
    }

    #[test]
    fn chapters_and_contents() {
        let nav = br##"<html xmlns:epub="e"><body><nav epub:type="landmarks"><ol><li>
            <a href="text/a.xhtml">No</a></li></ol></nav>
          <nav epub:type="toc"><ol><li><a href="text/a.xhtml">One &amp; <em>only</em></a>
            <ol><li><a href="text/b.xhtml#s2">Two</a></li></ol></li>
            <li><a href="text/gone.xhtml">Missing</a></li></ol></nav></body></html>"##;
        let file = book(&[("O/nav.xhtml", nav)]);
        let outline = outline(file.path()).unwrap();
        assert!(outline.right_to_left);
        let paths: Vec<_> = outline.chapters.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["O/text/a.xhtml", "O/text/b.xhtml"]);
        assert_eq!(outline.contents, [heading("One & only", 0, None, 0), heading("Two", 1, Some("s2"), 1)]);
    }

    #[test]
    fn chapters_with_an_overlay_are_marked() {
        let opf = OPF
            .replace(r#"href="text/a.xhtml""#, r#"href="text/a.xhtml" media-overlay="am""#)
            .replace(r#"href="text/b.xhtml""#, r#"href="text/b.xhtml" media-overlay="bm""#)
            .replace(
                "</manifest>",
                r#"<item id="am" href="a.smil" media-type="application/smil+xml"/>
                   <item id="bm" href="gone.smil" media-type="application/smil+xml"/></manifest>"#,
            );
        let file = epub(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("O/book.opf", opf.as_bytes()),
            ("O/text/a.xhtml", b"<html/>"),
            ("O/text/b.xhtml", b"<html/>"),
            ("O/a.smil", b"<smil/>"),
        ]);
        let chapters = outline(file.path()).unwrap().chapters;
        assert_eq!(chapters.iter().map(|c| c.narrated).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn contents_of_an_older_book() {
        let ncx = br#"<ncx><navMap><navPoint><navLabel><text>Start</text></navLabel>
            <content src="text/a.xhtml"/><navPoint><navLabel><text>Deeper</text></navLabel>
            <content src="text/b.xhtml#x"/></navPoint></navPoint></navMap></ncx>"#;
        let file = book(&[("O/toc.ncx", ncx)]);
        let contents = outline(file.path()).unwrap().contents;
        assert_eq!(contents, [heading("Start", 0, None, 0), heading("Deeper", 1, Some("x"), 1)]);
    }

    #[test]
    fn only_readable_entries_are_given_out() {
        let file = book(&[
            ("O/code.js", b"alert(1)"),
            ("O/fake.png", b"<script>"),
            ("O/real.png", b"\x89PNG"),
            ("O/big.css", &vec![b' '; MAX_TEXT as usize + 1]),
        ]);
        let get = |name| resource(file.path(), name);
        assert!(matches!(get("O/text/a.xhtml").unwrap(), Some(Resource::Text(_))));
        assert!(matches!(get("O/real.png").unwrap(), Some(Resource::Image(_, "image/png"))));
        assert_eq!(get("O/code.js").unwrap(), None);
        assert_eq!(get("O/fake.png").unwrap(), None);
        assert_eq!(get("../etc/passwd.txt").unwrap(), None);
        assert!(get("O/big.css").is_err());
    }

    #[test]
    fn a_locked_book_stays_locked_but_scrambled_fonts_are_fine() {
        let locked = |algorithm: &str| {
            format!(
                r#"<encryption><EncryptedData><EncryptionMethod Algorithm="{algorithm}"/></EncryptedData></encryption>"#
            )
        };
        let drm = locked("http://www.w3.org/2001/04/xmlenc#aes128-cbc");
        let file = book(&[("META-INF/encryption.xml", drm.as_bytes())]);
        assert!(matches!(outline(file.path()), Err(MediaError::Protected)));
        assert!(matches!(resource(file.path(), "O/text/a.xhtml"), Err(MediaError::Protected)));
        let fonts = locked("http://www.idpf.org/2008/embedding");
        assert!(outline(book(&[("META-INF/encryption.xml", fonts.as_bytes())]).path()).is_ok());
    }
}
