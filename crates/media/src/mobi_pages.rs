//! Turns the text of a MOBI or AZW3 book into what the reader takes from an EPUB: chapters, a
//! table of contents, stylesheets and pictures.
//!
//! Both formats keep one long run of HTML, cut into compressed records. In the older MOBI layout a
//! link gives a byte position in that run and a chapter ends at a page break. In AZW3 (KF8) each
//! chapter is a frame with fragments to be put into it, listed in an index. The HTML is the
//! book's own, so the reader must treat it as hostile, as it does an EPUB's.

use std::collections::BTreeSet;
use std::fs::File;
use std::ops::Range;
use std::path::Path;

use crate::mobi::{Database, NONE, not_a_book, number};
use crate::mobi_huff::{self, Huffman};
use crate::reading::{Chapter, Heading, Outline, Resource};
use crate::text::clean;
use crate::{MediaError, archive, cover};

const MAX_HEADER_RECORD: u64 = 1024 * 1024;
const MAX_TEXT: usize = 32 * 1024 * 1024;
pub(crate) const MAX_RECORD: u64 = 64 * 1024;
const MAX_INDEX_RECORD: u64 = 1024 * 1024;
const MAX_INDEX_RECORDS: u32 = 2_000;
const MAX_ENTRIES: usize = 50_000;
const MAX_CHAPTERS: usize = 5_000;
const MAX_CONTENTS: usize = 5_000;
const MAX_TARGETS: usize = 50_000;
/// How many bytes putting fragments into their frames may shift in all.
const MAX_SHIFTED: usize = 1 << 29;
/// The number the header gives for HUFF/CDIC compression: "DH".
const HUFF_CDIC: u16 = 0x4448;

struct Book {
    database: Database,
    /// The record the header is in. A combined book has two, and the later one is read.
    base: usize,
    header: Vec<u8>,
    /// The record of the first picture, counted from the start of the file.
    pictures: Option<usize>,
}

/// A chapter as it is once put together, still in the book's own encoding.
struct Part {
    /// Where it starts in the whole text.
    start: usize,
    bytes: Vec<u8>,
}

struct Text {
    parts: Vec<Part>,
    /// Stylesheets and drawings, which AZW3 keeps after the chapters.
    flows: Vec<Vec<u8>>,
    /// Where each fragment goes, which is what AZW3 links count from.
    fragments: Vec<usize>,
    kf8: bool,
}

struct Entry {
    label: Vec<u8>,
    tags: Vec<(u8, Vec<u32>)>,
}

impl Entry {
    fn values(&self, tag: u8) -> Option<&[u32]> {
        self.tags.iter().find(|(t, _)| *t == tag).map(|(_, v)| v.as_slice())
    }

    fn value(&self, tag: u8, at: usize) -> Option<usize> {
        self.values(tag)?.get(at).map(|v| *v as usize)
    }
}

struct Index {
    entries: Vec<Entry>,
    /// The records holding the strings entries point to.
    strings: Vec<Vec<u8>>,
}

impl Index {
    fn string(&self, at: usize) -> Option<&[u8]> {
        let record = self.strings.get(at >> 16)?;
        let mut rest = record.get(at & 0xffff..)?;
        let length = varint(&mut rest)? as usize;
        rest.get(..length)
    }
}

fn corrupt() -> MediaError {
    not_a_book()
}

fn short(record: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(record.get(at..at + 2)?.try_into().ok()?))
}

/// A number written seven bits to a byte, the last marked by its high bit.
fn varint(rest: &mut &[u8]) -> Option<u32> {
    let mut value = 0_u32;
    for _ in 0..5 {
        let (&byte, after) = rest.split_first()?;
        *rest = after;
        value = value.checked_mul(128)? | u32::from(byte & 0x7f);
        if byte & 0x80 != 0 {
            return Some(value);
        }
    }
    None
}

impl Book {
    fn open(path: &Path) -> Result<Self, MediaError> {
        let mut database = Database::open(File::open(path)?)?;
        let first = database.record(0, MAX_HEADER_RECORD)?;
        if first.get(16..20) != Some(b"MOBI") {
            return Err(corrupt());
        }
        let pictures = field(&first, 108).filter(|v| *v != NONE).map(|v| v as usize);
        let (mut base, mut header) = (0, first);
        if let Some(boundary) = exth(&header, 121).filter(|v| *v != NONE && *v > 0) {
            let boundary = boundary as usize;
            if database.record(boundary - 1, MAX_HEADER_RECORD).is_ok_and(|r| r.starts_with(b"BOUNDARY")) {
                let second = database.record(boundary, MAX_HEADER_RECORD)?;
                if second.get(16..20) == Some(b"MOBI") {
                    (base, header) = (boundary, second);
                }
            }
        }
        if short(&header, 12).ok_or_else(corrupt)? != 0 {
            return Err(MediaError::Protected);
        }
        Ok(Self { database, base, header, pictures })
    }

