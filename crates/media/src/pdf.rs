//! Reads what a PDF says about itself: title, author, subject and number of pages.
//!
//! Only the objects on the way to those are read. Nothing here follows one stream into another,
//! so no file can make it recurse further than a value may be nested.
//!
//! A PDF that can't be followed is not called damaged: viewers repair a lot, and the book can
//! still be read. It only goes undescribed.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::ZlibDecoder;

use crate::text::{clean, split_people};
use crate::{BookTags, MediaError};

#[derive(Debug, Default)]
pub struct PdfInfo {
    pub tags: BookTags,
    pub pages: Option<u64>,
}

/// An object outside a stream is a dictionary of a few names and numbers.
const MAX_OBJECT: u64 = 1024 * 1024;
/// A stream as kept, and as unpacked. Tables of objects for very large books fit.
const MAX_PACKED: u64 = 8 * 1024 * 1024;
const MAX_UNPACKED: u64 = 32 * 1024 * 1024;
/// Every save that only appends adds a section.
const MAX_SECTIONS: usize = 64;
const MAX_ENTRIES: usize = 1_000_000;
const MAX_DEPTH: usize = 32;
const MAX_ITEMS: usize = 100_000;
const MAX_TEXT: usize = 1_000;
const MAX_DESCRIPTION: usize = 64 * 1024;
const MAX_PEOPLE: usize = 50;

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<PdfInfo, MediaError> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    Ok(describe(BufReader::new(file), size)?.unwrap_or_default())
}

fn describe<R: Read + Seek>(source: R, size: u64) -> std::io::Result<Option<PdfInfo>> {
    let mut pdf = Pdf { source, size, base: 0, entries: HashMap::new() };
    // Some files have something before the header, and count their offsets from the header.
    let head = pdf.bytes(0, 1024)?;
    let Some(base) = find(&head, b"%PDF-") else { return Ok(None) };
    pdf.base = base as u64;

    let Some(trailer) = pdf.trailer()? else { return Ok(None) };
    let mut info = PdfInfo::default();

    if let Some(Value::Dict(root)) = pdf.follow(trailer.get("Root"))?
        && let Some(Value::Dict(pages)) = pdf.follow(root.get("Pages"))?
        && let Some(Value::Int(count)) = pdf.follow(pages.get("Count"))?
    {
        info.pages = u64::try_from(count).ok().filter(|count| *count > 0);
    }
    // The text of an encrypted file is encrypted too.
    if trailer.contains_key("Encrypt") {
        return Ok(Some(info));
    }
    if let Some(Value::Dict(details)) = pdf.follow(trailer.get("Info"))? {
        let mut field = |name: &str, max: usize| -> std::io::Result<Option<String>> {
            Ok(match pdf.follow(details.get(name))? {
                Some(Value::Text(bytes)) => clean(&decode(&bytes)).filter(|text| text.len() <= max),
                _ => None,
            })
        };
        info.tags.title = field("Title", MAX_TEXT)?.filter(|title| is_title(title));
        info.tags.description = field("Subject", MAX_DESCRIPTION)?.filter(|subject| is_title(subject));
        if let Some(authors) = field("Author", MAX_TEXT)? {
            let people = split_people(&authors).into_iter().filter(|name| is_person(name));
            info.tags.authors = people.take(MAX_PEOPLE).collect();
        }
    }
    Ok(Some(info))
}

/// Programs that make PDFs often put the name of the file they worked from here, or a
/// placeholder. Those say less than the name the book is kept under.
fn is_title(title: &str) -> bool {
    const FILES: [&str; 14] = [
        ".doc", ".docx", ".dvi", ".indd", ".odt", ".pdf", ".ppt", ".pptx", ".ps", ".qxd", ".qxp", ".rtf",
        ".tex", ".txt",
    ];
    let lower = title.to_lowercase();
    lower.chars().any(char::is_alphabetic)
        && !matches!(lower.as_str(), "untitled" | "title" | "unknown" | "powerpoint presentation")
        && !lower.starts_with("microsoft word - ")
        && !lower.starts_with("microsoft powerpoint - ")
        && !FILES.iter().any(|end| lower.ends_with(end))
        && !lower.contains('\\')
        && !lower.starts_with('/')
}

