//! Turns a FictionBook into what the reader takes from an EPUB: chapters as XHTML, a table of
//! contents and pictures. Every piece of the book's text is escaped on the way out and only the
//! elements named here are written, but the reader must still treat the result as hostile.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::epub::attribute;
use crate::reading::{Chapter, Heading, Outline, Resource};
use crate::text::clean;
use crate::{MediaError, archive, fb2};

const MAX_NODES: usize = 1_000_000;
const MAX_PICTURES: usize = 5_000;
const MAX_CONTENTS: usize = 5_000;
const MAX_CHAPTERS: usize = 5_000;
const MAX_IMAGE_ENCODED: usize = 48 * 1024 * 1024;

#[derive(Debug, Default)]
struct Element {
    name: String,
    id: Option<String>,
    href: Option<String>,
    span: [Option<u16>; 2],
    children: Vec<Node>,
}

#[derive(Debug)]
enum Node {
    Element(Element),
    Text(String),
}

#[derive(Debug, Default)]
struct Book {
    bodies: Vec<Element>,
    /// The id of each embedded file, in order.
    binaries: Vec<String>,
    /// The base64 of the one asked for.
    wanted: Option<String>,
}

fn corrupt(what: impl std::fmt::Display) -> MediaError {
    MediaError::Corrupt(what.to_string())
}

/// Reads the bodies and the list of embedded files, keeping the contents of one if asked.
fn load(xml: &str, wanted: Option<usize>) -> Result<Book, MediaError> {
    let mut reader = Reader::from_str(xml);
    let mut book = Book::default();
    // The elements open inside a body.
    let mut open: Vec<Element> = Vec::new();
    let (mut depth, mut nodes) = (0_usize, 0_usize);
    let mut collecting = false;
    let mut seen_root = false;
    loop {
        let event = reader.read_event().map_err(corrupt)?;
        let empty = matches!(event, Event::Empty(_));
        let mut text = None;
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.local_name().as_ref().to_owned();
                if !seen_root && name != "FictionBook" {
                    return Err(corrupt("this is not a FictionBook"));
                }
                seen_root = true;
                nodes += 1;
                if nodes > MAX_NODES || depth >= fb2::MAX_DEPTH {
                    return Err(corrupt("the FictionBook is too large or nested too deeply"));
                }
                // A picture is fetched without building the text.
                if !open.is_empty() || (wanted.is_none() && depth == 1 && name == "body") {
                    let number = |name| attribute(&tag, name).and_then(|v| v.parse().ok());
                    open.push(Element {
                        id: attribute(&tag, "id"),
                        href: attribute(&tag, "href"),
                        span: [number("colspan"), number("rowspan")],
                        name,
                        children: Vec::new(),
                    });
                    if empty {
                        close(&mut open, &mut book);
                    }
                } else if depth == 1 && name == "binary" && book.binaries.len() < MAX_PICTURES {
                    collecting = !empty && wanted == Some(book.binaries.len());
                    if collecting {
                        book.wanted = Some(String::new());
                    }
                    book.binaries.push(attribute(&tag, "id").unwrap_or_default());
                }
                if !empty {
                    depth += 1;
                }
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                collecting = false;
                close(&mut open, &mut book);
            }
            Event::Text(piece) => text = Some(piece.to_string()),
            Event::CData(piece) => text = Some(piece.to_string()),
            // Character references and the five predefined entities only.
            Event::GeneralRef(reference) => {
                text = match reference.resolve_char_ref().ok().flatten() {
                    Some(c) => Some(c.to_string()),
                    None => quick_xml::escape::resolve_predefined_entity(&reference).map(str::to_owned),
                };
            }
            Event::Eof => break,
            _ => {}
        }
        let Some(text) = text else { continue };
        if let Some(parent) = open.last_mut() {
            match parent.children.last_mut() {
                Some(Node::Text(before)) => before.push_str(&text),
                _ => {
                    nodes += 1;
                    parent.children.push(Node::Text(text));
                }
            }
        } else if collecting
            && let Some(wanted) = &mut book.wanted
            && wanted.len() + text.len() <= MAX_IMAGE_ENCODED
        {
            wanted.push_str(&text);
        }
    }
    if !seen_root {
        return Err(corrupt("this is not a FictionBook"));
    }
    Ok(book)
}