    fn utf8(&self) -> bool {
        number(&self.header, 28) == Some(65001)
    }

    fn decode(&self, bytes: &[u8]) -> String {
        let encoding = if self.utf8() { encoding_rs::UTF_8 } else { encoding_rs::WINDOWS_1252 };
        encoding.decode_without_bom_handling(bytes).0.into_owned()
    }

    /// A record numbered from this part of the book.
    fn record(&mut self, index: u32, limit: u64) -> Result<Vec<u8>, MediaError> {
        self.database.record(self.base + index as usize, limit)
    }

    /// The whole text, decompressed.
    fn raw(&mut self) -> Result<Vec<u8>, MediaError> {
        let compression = short(&self.header, 0).ok_or_else(corrupt)?;
        let mut huffman = match compression {
            1 | 2 => None,
            HUFF_CDIC => Some(self.huffman()?),
            _ => return Err(MediaError::Unsupported),
        };
        let count = short(&self.header, 8).ok_or_else(corrupt)?;
        // What follows the text in each record, which is not text.
        let extra = field(&self.header, 240).map_or(0, |v| (v & 0xffff) as u16);
        let mut text = Vec::new();
        for index in 1..=u32::from(count) {
            let record = self.record(index, MAX_RECORD)?;
            let record = untrailed(&record, extra).ok_or_else(corrupt)?;
            match &mut huffman {
                Some(huffman) => huffman.unpack(record, &mut text, MAX_RECORD as usize)?,
                None if compression == 2 => unpack(record, &mut text)?,
                None => text.extend_from_slice(record),
            }
            if text.len() > MAX_TEXT {
                return Err(corrupt());
            }
        }
        Ok(text)
    }

    /// The tables of a HUFF/CDIC book: one record of codes and then its dictionaries.
    fn huffman(&mut self) -> Result<Huffman, MediaError> {
        let first = field(&self.header, 112).ok_or_else(corrupt)?;
        let count = field(&self.header, 116).ok_or_else(corrupt)?;
        if first == NONE || !(2..=mobi_huff::MAX_RECORDS).contains(&count) {
            return Err(corrupt());
        }
        let tables = self.record(first, MAX_INDEX_RECORD)?;
        let dictionaries = (1..count)
            .map(|n| self.record(first.saturating_add(n), MAX_INDEX_RECORD))
            .collect::<Result<_, _>>()?;
        Huffman::new(&tables, dictionaries)
    }

    fn index(&mut self, first: u32) -> Result<Index, MediaError> {
        let header = self.record(first, MAX_INDEX_RECORD)?;
        if !header.starts_with(b"INDX") {
            return Err(corrupt());
        }
        let at = number(&header, 4).ok_or_else(corrupt)? as usize;
        let count = number(&header, 24).ok_or_else(corrupt)?;
        let strings = number(&header, 52).ok_or_else(corrupt)?;
        if count > MAX_INDEX_RECORDS || strings > MAX_INDEX_RECORDS {
            return Err(corrupt());
        }
        // Which values an entry can hold, and which bits say that it does.
        let table = header.get(at..).filter(|t| t.starts_with(b"TAGX")).ok_or_else(corrupt)?;
        let length = number(table, 4).ok_or_else(corrupt)? as usize;
        let controls = number(table, 8).ok_or_else(corrupt)? as usize;
        let table = table.get(12..length).ok_or_else(corrupt)?.as_chunks::<4>().0;
        if controls > 8 {
            return Err(corrupt());
        }

        let mut entries = Vec::new();
        for index in 1..=count {
            let record = self.record(first.saturating_add(index), MAX_INDEX_RECORD)?;
            let offsets = number(&record, 20).ok_or_else(corrupt)? as usize;
            let listed = number(&record, 24).ok_or_else(corrupt)? as usize;
            if listed > MAX_ENTRIES || entries.len() + listed > MAX_ENTRIES {
                return Err(corrupt());
            }
            for n in 0..listed {
                let start = short(&record, offsets + 4 + n * 2).ok_or_else(corrupt)?;
                let data = record.get(usize::from(start)..).ok_or_else(corrupt)?;
                entries.push(entry(data, table, controls).ok_or_else(corrupt)?);
            }
        }
        let strings = (1..=strings)
            .map(|n| self.record(first.saturating_add(count).saturating_add(n), MAX_INDEX_RECORD))
            .collect::<Result<_, _>>()?;
        Ok(Index { entries, strings })
    }