fn is_person(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.chars().any(char::is_alphabetic)
        && !matches!(lower.as_str(), "admin" | "administrator" | "owner" | "unknown" | "user" | "author")
}

/// UTF-16 or UTF-8 by their byte order marks, else PDF's own encoding of one byte a letter.
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0.into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    // Where it differs from Latin-1 in what names and titles use.
    const HIGH: [char; 31] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™', 'ﬁ',
        'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž',
    ];
    bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9E => HIGH[usize::from(byte - 0x80)],
            0xA0 => '€',
            _ => char::from(byte),
        })
        .collect()
}

type Dict = HashMap<String, Value>;

#[derive(Clone, Debug)]
enum Value {
    Int(i64),
    Name(String),
    Text(Vec<u8>),
    Array(Vec<Value>),
    Dict(Dict),
    /// The number of another object.
    Ref(u32),
    /// Booleans, reals and null.
    Other,
}

impl Value {
    fn int(&self) -> Option<u64> {
        match self {
            Value::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Entry {
    Free,
    At(u64),
    /// Kept inside the object stream of this number.
    Within(u32),
}

struct Pdf<R> {
    source: R,
    size: u64,
    base: u64,
    entries: HashMap<u32, Entry>,
}

impl<R: Read + Seek> Pdf<R> {
    /// Up to `len` bytes from `at`.
    fn bytes(&mut self, at: u64, len: u64) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if at < self.size {
            self.source.seek(SeekFrom::Start(at))?;
            self.source.by_ref().take(len).read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    }

    /// Reads where every object is, newest section first, and returns what they say together.
    fn trailer(&mut self) -> std::io::Result<Option<Dict>> {
        let tail = self.bytes(self.size.saturating_sub(2048), 2048)?;
        let Some(start) = rfind(&tail, b"startxref")
            .and_then(|at| Parser::new(&tail[at + 9..]).value(0))
            .and_then(|value| value.int())
        else {
            return Ok(None);
        };
        let mut trailer = Dict::new();
        let mut next = vec![start];
        let mut seen = HashSet::new();
        while let Some(at) = next.pop() {
            if seen.len() >= MAX_SECTIONS || !seen.insert(at) {
                continue;
            }
            let Some(section) = self.section(at)? else { return Ok(None) };
            // Older sections wait; a table's stream of hidden objects comes before them.
            next.extend(section.get("Prev").and_then(Value::int));
            next.extend(section.get("XRefStm").and_then(Value::int));
            for (name, value) in section {
                trailer.entry(name).or_insert(value);
            }
        }
        Ok(Some(trailer))
    }

    /// One table or stream of where objects are, and the dictionary that goes with it.
    fn section(&mut self, at: u64) -> std::io::Result<Option<Dict>> {
        let at = self.base.saturating_add(at);
        let head = self.bytes(at, 64)?;
        if head.trim_ascii_start().starts_with(b"xref") {
            let bytes = self.bytes(at, MAX_PACKED)?;
            return Ok(self.table(&bytes));
        }
        let Some((dict, data)) = self.stream(at)? else { return Ok(None) };
        Ok(self.table_stream(&dict, &data).map(|()| dict))
    }

    fn table(&mut self, bytes: &[u8]) -> Option<Dict> {
        let mut parser = Parser::new(bytes);
        parser.keyword(b"xref")?;
        loop {
            if parser.keyword(b"trailer").is_some() {
                return match parser.value(0)? {
                    Value::Dict(dict) => Some(dict),
                    _ => None,
                };
            }
            let (first, count) = (parser.number()?, parser.number()?);
            for index in 0..count {
                let offset = parser.number()?;
                parser.number()?;
                let used = match parser.word()? {
                    b"n" => true,
                    b"f" => false,
                    _ => return None,
                };
                let entry = if used { Entry::At(offset) } else { Entry::Free };
                self.add(first.checked_add(index)?, entry)?;
            }
        }
    }

    fn table_stream(&mut self, dict: &Dict, data: &[u8]) -> Option<()> {
        let Some(Value::Array(widths)) = dict.get("W") else { return None };
        let widths: Vec<usize> =
            widths.iter().map(|w| w.int().filter(|w| *w <= 8).map(|w| w as usize)).collect::<Option<_>>()?;
        let [kind_width, second_width, third_width] = widths[..] else { return None };
        let row = kind_width + second_width + third_width;
        if row == 0 {
            return None;
        }
        let ranges: Vec<u64> = match dict.get("Index") {
            Some(Value::Array(index)) => index.iter().map(Value::int).collect::<Option<_>>()?,
            _ => vec![0, dict.get("Size")?.int()?],
        };
        let mut rows = data.chunks_exact(row);
        let number = |bytes: &[u8]| bytes.iter().fold(0u64, |n, &b| (n << 8) | u64::from(b));
        for range in ranges.as_chunks::<2>().0 {
            for index in 0..range[1] {
                let Some(fields) = rows.next() else { return Some(()) };
                let (kind, rest) = fields.split_at(kind_width);
                let second = number(&rest[..second_width]);
                let entry = match if kind_width == 0 { 1 } else { number(kind) } {
                    0 => Entry::Free,
                    1 => Entry::At(second),
                    2 => Entry::Within(u32::try_from(second).ok()?),
                    _ => continue,
                };
                self.add(range[0].checked_add(index)?, entry)?;
            }
        }
        Some(())
    }

    /// The first word about an object, from the newest section, is the one that counts.
    fn add(&mut self, number: u64, entry: Entry) -> Option<()> {
        if self.entries.len() >= MAX_ENTRIES {
            return None;
        }
        self.entries.entry(u32::try_from(number).ok()?).or_insert(entry);
        Some(())
    }

    /// The value itself, or what the object it points to says. One step only.
    fn follow(&mut self, value: Option<&Value>) -> std::io::Result<Option<Value>> {
        Ok(match value {
            Some(Value::Ref(number)) => self.object(*number)?,
            other => other.cloned(),
        })
    }

    fn object(&mut self, number: u32) -> std::io::Result<Option<Value>> {
        match self.entries.get(&number).copied() {
            Some(Entry::At(at)) => {
                let bytes = self.bytes(self.base.saturating_add(at), MAX_OBJECT)?;
                let mut parser = Parser::new(&bytes);
                Ok(parser.header(number).and_then(|()| parser.value(0)))
            }
            Some(Entry::Within(container)) => {
                // A stream of objects is never itself inside one.
                let Some(Entry::At(at)) = self.entries.get(&container).copied() else { return Ok(None) };
                let Some((dict, data)) = self.stream(self.base.saturating_add(at))? else { return Ok(None) };
                Ok(within(&dict, &data, number))
            }
            Some(Entry::Free) | None => Ok(None),
        }
    }

    /// The dictionary and unpacked contents of the stream object at `at`.
    fn stream(&mut self, at: u64) -> std::io::Result<Option<(Dict, Vec<u8>)>> {
        let bytes = self.bytes(at, MAX_OBJECT)?;
        let mut parser = Parser::new(&bytes);
        let Some(Value::Dict(dict)) = parser.any_header().and_then(|()| parser.value(0)) else {
            return Ok(None);
        };
        if parser.keyword(b"stream").is_none() {
            return Ok(None);
        }
        // The line ends after the keyword, and the data starts right there.
        let mut start = parser.at;
        start += usize::from(bytes.get(start) == Some(&b'\r'));
        start += usize::from(bytes.get(start) == Some(&b'\n'));
        let length = match dict.get("Length") {
            // Said elsewhere, as a plain number. Never by way of another stream.
            Some(Value::Ref(number)) => match self.entries.get(number).copied() {
                Some(Entry::At(at)) => {
                    let bytes = self.bytes(self.base.saturating_add(at), 256)?;
                    let mut parser = Parser::new(&bytes);
                    parser.header(*number).and_then(|()| parser.value(0)).and_then(|v| v.int())
                }
                _ => None,
            },
            other => other.and_then(Value::int),
        };
        let Some(length) = length.filter(|length| *length <= MAX_PACKED) else { return Ok(None) };
        let packed = self.bytes(at + start as u64, length)?;
        Ok(unpack(&dict, packed).map(|data| (dict, data)))
    }
}

/// An object kept in an unpacked object stream, which starts with where each one is.
fn within(dict: &Dict, data: &[u8], wanted: u32) -> Option<Value> {
    let count = dict.get("N")?.int()?;
    let first = usize::try_from(dict.get("First")?.int()?).ok()?;
    let mut parser = Parser::new(data);
    for _ in 0..count {
        let (number, offset) = (parser.number()?, parser.number()?);
        if number == u64::from(wanted) {
            let start = first.checked_add(usize::try_from(offset).ok()?)?;
            return Parser::new(data.get(start..)?).value(0);
        }
    }
    None
}

/// Undoes the one kind of packing that tables of objects use.
fn unpack(dict: &Dict, packed: Vec<u8>) -> Option<Vec<u8>> {
    let filter = match dict.get("Filter") {
        None => return Some(packed),
        Some(Value::Array(filters)) if filters.len() == 1 => &filters[0],
        Some(filter) => filter,
    };
    if !matches!(filter, Value::Name(name) if name == "FlateDecode") {
        return None;
    }
    let mut data = Vec::new();
    let read = ZlibDecoder::new(&packed[..]).take(MAX_UNPACKED + 1).read_to_end(&mut data);
    // What unpacked before a damaged end is still good.
    if (read.is_err() && data.is_empty()) || data.len() as u64 > MAX_UNPACKED {
        return None;
    }
    let parameters = match dict.get("DecodeParms") {
        Some(Value::Dict(parameters)) => Some(parameters),
        Some(Value::Array(all)) => match all.first() {
            Some(Value::Dict(parameters)) => Some(parameters),
            _ => None,
        },
        _ => None,
    };
    let number = |name: &str| parameters.and_then(|p| p.get(name)).and_then(Value::int);
    match number("Predictor").unwrap_or(1) {
        1 => Some(data),
        10.. => unpredict(&data, usize::try_from(number("Columns").unwrap_or(1)).ok()?),
        _ => None,
    }
}

/// PNG's row filters, for rows of one byte a column.
fn unpredict(data: &[u8], columns: usize) -> Option<Vec<u8>> {
    if columns == 0 || columns > 1024 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len());
    let mut above = vec![0u8; columns];
    for row in data.chunks_exact(columns + 1) {
        let mut left = 0u8;
        let mut corner = 0u8;
        for (index, &byte) in row[1..].iter().enumerate() {
            let up = above[index];
            let added = match row[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return None,
            };
            left = byte.wrapping_add(added);
            corner = up;
            above[index] = left;
        }
        out.extend_from_slice(&above);
    }
    Some(out)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let guess = i16::from(left) + i16::from(up) - i16::from(corner);
    let far = |value: u8| (guess - i16::from(value)).abs();
    if far(left) <= far(up) && far(left) <= far(corner) {
        left
    } else if far(up) <= far(corner) {
        up
    } else {
        corner
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    items: usize,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

impl<'a> Parser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Parser { bytes, at: 0, items: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    /// Past spaces and comments.
    fn skip(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if is_space(byte) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// A run of letters or digits.
    fn word(&mut self) -> Option<&'a [u8]> {
        self.skip();
        let start = self.at;
        while self.peek().is_some_and(|b| !is_space(b) && !is_delimiter(b)) {
            self.at += 1;
        }
        (self.at > start).then(|| &self.bytes[start..self.at])
    }

    fn number(&mut self) -> Option<u64> {
        std::str::from_utf8(self.word()?).ok()?.parse().ok()
    }

    /// Moves past `expected`, or not at all.
    fn keyword(&mut self, expected: &[u8]) -> Option<()> {
        let start = self.at;
        if self.word() == Some(expected) {
            return Some(());
        }
        self.at = start;
        None
    }

    /// `12 0 obj`
    fn header(&mut self, expected: u32) -> Option<()> {
        (self.number()? == u64::from(expected)).then_some(())?;
        self.number()?;
        self.keyword(b"obj")
    }

    fn any_header(&mut self) -> Option<()> {
        self.number()?;
        self.number()?;
        self.keyword(b"obj")
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        self.items += 1;
        if depth > MAX_DEPTH || self.items > MAX_ITEMS {
            return None;
        }
        self.skip();
        match self.peek()? {
            b'/' => {
                self.at += 1;
                Some(Value::Name(self.name()))
            }
            b'(' => {
                self.at += 1;
                self.literal().map(Value::Text)
            }
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip();
                    if self.bytes.get(self.at..self.at + 2) == Some(b">>".as_slice()) {
                        self.at += 2;
                        return Some(Value::Dict(dict));
                    }
                    (self.next()? == b'/').then_some(())?;
                    let name = self.name();
                    dict.insert(name, self.value(depth + 1)?);
                }
            }
            b'<' => {
                self.at += 1;
                self.hexadecimal().map(Value::Text)
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip();
                    if self.peek()? == b']' {
                        self.at += 1;
                        return Some(Value::Array(items));
                    }
                    items.push(self.value(depth + 1)?);
                }
            }
            _ => {
                let word = std::str::from_utf8(self.word()?).ok()?;
                let Ok(number) = word.parse::<i64>() else { return Some(Value::Other) };
                // Two numbers and an R point to an object.
                let start = self.at;
                if self.number().is_some() && self.keyword(b"R").is_some() {
                    return u32::try_from(number).ok().map(Value::Ref);
                }
                self.at = start;
                Some(Value::Int(number))
            }
        }
    }

