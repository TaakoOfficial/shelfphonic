//! Reads the XML answer to a `PROPFIND`, which may say anything at all.

use percent_encoding::percent_decode_str;
use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use reqwest::Url;

/// More than any answer of a real server nests or declares.
const DEPTH: usize = 32;
const NAMESPACES: usize = 32;
/// An address or a property longer than this is not one that could be used.
const LONGEST_TEXT: usize = 16 * 1024;
const MOST_ENTRIES: usize = 200_000;

/// Where an entry is, seen from what was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Itself,
    /// Directly inside, under this name.
    Child(String),
    /// Anywhere else, or a name that can't be one.
    Elsewhere,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub place: Place,
    /// Given in place of properties, when there is something wrong with the entry.
    pub status: Option<u16>,
    pub collection: bool,
    pub size: Option<u64>,
    /// 0 if the server does not say.
    pub modified_ms: i64,
}

/// Not a whole listing.
#[derive(Debug, thiserror::Error)]
#[error("not a complete listing")]
pub struct Incomplete;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Multistatus,
    Response,
    Href,
    Status,
    Propstat,
    Prop,
    ResourceType,
    Collection,
    Length,
    Modified,
    Other,
}

fn tag(namespace: &ResolveResult<'_>, name: &str) -> Tag {
    if *namespace != ResolveResult::Bound(Namespace("DAV:")) {
        return Tag::Other;
    }
    match name {
        "multistatus" => Tag::Multistatus,
        "response" => Tag::Response,
        "href" => Tag::Href,
        "status" => Tag::Status,
        "propstat" => Tag::Propstat,
        "prop" => Tag::Prop,
        "resourcetype" => Tag::ResourceType,
        "collection" => Tag::Collection,
        "getcontentlength" => Tag::Length,
        "getlastmodified" => Tag::Modified,
        _ => Tag::Other,
    }
}

/// What a `propstat` says, which counts only if its status says so.
#[derive(Default)]
struct Properties {
    status: Option<u16>,
    collection: bool,
    size: Option<u64>,
    modified_ms: Option<i64>,
}

#[derive(Default)]
struct Response {
    href: Option<String>,
    status: Option<u16>,
    found: Properties,
}

/// The parts of a path, decoded. `None` for a part that can't be a name.
fn parts(url: &Url) -> Vec<Option<String>> {
    url.path()
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let name = percent_decode_str(part).decode_utf8().ok()?;
            (!name.contains(['/', '\0'])).then(|| name.into_owned())
        })
        .collect()
}

/// Judges an address in an answer by its path alone. It is never connected to, so whatever
/// host it names doesn't matter; servers behind proxies often name the wrong one.
fn place(asked: &Url, within: &[Option<String>], href: &str) -> Place {
    let Ok(url) = asked.join(href) else { return Place::Elsewhere };
    // An unencoded `?` or `#` would cut the name short.
    if url.query().is_some() || url.fragment().is_some() {
        return Place::Elsewhere;
    }
    let found = parts(&url);
    if !found.starts_with(within) {
        return Place::Elsewhere;
    }
    match &found[within.len()..] {
        [] => Place::Itself,
        [Some(name)] if is_name(name) => Place::Child(name.clone()),
        _ => Place::Elsewhere,
    }
}

/// Whether a name can be put back into an address as it is. Tabs and line breaks are
/// dropped from addresses after `..` has been looked for, so "\n.." would climb out.
pub(super) fn is_name(name: &str) -> bool {
    name != "." && name != ".." && !name.chars().any(char::is_control)
}

fn status_code(line: &str) -> Option<u16> {
    line.split_ascii_whitespace().nth(1)?.parse().ok()
}

fn append(to: &mut String, piece: &str) -> Result<(), Incomplete> {
    if to.len() + piece.len() > LONGEST_TEXT {
        return Err(Incomplete);
    }
    to.push_str(piece);
    Ok(())
}