    fn text(&mut self) -> Result<Text, MediaError> {
        let raw = self.raw()?;
        let kf8 = number(&self.header, 36).is_some_and(|version| version >= 8);
        let skeletons = field(&self.header, 252).filter(|v| *v != NONE);
        let fragments = field(&self.header, 248).filter(|v| *v != NONE);
        let (Some(skeletons), Some(fragments), true) = (skeletons, fragments, kf8) else {
            return Ok(Text { parts: pages(&raw), flows: Vec::new(), fragments: Vec::new(), kf8: false });
        };

        // The chapters come first, then each stylesheet and drawing.
        let mut ranges = Vec::new();
        if let Some(at) = field(&self.header, 192).filter(|v| *v != NONE) {
            let table = self.record(at, MAX_INDEX_RECORD)?;
            if table.starts_with(b"FDST") {
                let count = number(&table, 8).unwrap_or(0).min(MAX_INDEX_RECORDS) as usize;
                for n in 0..count {
                    let start = number(&table, 12 + n * 8).ok_or_else(corrupt)? as usize;
                    let end = number(&table, 16 + n * 8).ok_or_else(corrupt)? as usize;
                    ranges.push(start..end);
                }
            }
        }
        let body = ranges.first().cloned().unwrap_or(0..raw.len());
        let body = raw.get(body).ok_or_else(corrupt)?;
        let flows = ranges
            .iter()
            .map(|r| raw.get(r.clone()).map(<[u8]>::to_vec).ok_or_else(corrupt))
            .collect::<Result<_, _>>()?;

        let skeletons = self.index(skeletons)?.entries;
        let fragments = self.index(fragments)?.entries;
        let positions = fragments
            .iter()
            .map(|f| std::str::from_utf8(&f.label).ok()?.parse().ok())
            .collect::<Option<Vec<usize>>>()
            .ok_or_else(corrupt)?;
        if skeletons.len() > MAX_CHAPTERS {
            return Err(corrupt());
        }
        let mut parts = Vec::new();
        let (mut next, mut end, mut shifted) = (0, 0, 0_usize);
        for skeleton in &skeletons {
            let count = skeleton.value(1, 0).ok_or_else(corrupt)?;
            let start = skeleton.value(6, 0).ok_or_else(corrupt)?;
            let length = skeleton.value(6, 1).ok_or_else(corrupt)?;
            // They follow one another, so no byte of the text is used twice.
            if start < end {
                return Err(corrupt());
            }
            end = start.checked_add(length).ok_or_else(corrupt)?;
            let mut bytes = body.get(start..end).ok_or_else(corrupt)?.to_vec();
            for _ in 0..count {
                let fragment = fragments.get(next).ok_or_else(corrupt)?;
                let length = fragment.value(6, 1).ok_or_else(corrupt)?;
                let after = end.checked_add(length).ok_or_else(corrupt)?;
                let piece = body.get(end..after).ok_or_else(corrupt)?;
                let at = positions[next].checked_sub(start).filter(|at| *at <= bytes.len());
                let at = at.ok_or_else(corrupt)?;
                shifted += bytes.len() - at;
                if shifted > MAX_SHIFTED {
                    return Err(corrupt());
                }
                bytes.splice(at..at, piece.iter().copied());
                end = after;
                next += 1;
            }
            parts.push(Part { start, bytes });
        }
        Ok(Text { parts, flows, fragments: positions, kf8: true })
    }

    /// The contents, as positions in the text with their titles and depth, in reading order.
    fn contents(&mut self, text: &Text) -> Vec<(usize, String, usize)> {
        let Some(at) = field(&self.header, 244).filter(|v| *v != NONE) else { return Vec::new() };
        // A damaged list of contents is no reason to refuse the book.
        let Ok(index) = self.index(at) else { return Vec::new() };
        let mut found: Vec<_> = index
            .entries
            .iter()
            .take(MAX_CONTENTS)
            .filter_map(|e| {
                let linked = e.value(6, 0).zip(e.value(6, 1)).filter(|_| text.kf8);
                let position = match linked {
                    Some((fragment, offset)) => text.fragments.get(fragment)?.checked_add(offset)?,
                    None => e.value(1, 0)?,
                };
                let title = clean(&self.decode(index.string(e.value(3, 0)?)?))?;
                Some((position, title, e.value(4, 0).unwrap_or(0).min(8)))
            })
            .collect();
        // Calibre lists all the chapters before the sections within them.
        found.sort_by_key(|(position, _, depth)| (*position, *depth));
        found
    }
}

/// A field of the header, if the header is long enough to hold it.
fn field(header: &[u8], at: usize) -> Option<u32> {
    let length = number(header, 20)? as usize;
    number(header, at).filter(|_| at + 4 <= length.saturating_add(16))
}

/// A number from the details after the header.
fn exth(header: &[u8], wanted: u32) -> Option<u32> {
    field(header, 128).filter(|flags| flags & 0x40 != 0)?;
    let details = header.get((number(header, 20)? as usize).checked_add(16)?..)?;
    let count = number(details, 8).filter(|_| details.starts_with(b"EXTH"))?;
    let mut at = 12_usize;
    for _ in 0..count.min(1_000) {
        let kind = number(details, at)?;
        let size = number(details, at + 4)? as usize;
        if kind == wanted {
            return number(details, at + 8);
        }
        at = at.checked_add(size.max(8))?;
    }
    None
}