    fn name(&mut self) -> String {
        let mut name = Vec::new();
        while let Some(byte) = self.peek().filter(|&b| !is_space(b) && !is_delimiter(b)) {
            self.at += 1;
            // `#20` stands for a byte.
            let escaped = (byte == b'#')
                .then(|| self.bytes.get(self.at..self.at + 2))
                .flatten()
                .and_then(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok());
            match escaped {
                Some(byte) => {
                    self.at += 2;
                    name.push(byte);
                }
                None => name.push(byte),
            }
        }
        String::from_utf8_lossy(&name).into_owned()
    }

    /// Text in brackets, which may hold further matched brackets.
    fn literal(&mut self) -> Option<Vec<u8>> {
        let mut text = Vec::new();
        let mut open = 0usize;
        loop {
            match self.next()? {
                b'(' => {
                    open += 1;
                    text.push(b'(');
                }
                b')' if open == 0 => return Some(text),
                b')' => {
                    open -= 1;
                    text.push(b')');
                }
                b'\\' => match self.next()? {
                    b'n' => text.push(b'\n'),
                    b'r' => text.push(b'\r'),
                    b't' => text.push(b'\t'),
                    b'b' | b'f' => {}
                    // A backslash at the end of a line joins it to the next.
                    b'\r' => {
                        if self.peek() == Some(b'\n') {
                            self.at += 1;
                        }
                    }
                    b'\n' => {}
                    digit @ b'0'..=b'7' => {
                        let mut code = u32::from(digit - b'0');
                        for _ in 0..2 {
                            let Some(digit @ b'0'..=b'7') = self.peek() else { break };
                            self.at += 1;
                            code = code * 8 + u32::from(digit - b'0');
                        }
                        text.push(code as u8);
                    }
                    other => text.push(other),
                },
                other => text.push(other),
            }
        }
    }