fn close(open: &mut Vec<Element>, book: &mut Book) {
    let Some(element) = open.pop() else { return };
    match open.last_mut() {
        Some(parent) => parent.children.push(Node::Element(element)),
        None => book.bodies.push(element),
    }
}

impl Element {
    fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    fn text(&self, out: &mut String) {
        for child in &self.children {
            match child {
                Node::Text(text) => out.push_str(text),
                Node::Element(e) => {
                    out.push(' ');
                    e.text(out);
                    out.push(' ');
                }
            }
        }
    }

    fn title(&self) -> Option<String> {
        let mut text = String::new();
        self.elements().find(|e| e.name == "title")?.text(&mut text);
        clean(&text)
    }
}

/// What one chapter is made of: parts of a body, in order.
struct Part<'a> {
    nodes: Vec<&'a Element>,
    title: Option<String>,
}

/// Each section of the first body is a chapter, with whatever stands before the first one.
/// Every further body, which is where notes are, is a chapter of its own.
fn chapters(book: &Book) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    for (index, body) in book.bodies.iter().enumerate() {
        let sections = body.elements().filter(|e| e.name == "section").count();
        if index > 0 || sections == 0 {
            let title = body.title().or_else(|| (index > 0).then(|| "Notes".to_owned()));
            parts.push(Part { nodes: vec![body], title });
            continue;
        }
        let mut before = Vec::new();
        for element in body.elements() {
            if element.name == "section" && parts.len() < MAX_CHAPTERS {
                let title = element.title();
                let mut nodes = std::mem::take(&mut before);
                nodes.push(element);
                parts.push(Part { nodes, title });
            } else {
                before.push(element);
            }
        }
        if let Some(last) = parts.last_mut() {
            last.nodes.append(&mut before);
        }
    }
    parts
}

fn chapter_name(index: usize) -> String {
    format!("section-{index}.xhtml")
}

struct Writer<'a> {
    /// Which chapter each id is in.
    anchors: HashMap<&'a str, usize>,
    /// Embedded files that are pictures, by id.
    pictures: HashMap<&'a str, String>,
}