fn entry(data: &[u8], table: &[[u8; 4]], controls: usize) -> Option<Entry> {
    let (&length, rest) = data.split_first()?;
    let label = rest.get(..usize::from(length))?.to_vec();
    let rest = rest.get(usize::from(length)..)?;
    let (control, mut rest) = (rest.get(..controls)?, rest.get(controls..)?);
    let mut control = control.iter();
    let mut current = control.next();
    // How each value is measured: by how many numbers, or by how many bytes.
    let mut wanted = Vec::new();
    for &[tag, per, mask, last] in table {
        if last == 1 {
            current = control.next();
            continue;
        }
        let set = current? & mask;
        if set == 0 {
            continue;
        }
        if set == mask && mask.count_ones() > 1 {
            wanted.push((tag, None, Some(varint(&mut rest)? as usize)));
        } else {
            let times = usize::from(set >> mask.trailing_zeros());
            wanted.push((tag, Some(times * usize::from(per)), None));
        }
    }
    let mut tags = Vec::new();
    for (tag, count, bytes) in wanted {
        let mut values = Vec::new();
        if let Some(count) = count {
            for _ in 0..count {
                values.push(varint(&mut rest)?);
            }
        } else if let Some(bytes) = bytes {
            let stop = rest.len().checked_sub(bytes)?;
            while rest.len() > stop {
                values.push(varint(&mut rest)?);
            }
        }
        tags.push((tag, values));
    }
    Some(Entry { label, tags })
}

/// A text record without what is stored after its text.
fn untrailed(mut record: &[u8], extra: u16) -> Option<&[u8]> {
    for bit in (1..16).rev() {
        if extra & (1 << bit) == 0 {
            continue;
        }
        // The size is written backwards from the end and counts itself.
        let mut size = 0_usize;
        for &byte in record.get(record.len().saturating_sub(4)..)? {
            if byte & 0x80 != 0 {
                size = 0;
            }
            size = (size << 7) | usize::from(byte & 0x7f);
        }
        record = record.get(..record.len().checked_sub(size)?)?;
    }
    if extra & 1 != 0 {
        let size = usize::from(record.last()? & 3) + 1;
        record = record.get(..record.len().checked_sub(size)?)?;
    }
    Some(record)
}

/// PalmDOC compression: literal runs, spaces folded into letters, and copies of what came before.
fn unpack(packed: &[u8], out: &mut Vec<u8>) -> Result<(), MediaError> {
    // Each record is compressed by itself.
    let from = out.len();
    let mut bytes = packed.iter().copied();
    while let Some(byte) = bytes.next() {
        match byte {
            1..=8 => out.extend(bytes.by_ref().take(usize::from(byte))),
            0 | 9..=0x7f => out.push(byte),
            0xc0..=0xff => out.extend([b' ', byte ^ 0x80]),
            0x80..=0xbf => {
                let next = bytes.next().ok_or_else(corrupt)?;
                let both = (usize::from(byte) << 8 | usize::from(next)) & 0x3fff;
                let (back, length) = (both >> 3, (both & 7) + 3);
                if back == 0 || back > out.len() - from {
                    return Err(corrupt());
                }
                for _ in 0..length {
                    out.push(out[out.len() - back]);
                }
            }
        }
        if out.len() - from > MAX_RECORD as usize {
            return Err(corrupt());
        }
    }
    Ok(())
}

fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|w| w.eq_ignore_ascii_case(wanted))
}

/// Whether there is anything to see.
fn shows_something(html: &[u8]) -> bool {
    let mut inside = false;
    html.iter().enumerate().any(|(at, &byte)| match byte {
        b'<' => {
            inside = true;
            html[at..].get(..5).is_some_and(|t| t.eq_ignore_ascii_case(b"<img "))
        }
        b'>' => {
            inside = false;
            false
        }
        byte => !inside && !byte.is_ascii_whitespace(),
    })
}

/// The older layout has no chapters but the page breaks in its text.
fn pages(raw: &[u8]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut start = 0;
    let mut from = 1;
    while parts.len() + 1 < MAX_CHAPTERS {
        let Some(found) = raw.get(from..).and_then(|rest| find(rest, b"<mbp:pagebreak")) else { break };
        let at = from + found;
        // A page with nothing on it is left at the head of the next.
        if shows_something(&raw[start..at]) {
            parts.push(Part { start, bytes: raw[start..at].to_vec() });
            start = at;
        }
        from = at + 1;
    }
    let rest = &raw[start..];
    match parts.last_mut() {
        Some(last) if !shows_something(rest) => last.bytes.extend_from_slice(rest),
        _ => parts.push(Part { start, bytes: rest.to_vec() }),
    }
    parts
}