    fn hexadecimal(&mut self) -> Option<Vec<u8>> {
        let mut digits = Vec::new();
        loop {
            let byte = self.next()?;
            if byte == b'>' {
                break;
            }
            if !is_space(byte) {
                digits.push(char::from(byte).to_digit(16)? as u8);
            }
        }
        Some(digits.chunks(2).map(|pair| (pair[0] << 4) | pair.get(1).copied().unwrap_or(0)).collect())
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn info(bytes: &[u8]) -> PdfInfo {
        describe(Cursor::new(bytes), bytes.len() as u64).unwrap().unwrap_or_default()
    }

    /// Objects numbered from 1, a table of where they are, and a trailer.
    fn plain(objects: &[String], trailer: &str) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
        }
        let table = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(format!("trailer\n<< {trailer} >>\nstartxref\n{table}\n%%EOF\n").bytes());
        pdf
    }

    fn book(details: &str, more: &str) -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [] /Count 12 >>".to_owned(),
            details.to_owned(),
        ];
        plain(&objects, &format!("/Root 1 0 R /Info 3 0 R {more}"))
    }

    fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn a_book_says_its_title_author_and_pages() {
        let pdf = book(
            r"<< /Title (The Tides \(a study\)) /Author <FEFF0041006E006E00610020004C00F600770065> /Subject (Water \222 and the moon) >>",
            "",
        );
        let found = info(&pdf);
        assert_eq!(found.tags.title.as_deref(), Some("The Tides (a study)"));
        assert_eq!(found.tags.authors, ["Anna Löwe"]);
        assert_eq!(found.tags.description.as_deref(), Some("Water ™ and the moon"));
        assert_eq!(found.pages, Some(12));
    }

    #[test]
    fn what_a_program_left_behind_is_not_a_title() {
        for junk in ["Microsoft Word - draft3.doc", "tides.indd", "untitled", r"C:\\work\\a", "1234"] {
            let pdf = book(&format!("<< /Title ({junk}) /Author (admin) >>"), "");
            let found = info(&pdf);
            assert_eq!(found.tags.title, None, "{junk}");
            assert!(found.tags.authors.is_empty());
        }
    }

    #[test]
    fn the_text_of_an_encrypted_book_is_left_alone() {
        let found = info(&book("<< /Title (Sealed) >>", "/Encrypt << /Filter /Standard >>"));
        assert_eq!(found.tags.title, None);
        assert_eq!(found.pages, Some(12));
    }

    /// As newer programs write it: objects packed into a stream, found by a packed table.
    #[test]
    fn packed_objects_are_read() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [] /Count 3 >>",
            "<< /Title (Packed) >>",
        ];
        let mut header = String::new();
        let mut body = String::new();
        for (index, object) in objects.iter().enumerate() {
            header.push_str(&format!("{} {} ", index + 1, body.len()));
            body.push_str(object);
            body.push(' ');
        }
        let data = packed(format!("{header}{body}").as_bytes());
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let container = pdf.len();
        pdf.extend(
            format!(
                "4 0 obj\n<< /Type /ObjStm /N 3 /First {} /Filter /FlateDecode /Length {} >>\nstream\n",
                header.len(),
                data.len()
            )
            .bytes(),
        );
        pdf.extend(&data);
        pdf.extend(b"\nendstream\nendobj\n");
        let table = pdf.len();
        // Kind, a four-byte place and one more byte, filtered as each row less the one above.
        let rows: [[u8; 6]; 6] = {
            let row = |kind: u8, place: usize| {
                let p = (place as u32).to_be_bytes();
                [kind, p[0], p[1], p[2], p[3], 0]
            };
            [row(0, 0), row(2, 4), row(2, 4), row(2, 4), row(1, container), row(1, table)]
        };
        let mut filtered = Vec::new();
        let mut above = [0u8; 6];
        for row in rows {
            filtered.push(2);
            filtered.extend(row.iter().zip(above).map(|(&now, before)| now.wrapping_sub(before)));
            above = row;
        }
        let data = packed(&filtered);
        pdf.extend(
            format!(
                "5 0 obj\n<< /Type /XRef /Size 6 /W [1 4 1] /Root 1 0 R /Info 3 0 R /Filter /FlateDecode \
                 /DecodeParms << /Predictor 12 /Columns 6 >> /Length {} >>\nstream\n",
                data.len()
            )
            .bytes(),
        );
        pdf.extend(&data);
        pdf.extend(format!("\nendstream\nendobj\nstartxref\n{table}\n%%EOF\n").bytes());

        let found = info(&pdf);
        assert_eq!(found.tags.title.as_deref(), Some("Packed"));
        assert_eq!(found.pages, Some(3));
    }

    /// Each stream's length is said to be the next stream. A reader that follows that runs
    /// out of stack.
    #[test]
    fn a_chain_of_lengths_goes_one_step() {
        let chain: Vec<String> =
            (1..=20_000).map(|n| format!("<< /Length {} 0 R >>\nstream\nx\nendstream", n + 1)).collect();
        let found = info(&plain(&chain, "/Root 1 0 R /Info 1 0 R"));
        assert_eq!(found.pages, None);
    }

    #[test]
    fn nonsense_is_only_undescribed() {
        let deep = "[".repeat(100_000);
        for bytes in [
            b"not a pdf".to_vec(),
            b"%PDF-1.7\nstartxref\n999999999\n%%EOF".to_vec(),
            b"%PDF-1.7\nstartxref\n18446744073709551615\n%%EOF".to_vec(),
            plain(&[deep], "/Root 1 0 R /Info 1 0 R"),
            // A section that names itself as the one before it.
            b"%PDF-1.4\nxref\n0 0\ntrailer\n<< /Prev 9 >>\nstartxref\n9\n%%EOF".to_vec(),
        ] {
            let found = info(&bytes);
            assert_eq!(found.tags.title, None);
            assert_eq!(found.pages, None);
        }
    }
}