impl<'a> Writer<'a> {
    fn new(book: &'a Book, parts: &[Part<'a>]) -> Self {
        fn index<'a>(element: &'a Element, chapter: usize, out: &mut HashMap<&'a str, usize>) {
            if let Some(id) = &element.id {
                out.entry(id).or_insert(chapter);
            }
            element.elements().for_each(|e| index(e, chapter, out));
        }
        let mut anchors = HashMap::new();
        for (chapter, part) in parts.iter().enumerate() {
            part.nodes.iter().for_each(|e| index(e, chapter, &mut anchors));
        }
        let pictures = book
            .binaries
            .iter()
            .enumerate()
            .map(|(n, id)| {
                let kind = if id.to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" };
                (id.as_str(), format!("image-{n}.{kind}"))
            })
            .collect();
        Self { anchors, pictures }
    }

    fn element(&self, element: &Element, sections: usize, in_title: bool, out: &mut String) {
        let heading = ["h2", "h3", "h4", "h5", "h6"][sections.saturating_sub(1).min(4)];
        let (tag, class) = match element.name.as_str() {
            "section" | "annotation" => ("div", ""),
            "title" => (heading, ""),
            // A title is made of paragraphs, which a heading can't hold.
            "p" if in_title => ("span", ""),
            "p" | "date" => ("p", ""),
            "subtitle" => ("h4", ""),
            "epigraph" | "cite" => ("blockquote", ""),
            "poem" => ("div", "poem"),
            "stanza" => ("div", "stanza"),
            "v" => ("p", "v"),
            "text-author" => ("p", "author"),
            "emphasis" => ("em", ""),
            "strong" => ("strong", ""),
            "strikethrough" => ("del", ""),
            name @ ("sub" | "sup" | "code" | "table" | "tr" | "th" | "td") => (name, ""),
            "empty-line" => return out.push_str("<br/>"),
            "image" => return self.picture(element, out),
            "a" => ("a", ""),
            // Anything else keeps what is inside it.
            _ => ("", ""),
        };
        if !tag.is_empty() {
            let _ = write!(out, "<{tag}");
            if !class.is_empty() {
                let _ = write!(out, r#" class="{class}""#);
            }
            if let Some(id) = &element.id {
                out.push_str(r#" id=""#);
                escape(id, out);
                out.push('"');
            }
            for (name, value) in ["colspan", "rowspan"].iter().zip(element.span) {
                if let Some(value) = value {
                    let _ = write!(out, r#" {name}="{value}""#);
                }
            }
            if element.name == "a"
                && let Some(href) = &element.href
            {
                out.push_str(r#" href=""#);
                match href.strip_prefix('#') {
                    Some(id) => {
                        if let Some(chapter) = self.anchors.get(id) {
                            out.push_str(&chapter_name(*chapter));
                            out.push('#');
                            escape(id, out);
                        }
                    }
                    // The reader shows where it leads and does not follow it.
                    None => escape(href, out),
                }
                out.push('"');
            }
            out.push('>');
        }
        let inside_title = in_title || element.name == "title";
        for child in &element.children {
            match child {
                Node::Text(text) => escape(text, out),
                Node::Element(e) => {
                    let deeper = sections + usize::from(e.name == "section");
                    self.element(e, deeper, inside_title, out);
                }
            }
        }
        if !tag.is_empty() {
            let _ = write!(out, "</{tag}>");
        }
        if in_title && element.name == "p" {
            out.push_str("<br/>");
        }
    }

    fn picture(&self, element: &Element, out: &mut String) {
        let name = element.href.as_deref().and_then(|h| h.strip_prefix('#'));
        if let Some(path) = name.and_then(|id| self.pictures.get(id)) {
            let _ = write!(out, r#"<img src="{path}" alt=""/>"#);
        }
    }

    fn chapter(&self, part: &Part) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><html xmlns=\"http://www.w3.org/1999/xhtml\">\
             <head><style>.v{margin-top:0;margin-bottom:0;text-indent:0}.stanza{margin-bottom:1em}\
             .author{text-align:right;font-style:italic}</style></head><body>",
        );
        for node in &part.nodes {
            // A body that is a whole chapter is not itself written.
            self.element(node, usize::from(node.name == "section"), false, &mut out);
        }
        out.push_str("</body></html>");
        out
    }
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
}

/// Sections within a chapter, for the table of contents.
fn headings(element: &Element, chapter: usize, depth: usize, out: &mut Vec<Heading>) {
    for child in element.elements().filter(|e| e.name == "section") {
        if let (Some(title), true) = (child.title(), out.len() < MAX_CONTENTS) {
            // Without an id of its own the entry leads to the start of the chapter.
            out.push(Heading { title, chapter, anchor: child.id.clone(), depth });
        }
        if depth < 8 {
            headings(child, chapter, depth + 1, out);
        }
    }
}

fn outline_of(xml: &str) -> Result<Outline, MediaError> {
    let book = load(xml, None)?;
    let parts = chapters(&book);
    let writer = Writer::new(&book, &parts);
    let mut chapters = Vec::new();
    let mut contents = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let size = writer.chapter(part).len() as u64;
        chapters.push(Chapter { path: chapter_name(index), size, narrated: false });
        if let (Some(title), true) = (&part.title, contents.len() < MAX_CONTENTS) {
            contents.push(Heading { title: title.clone(), chapter: index, anchor: None, depth: 0 });
        }
        for node in &part.nodes {
            headings(node, index, usize::from(node.name == "section"), &mut contents);
        }
    }
    if chapters.is_empty() {
        return Err(corrupt("the FictionBook has nothing to read"));
    }
    Ok(Outline { chapters, contents, right_to_left: false })
}

/// The number in a name such as `section-3.xhtml`.
fn numbered(name: &str, prefix: &str, endings: &[&str]) -> Option<usize> {
    let (number, ending) = name.strip_prefix(prefix)?.split_once('.')?;
    endings.contains(&ending).then(|| number.parse().ok())?
}

fn resource_of(xml: &str, name: &str) -> Result<Option<Resource>, MediaError> {
    if let Some(index) = numbered(name, "section-", &["xhtml"]) {
        let book = load(xml, None)?;
        let parts = chapters(&book);
        let writer = Writer::new(&book, &parts);
        return Ok(parts.get(index).map(|p| Resource::Text(writer.chapter(p).into_bytes())));
    }
    let Some(index) = numbered(name, "image-", &["jpg", "png"]) else { return Ok(None) };
    let Some(encoded) = load(xml, Some(index))?.wanted else { return Ok(None) };
    let packed: String = encoded.split_ascii_whitespace().collect();
    let Ok(bytes) = STANDARD.decode(packed) else { return Ok(None) };
    // What it is is told by its first bytes, whatever the book says.
    Ok(archive::image_type(&bytes).map(|kind| Resource::Image(bytes, kind)))
}

/// Blocking: call from the blocking pool.
pub fn outline(path: &Path) -> Result<Outline, MediaError> {
    outline_of(&fb2::text_of(path)?.ok_or_else(|| corrupt("too large to open"))?)
}

/// Blocking. A chapter or a picture, or None if the book has none of that name.
pub fn resource(path: &Path, name: &str) -> Result<Option<Resource>, MediaError> {
    resource_of(&fb2::text_of(path)?.ok_or_else(|| corrupt("too large to open"))?, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &str = r##"<FictionBook xmlns:l="x"><description><title-info><book-title>T</book-title>
</title-info></description>
<body><title><p>Ash</p></title>
<section id="one"><title><p>The <emphasis>First</emphasis></p></title>
 <p>A &lt;script&gt;alert(1)&lt;/script&gt; &amp; more<a l:href="#n1" type="note">1</a></p>
 <script>alert(2)</script><image l:href="#dot.png"/>
 <section id="inner"><title><p>Within</p></title><empty-line/><poem><stanza><v>A line</v></stanza></poem></section>
</section>
<section><p onclick="alert(3)">Second</p><a l:href="javascript:alert(4)" id="q&quot;x">out</a></section>
</body>
<body name="notes"><section id="n1"><p>A note</p></section></body>
<binary id="dot.png" content-type="image/png">iVBORw0K
Ggo=</binary></FictionBook>"##;

    fn text(name: &str) -> String {
        match resource_of(BOOK, name).unwrap() {
            Some(Resource::Text(bytes)) => String::from_utf8(bytes).unwrap(),
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn sections_are_chapters_with_contents_links_and_pictures() {
        let outline = outline_of(BOOK).unwrap();
        let paths: Vec<_> = outline.chapters.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["section-0.xhtml", "section-1.xhtml", "section-2.xhtml"]);
        let contents: Vec<_> =
            outline.contents.iter().map(|h| (h.title.as_str(), h.chapter, h.depth)).collect();
        assert_eq!(contents, [("The First", 0, 0), ("Within", 0, 1), ("Notes", 2, 0)]);
        assert_eq!(outline.contents[1].anchor.as_deref(), Some("inner"));

        let first = text("section-0.xhtml");
        assert!(first.contains("<h2><span>Ash</span><br/></h2>"), "{first}");
        assert!(first.contains(r#"<div id="one"><h2><span>The <em>First</em>"#), "{first}");
        assert!(first.contains(r#"<a href="section-2.xhtml#n1">1</a>"#), "{first}");
        assert!(first.contains(r#"<img src="image-0.png" alt=""/>"#), "{first}");
        assert!(first.contains(r#"<p class="v">A line</p>"#), "{first}");
        assert!(matches!(resource_of(BOOK, "image-0.png").unwrap(), Some(Resource::Image(_, "image/png"))));
    }

    #[test]
    fn nothing_from_the_book_becomes_markup() {
        let first = text("section-0.xhtml");
        assert!(first.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; more"), "{first}");
        assert!(!first.contains("<script"), "{first}");
        let second = text("section-1.xhtml");
        assert!(!second.contains("onclick"), "{second}");
        assert!(second.contains(r#"id="q&quot;x""#), "{second}");
        for name in ["section-3.xhtml", "section-0.html", "image-9.jpg", "../x", "image-0.svg"] {
            assert_eq!(resource_of(BOOK, name).unwrap(), None, "{name}");
        }
    }

    #[test]
    fn damaged_books_are_refused() {
        for bad in ["", "<html/>", "<FictionBook><body></wrong>"] {
            assert!(outline_of(bad).is_err(), "{bad}");
        }
        let deep = "<FictionBook><body>".to_owned() + &"<p>".repeat(fb2::MAX_DEPTH);
        assert!(outline_of(&deep).is_err());
        // No sections at all is still a book.
        let flat = "<FictionBook><body><p>Only</p></body></FictionBook>";
        assert_eq!(outline_of(flat).unwrap().chapters.len(), 1);
    }
}