/// One attribute of one tag.
struct Attribute {
    /// The tag's name, in lower case.
    element: Vec<u8>,
    name: Vec<u8>,
    value: Vec<u8>,
    /// From the start of the name to the end of the value.
    span: Range<usize>,
}

fn attributes(html: &[u8]) -> Vec<Attribute> {
    let mut found = Vec::new();
    let mut at = 0;
    let skip = |at: &mut usize, keep: &dyn Fn(u8) -> bool| {
        while html.get(*at).is_some_and(|b| keep(*b)) {
            *at += 1;
        }
    };
    let space = |b: u8| b.is_ascii_whitespace() || b == b'/';
    let word = |b: u8| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>' | b'=');
    while at < html.len() {
        if html[at] != b'<' {
            at += 1;
            continue;
        }
        if html[at..].starts_with(b"<!--") {
            match find(&html[at..], b"-->") {
                Some(end) => at += end + 3,
                None => break,
            }
            continue;
        }
        at += 1;
        if !html.get(at).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let from = at;
        skip(&mut at, &word);
        let element = html[from..at].to_ascii_lowercase();
        loop {
            skip(&mut at, &space);
            let from = at;
            skip(&mut at, &word);
            if at == from {
                // The end of the tag, or something that is no name.
                break;
            }
            let name = html[from..at].to_ascii_lowercase();
            let mut end = at;
            skip(&mut at, &|b| b.is_ascii_whitespace());
            if html.get(at) != Some(&b'=') {
                at = end;
                continue;
            }
            at += 1;
            skip(&mut at, &|b| b.is_ascii_whitespace());
            let value = match html.get(at) {
                Some(&quote @ (b'"' | b'\'')) => {
                    at += 1;
                    let start = at;
                    skip(&mut at, &|b| b != quote);
                    let value = html[start..at].to_vec();
                    at = (at + 1).min(html.len());
                    value
                }
                _ => {
                    let start = at;
                    skip(&mut at, &|b| !b.is_ascii_whitespace() && b != b'>');
                    html[start..at].to_vec()
                }
            };
            end = at;
            found.push(Attribute { element: element.clone(), name, value, span: from..end });
        }
    }
    found
}

/// Kindle links count in base 32.
fn base32(digits: &[u8]) -> Option<usize> {
    std::str::from_utf8(digits).ok().and_then(|d| usize::from_str_radix(d, 32).ok())
}

/// The position in the text a link leads to, if it leads within the book.
fn target(text: &Text, attribute: &Attribute) -> Option<usize> {
    if attribute.element != b"a" {
        return None;
    }
    if !text.kf8 {
        return (attribute.name == b"filepos")
            .then(|| std::str::from_utf8(&attribute.value).ok()?.parse().ok())?;
    }
    let rest = attribute.value.strip_prefix(b"kindle:pos:fid:")?;
    let (fragment, offset) = rest.split_at_checked(4)?;
    let offset = offset.strip_prefix(b":off:")?;
    text.fragments.get(base32(fragment)?)?.checked_add(base32(offset)?)
}