pub fn read(asked: &Url, body: &[u8]) -> Result<Vec<Entry>, Incomplete> {
    let text = std::str::from_utf8(body).map_err(|_| Incomplete)?;
    let mut reader = NsReader::from_str(text.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    reader.resolver_mut().set_max_namespace_bindings(NAMESPACES);
    let within = parts(asked);

    let mut open: Vec<Tag> = Vec::new();
    let mut closed = false;
    let mut entries = Vec::new();
    let mut response = Response::default();
    let mut propstat = Properties::default();
    let mut value = String::new();
    loop {
        match reader.read_resolved_event().map_err(|_| Incomplete)? {
            (namespace, Event::Start(start)) => {
                let found = tag(&namespace, start.local_name().as_ref());
                if closed || open.len() >= DEPTH || (open.is_empty() && found != Tag::Multistatus) {
                    return Err(Incomplete);
                }
                match found {
                    Tag::Response => response = Response::default(),
                    Tag::Propstat => propstat = Properties::default(),
                    Tag::Collection if open.last() == Some(&Tag::ResourceType) => {
                        propstat.collection = true;
                    }
                    _ => {}
                }
                open.push(found);
                value.clear();
            }
            (_, Event::End(_)) => {
                let Some(ended) = open.pop() else { return Err(Incomplete) };
                let parent = open.last().copied();
                let text = value.trim();
                match (ended, parent) {
                    (Tag::Href, Some(Tag::Response)) if response.href.is_none() => {
                        response.href = Some(text.to_owned());
                    }
                    (Tag::Status, Some(Tag::Response)) => response.status = status_code(text),
                    (Tag::Status, Some(Tag::Propstat)) => propstat.status = status_code(text),
                    (Tag::Length, Some(Tag::Prop)) => propstat.size = text.parse().ok(),
                    (Tag::Modified, Some(Tag::Prop)) => {
                        propstat.modified_ms = httpdate::parse_http_date(text)
                            .ok()
                            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                            .and_then(|since| i64::try_from(since.as_millis()).ok());
                    }
                    (Tag::Propstat, Some(Tag::Response)) => {
                        if propstat.status.is_some_and(|status| (200..300).contains(&status)) {
                            let found = &mut response.found;
                            found.collection |= propstat.collection;
                            found.size = found.size.or(propstat.size);
                            found.modified_ms = found.modified_ms.or(propstat.modified_ms);
                        }
                    }
                    (Tag::Response, Some(Tag::Multistatus)) => {
                        let href = response.href.take().ok_or(Incomplete)?;
                        if entries.len() >= MOST_ENTRIES {
                            return Err(Incomplete);
                        }
                        entries.push(Entry {
                            place: place(asked, &within, &href),
                            status: response.status,
                            collection: response.found.collection,
                            size: response.found.size,
                            modified_ms: response.found.modified_ms.unwrap_or(0),
                        });
                    }
                    (Tag::Multistatus, None) => closed = true,
                    _ => {}
                }
                value.clear();
            }
            (_, Event::Text(piece)) => append(&mut value, piece.as_ref())?,
            (_, Event::CData(piece)) => append(&mut value, piece.as_ref())?,
            (_, Event::GeneralRef(name)) => {
                // Only the references XML itself defines. Others would need a document type.
                let resolved = match name.resolve_char_ref().map_err(|_| Incomplete)? {
                    Some(character) => character.to_string(),
                    None => quick_xml::escape::resolve_predefined_entity(name.as_ref())
                        .ok_or(Incomplete)?
                        .to_owned(),
                };
                append(&mut value, &resolved)?;
            }
            (_, Event::DocType(_)) => return Err(Incomplete),
            (_, Event::Eof) => break,
            _ => {}
        }
    }
    if closed { Ok(entries) } else { Err(Incomplete) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Url {
        Url::parse("https://cloud.example.com/dav/My%20books/").unwrap()
    }

    fn response(href: &str) -> String {
        format!(
            "<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:resourcetype/>\
             <D:getcontentlength>3</D:getcontentlength>\
             <D:getlastmodified>Thu, 01 Jan 2026 00:00:00 GMT</D:getlastmodified></D:prop>\
             <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        )
    }

    fn answer(inside: &str) -> Vec<u8> {
        format!("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">{inside}</D:multistatus>")
            .into_bytes()
    }

    fn placed(href: &str) -> Place {
        read(&asked(), &answer(&response(href))).unwrap().remove(0).place
    }

    #[test]
    fn only_names_directly_inside_count() {
        let child = |name: &str| Place::Child(name.to_owned());
        for (href, expected) in [
            ("/dav/My%20books/", Place::Itself),
            ("/dav/My%20books", Place::Itself),
            ("/dav/My books/", Place::Itself),
            ("https://elsewhere.invalid/dav/My%20books/a.mp3", child("a.mp3")),
            ("/dav/My%20books/Bront%C3%AB%20&amp;%20co/", child("Brontë & co")),
            ("a%231.mp3", child("a#1.mp3")),
            ("/dav/My%20books/100%25.mp3", child("100%.mp3")),
            ("/dav/", Place::Elsewhere),
            ("/dav/other/a.mp3", Place::Elsewhere),
            ("/dav/My%20books/a/b.mp3", Place::Elsewhere),
            ("/dav/My%20books/../secret", Place::Elsewhere),
            ("/dav/My%20books/%2e%2e/secret", Place::Elsewhere),
            ("/dav/My%20books/..%2Fsecret", Place::Elsewhere),
            ("/dav/My%20books/a%00", Place::Elsewhere),
            ("/dav/My%20books/%0A..", Place::Elsewhere),
            ("/dav/My%20books/.%09./", Place::Elsewhere),
            ("/dav/My%20books/a%09b.mp3", Place::Elsewhere),
            ("/dav/My%20books/%ff", Place::Elsewhere),
            ("/dav/My%20books/a.mp3?download=1", Place::Elsewhere),
            ("file:///etc/passwd", Place::Elsewhere),
        ] {
            assert_eq!(placed(href), expected, "{href}");
        }
    }

    #[test]
    fn reads_properties_that_were_found() {
        let folder = "<D:response><D:href>/dav/My%20books/A/</D:href>\
            <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>\
            <D:status>HTTP/1.1 200 OK</D:status></D:propstat>\
            <D:propstat><D:prop><D:getcontentlength>9</D:getcontentlength></D:prop>\
            <D:status>HTTP/1.1 404 Not Found</D:status></D:propstat></D:response>";
        let refused = "<D:response><D:href>/dav/My%20books/B</D:href>\
            <D:status>HTTP/1.1 403 Forbidden</D:status></D:response>";
        let file = response("/dav/My%20books/c.mp3");
        let found = read(&asked(), &answer(&format!("{folder}{refused}{file}"))).unwrap();
        assert!(found[0].collection && found[0].size.is_none());
        assert_eq!(found[1].status, Some(403));
        assert_eq!((found[2].size, found[2].modified_ms), (Some(3), 1_767_225_600_000));
        // Whatever prefix stands for the namespace.
        let other =
            "<multistatus xmlns=\"DAV:\"><response><href>/dav/My%20books/</href></response></multistatus>";
        assert_eq!(read(&asked(), other.as_bytes()).unwrap().len(), 1);
    }

    #[test]
    fn refuses_what_is_not_a_whole_listing() {
        let many_namespaces: String = (0..100).map(|n| format!(" xmlns:n{n}=\"x:{n}\"")).collect();
        let deep = "<D:a>".repeat(100) + &"</D:a>".repeat(100);
        let long = format!("/dav/My%20books/{}", "a".repeat(100_000));
        for wrong in [
            b"".to_vec(),
            b"<html><body>Welcome</body></html>".to_vec(),
            b"<multistatus><response/></multistatus>".to_vec(),
            b"<D:multistatus xmlns:D=\"DAV:\">".to_vec(),
            answer("<D:response></D:response>"),
            answer(&deep),
            answer(&format!("<D:a{many_namespaces}/>")),
            answer(&response(&long)),
            answer(&response("&lol;")),
            b"<!DOCTYPE d [<!ENTITY lol \"lol\">]><D:multistatus xmlns:D=\"DAV:\"/>".to_vec(),
            [answer(""), answer("")].concat(),
            vec![0xff, 0xfe],
        ] {
            let shown = String::from_utf8_lossy(&wrong[..wrong.len().min(200)]).into_owned();
            assert!(read(&asked(), &wrong).is_err(), "{shown}");
        }
    }
}