/// What an attribute naming something inside the book is written as for the reader.
fn renamed(text: &Text, attribute: &Attribute) -> Option<String> {
    if let Some(position) = target(text, attribute) {
        let chapter = chapter_of(&text.parts, position);
        return Some(format!(r#"href="part-{chapter}.html#at{position}""#));
    }
    if !text.kf8 {
        let index: usize = (attribute.element == b"img" && attribute.name == b"recindex")
            .then(|| std::str::from_utf8(&attribute.value).ok()?.parse().ok())??;
        return Some(format!(r#"src="image-{index}.jpg""#));
    }
    let name = std::str::from_utf8(&attribute.name).ok()?;
    if let Some(rest) = attribute.value.strip_prefix(b"kindle:embed:") {
        return Some(format!(r#"{name}="image-{}.jpg""#, base32(rest.get(..4)?)?));
    }
    let rest = attribute.value.strip_prefix(b"kindle:flow:")?;
    Some(format!(r#"{name}="flow-{}.css""#, base32(rest.get(..4)?)?))
}

fn chapter_of(parts: &[Part], position: usize) -> usize {
    parts.partition_point(|p| p.start <= position).saturating_sub(1)
}

/// Where in a chapter a mark for this position can be written: never inside a tag or a character.
fn mark_at(bytes: &[u8], offset: usize) -> usize {
    let mut at = offset.min(bytes.len());
    while at > 0 && at < bytes.len() && bytes[at] & 0xc0 == 0x80 {
        at -= 1;
    }
    if let Some(open) = bytes[..at].iter().rposition(|b| matches!(b, b'<' | b'>'))
        && bytes[open] == b'<'
    {
        at = open;
    }
    // Nothing is shown before the body.
    match find(bytes, b"<body") {
        Some(body) => {
            let inside = bytes[body..].iter().position(|b| *b == b'>').map_or(at, |end| body + end + 1);
            at.max(inside)
        }
        None => at,
    }
}

/// Where the first thing to see begins, so that the contents needs no mark for a chapter's start.
fn opens(part: &Part, position: usize) -> bool {
    let offset = position.saturating_sub(part.start);
    !shows_something(&part.bytes[..mark_at(&part.bytes, offset)])
}

/// Blocking: call from the blocking pool.
pub fn outline(path: &Path) -> Result<Outline, MediaError> {
    let mut book = Book::open(path)?;
    let text = book.text()?;
    if text.parts.is_empty() || text.parts.iter().all(|p| p.bytes.is_empty()) {
        return Err(corrupt());
    }
    let contents = book
        .contents(&text)
        .into_iter()
        .map(|(position, title, depth)| {
            let chapter = chapter_of(&text.parts, position);
            let anchor = (!opens(&text.parts[chapter], position)).then(|| format!("at{position}"));
            Heading { title, chapter, anchor, depth }
        })
        .collect();
    let chapters = text
        .parts
        .iter()
        .enumerate()
        .map(|(n, p)| Chapter { path: format!("part-{n}.html"), size: p.bytes.len() as u64, narrated: false })
        .collect();
    Ok(Outline { chapters, contents, right_to_left: false })
}

/// The number in a name such as `part-3.html`.
fn numbered(name: &str, prefix: &str, suffix: &str) -> Option<usize> {
    name.strip_prefix(prefix)?.strip_suffix(suffix)?.parse().ok()
}

/// Blocking. A chapter, stylesheet or picture, or None if the book has none of that name.
pub fn resource(path: &Path, name: &str) -> Result<Option<Resource>, MediaError> {
    let mut book = Book::open(path)?;
    if let Some(number) = numbered(name, "image-", ".jpg") {
        let Some(index) = book.pictures.zip(number.checked_sub(1)).and_then(|(a, b)| a.checked_add(b)) else {
            return Ok(None);
        };
        let Ok(bytes) = book.database.record(index, cover::MAX_SOURCE_BYTES) else { return Ok(None) };
        // What it is is told by its first bytes, whatever the book says.
        return Ok(archive::image_type(&bytes).map(|kind| Resource::Image(bytes, kind)));
    }
    if let Some(number) = numbered(name, "flow-", ".css") {
        let text = book.text()?;
        // The first is the chapters themselves.
        let flow = text.flows.get(number).filter(|_| number > 0);
        return Ok(flow.map(|f| Resource::Text(book.decode(f).into_bytes())));
    }
    let Some(number) = numbered(name, "part-", ".html") else { return Ok(None) };
    let text = book.text()?;
    let Some(part) = text.parts.get(number) else { return Ok(None) };

    // Every place in this chapter that a link or the contents leads to gets a mark.
    let mut targets = BTreeSet::new();
    for other in &text.parts {
        let links = attributes(&other.bytes);
        targets.extend(
            links.iter().filter_map(|a| target(&text, a)).filter(|p| chapter_of(&text.parts, *p) == number),
        );
        if targets.len() > MAX_TARGETS {
            return Err(corrupt());
        }
    }
    let contents = book.contents(&text).into_iter().map(|(position, ..)| position);
    targets.extend(contents.filter(|p| chapter_of(&text.parts, *p) == number));

    let mut edits: Vec<(Range<usize>, String)> = targets
        .into_iter()
        .map(|position| {
            let at = mark_at(&part.bytes, position.saturating_sub(part.start));
            (at..at, format!(r#"<a id="at{position}"></a>"#))
        })
        .collect();
    for attribute in attributes(&part.bytes) {
        if let Some(new) = renamed(&text, &attribute) {
            edits.push((attribute.span, new));
        }
    }
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let mut out = Vec::with_capacity(part.bytes.len());
    let mut done = 0;
    for (span, new) in edits {
        let Some(before) = part.bytes.get(done..span.start) else { continue };
        out.extend_from_slice(before);
        out.extend_from_slice(new.as_bytes());
        done = span.end;
    }
    out.extend_from_slice(&part.bytes[done..]);
    Ok(Some(Resource::Text(book.decode(&out).into_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    /// Books of our own writing, converted by Calibre 9.21 to each layout.
    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    fn text(book: &Path, name: &str) -> String {
        match resource(book, name).unwrap() {
            Some(Resource::Text(bytes)) => String::from_utf8(bytes).unwrap(),
            other => panic!("{name}: {other:?}"),
        }
    }

    /// Every layout gives the same book: chapters, contents, working links and pictures.
    #[test]
    fn each_layout_reads_alike() {
        for name in ["old.mobi", "plain.mobi", "both.mobi", "new.azw3"] {
            let book = fixture(name);
            let outline = outline(&book).unwrap();
            let chapters: Vec<_> = outline.chapters.iter().map(|c| text(&book, &c.path)).collect();
            let holding = |wanted: &str| chapters.iter().position(|c| c.contains(wanted)).unwrap();

            let titles: Vec<_> = outline.contents.iter().map(|h| h.title.as_str()).collect();
            let order =
                ["The Harbour", "Halfway 1", "The Cafe", "Halfway 2", "The Long Road", "Halfway 3", "Notes"];
            assert_eq!(titles, order, "{name}");
            // Calibre writes the contents of the older layout all at one depth.
            let nested = matches!(name, "new.azw3" | "both.mobi");
            let depths: Vec<_> = outline.contents.iter().map(|h| h.depth).collect();
            assert_eq!(depths, [0, 1, 0, 1, 0, 1, 0].map(|d| if nested { d } else { 0 }), "{name}");
            // Each entry leads to the chapter holding its heading, and to a mark if not its top.
            for heading in &outline.contents {
                let chapter = &chapters[heading.chapter];
                assert!(chapter.contains(&heading.title), "{name}: {}", heading.title);
                if let Some(anchor) = &heading.anchor {
                    assert!(chapter.contains(&format!(r#"id="{anchor}""#)), "{name}: {anchor}");
                }
            }
            assert!(chapters[0].contains("Zoë walked past the café"), "{name}");

            // The link to the last chapter lands just before what it names.
            let first = &chapters[holding("the mark in the last chapter")];
            let link = first.split("the mark in the last chapter").next().unwrap();
            let link = link.rsplit("href=\"").next().unwrap().split('"').next().unwrap();
            let (path, anchor) = link.split_once('#').unwrap();
            assert_eq!(path, format!("part-{}.html", holding("THE MARK IS HERE")), "{name}");
            let marked = text(&book, path);
            let after = marked.split(&format!(r#"<a id="{anchor}"></a>"#)).nth(1).unwrap();
            assert!(after.find("THE MARK IS HERE").unwrap() < 200, "{name}: {after:.300}");

            let pictures: Vec<_> = chapters
                .iter()
                .flat_map(|c| c.split("src=\"").skip(1))
                .map(|rest| rest.split('"').next().unwrap())
                .collect();
            assert_eq!(pictures.len(), 2, "{name}");
            for picture in pictures {
                assert!(matches!(resource(&book, picture).unwrap(), Some(Resource::Image(..))), "{name}");
            }
            for missing in ["part-99.html", "image-0.jpg", "image-99.jpg", "flow-0.css", "../x"] {
                assert_eq!(resource(&book, missing).unwrap(), None, "{name}: {missing}");
            }
        }
    }

    #[test]
    fn azw3_keeps_its_stylesheets() {
        let book = fixture("new.azw3");
        let chapter = text(&book, "part-0.html");
        let sheet = chapter.split("href=\"flow-").nth(1).unwrap().split('"').next().unwrap();
        assert!(text(&book, &format!("flow-{sheet}")).contains('{'));
        assert!(!chapter.contains("kindle:"), "{chapter}");
    }

    /// Cut short, or with bytes changed, a book is refused or read, and nothing panics.
    #[test]
    fn damage_never_panics() {
        for name in ["old.mobi", "new.azw3"] {
            let whole = std::fs::read(fixture(name)).unwrap();
            let try_it = |bytes: &[u8]| {
                let mut file = tempfile::NamedTempFile::new().unwrap();
                file.write_all(bytes).unwrap();
                let _ = outline(file.path());
                let _ = resource(file.path(), "part-0.html");
            };
            for length in (0..whole.len()).step_by(499) {
                try_it(&whole[..length]);
            }
            for at in (0..whole.len()).step_by(61) {
                let mut broken = whole.clone();
                broken[at] = 0xff;
                try_it(&broken);
            }
        }
    }

    #[test]
    fn protected_and_unknown_compression_are_told_apart() {
        let whole = std::fs::read(fixture("old.mobi")).unwrap();
        let first = u32::from_be_bytes(whole[78..82].try_into().unwrap()) as usize;
        for (at, value, protected) in [(12, 2_u16, true), (0, 3, false)] {
            let mut changed = whole.clone();
            changed[first + at..first + at + 2].copy_from_slice(&value.to_be_bytes());
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(&changed).unwrap();
            let error = outline(file.path()).unwrap_err();
            assert_eq!(matches!(error, MediaError::Protected), protected, "{error}");
            assert_eq!(matches!(error, MediaError::Unsupported), !protected, "{error}");
        }
    }

    /// The book again, its text packed with HUFF/CDIC in place of what it was.
    fn huffed(name: &str) -> tempfile::NamedTempFile {
        use crate::mobi_huff::writer::{Entry, pack, write};

        let whole = std::fs::read(fixture(name)).unwrap();
        let count = usize::from(u16::from_be_bytes([whole[76], whole[77]]));
        let offset = |n: usize| match n == count {
            true => whole.len(),
            false => number(&whole, 78 + n * 8).unwrap() as usize,
        };
        let mut records: Vec<Vec<u8>> =
            (0..count).map(|n| whole[offset(n)..offset(n + 1)].to_vec()).collect();

        // The text, record by record, as it was before any packing.
        let header = records[0].clone();
        let (compression, texts) = (short(&header, 0).unwrap(), usize::from(short(&header, 8).unwrap()));
        let extra = field(&header, 240).map_or(0, |v| v as u16);
        let plain: Vec<Vec<u8>> = (1..=texts)
            .map(|n| {
                let record = untrailed(&records[n], extra).unwrap();
                let mut out = Vec::new();
                match compression {
                    2 => unpack(record, &mut out).unwrap(),
                    _ => out = record.to_vec(),
                }
                out
            })
            .collect();

        // Some words as phrases, one of them made of two others, and every byte.
        let words: [&[u8]; 4] = [b"the ", b"<p", b"and", b"ing "];
        let mut entries: Vec<Entry> =
            words.iter().map(|w| Entry { length: 4, bytes: w.to_vec(), plain: true }).collect();
        entries.push(Entry { length: 6, bytes: Vec::new(), plain: false });
        entries.extend((0..=255_u8).map(|b| Entry { length: 10, bytes: vec![b], plain: true }));
        let codes = write(&entries, 7).codes;
        entries[4].bytes = pack(&codes, &[2, 0]);
        let written = write(&entries, 7);
        let phrases: [&[u8]; 5] = [b"the ", b"<p", b"and", b"ing ", b"andthe "];
        for (n, text) in plain.iter().enumerate() {
            let mut rest = text.as_slice();
            let mut chosen = Vec::new();
            while let Some(&byte) = rest.first() {
                let found = phrases.iter().enumerate().rev().find(|(_, p)| rest.starts_with(p));
                let (phrase, length) = found.map_or((5 + usize::from(byte), 1), |(i, p)| (i, p.len()));
                chosen.push(phrase);
                rest = &rest[length..];
            }
            records[n + 1] = pack(&written.codes, &chosen);
        }

        let mut header = header;
        header[0..2].copy_from_slice(&HUFF_CDIC.to_be_bytes());
        header[112..116].copy_from_slice(&(count as u32).to_be_bytes());
        header[116..120].copy_from_slice(&(written.cdic.len() as u32 + 1).to_be_bytes());
        // Nothing follows the text in these records.
        if field(&header, 240).is_some() {
            header[240..244].copy_from_slice(&0_u32.to_be_bytes());
        }
        records[0] = header;
        records.push(written.huff);
        records.extend(written.cdic);

        let mut bytes = whole[..78].to_vec();
        bytes[76..78].copy_from_slice(&(records.len() as u16).to_be_bytes());
        let mut at = 78 + records.len() * 8;
        for record in &records {
            bytes.extend((at as u32).to_be_bytes());
            bytes.extend([0; 4]);
            at += record.len();
        }
        records.iter().for_each(|r| bytes.extend_from_slice(r));
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    /// A HUFF/CDIC book reads exactly as the book it was made from.
    #[test]
    fn huff_cdic_reads_like_the_original() {
        for name in ["old.mobi", "plain.mobi", "new.azw3"] {
            let original = fixture(name);
            let packed = huffed(name);
            let expected = outline(&original).unwrap();
            let got = outline(packed.path()).unwrap();
            assert_eq!((&got.chapters, &got.contents), (&expected.chapters, &expected.contents), "{name}");
            for chapter in &expected.chapters {
                assert_eq!(text(packed.path(), &chapter.path), text(&original, &chapter.path), "{name}");
            }
        }
    }

    #[test]
    fn damaged_huff_cdic_never_panics() {
        let whole = std::fs::read(huffed("new.azw3").path()).unwrap();
        let try_it = |bytes: &[u8]| {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(bytes).unwrap();
            let _ = outline(file.path());
        };
        for at in (0..whole.len()).step_by(97) {
            let mut broken = whole.clone();
            broken[at] ^= 0xff;
            try_it(&broken);
            try_it(&whole[..at]);
        }
    }

    #[test]
    fn palmdoc_unpacks() {
        let mut out = Vec::new();
        // "abc", a copy of it, a space and a letter, and a literal run.
        unpack(&[b'a', b'b', b'c', 0x80, 0x18, 0xc0 | b'd' & 0x7f, 2, 0xc3, 0xa9], &mut out).unwrap();
        assert_eq!(out, "abcabc dé".as_bytes());
        // A copy from before the record starts.
        assert!(unpack(&[b'a', 0x80, 0x18], &mut Vec::new()).is_err());
    }
}
