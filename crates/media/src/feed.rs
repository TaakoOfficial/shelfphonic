//! Reads podcast feeds and OPML lists, which nobody vouches for.
//!
//! Entities a document defines are never expanded, so it can neither read files nor grow
//! without limit. Show notes are reduced to text and web links: no markup of theirs is kept.

use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};
use serde::{Deserialize, Serialize};

use crate::MediaError;
use crate::epub::attribute;
use crate::text::{MAX_KEY, clean, cut};

/// The newest episodes of a feed that are kept.
pub const MAX_EPISODES: usize = 2000;
pub const MAX_OPML_FEEDS: usize = 500;
const MAX_ITEMS: usize = 20_000;
const MAX_DEPTH: usize = 64;
const MAX_FIELD: usize = 100_000;
const MAX_NOTE_CHARS: usize = 20_000;
const MAX_BLOCKS: usize = 300;
/// Link addresses kept in one set of notes, in bytes, each copy counted.
const MAX_LINK_BYTES: usize = 16_384;
/// Notes kept for all the episodes of one feed, in bytes. Newest are kept first.
const MAX_ALL_NOTES: usize = 8 * 1024 * 1024;
const MAX_ADDRESS: usize = 4096;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Feed {
    pub title: String,
    pub author: String,
    pub description: Vec<Block>,
    pub site: Option<String>,
    pub image: Option<String>,
    /// Newest first.
    pub episodes: Vec<FeedEpisode>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct FeedEpisode {
    pub guid: String,
    /// The identifier before it was shortened, where it was.
    pub uncut_guid: Option<String>,
    pub title: String,
    pub notes: Vec<Block>,
    pub audio: String,
    /// One of [`MEDIA_TYPES`]. An episode that comes only as video has a `video/` type.
    pub audio_type: &'static str,
    pub size: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Milliseconds since the Unix epoch, or 0 if the feed does not say.
    pub published: i64,
    pub season: Option<i64>,
    pub number: Option<i64>,
}

/// A paragraph of show notes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub kind: BlockKind,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Paragraph,
    Item,
    Heading,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub text: String,
    /// An `http` or `https` address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

/// The kinds of sound and video that are played, with the file ending each is kept under.
pub const MEDIA_TYPES: [(&str, &str); 8] = [
    ("audio/mpeg", "mp3"),
    ("audio/mp4", "m4a"),
    ("audio/aac", "aac"),
    ("audio/ogg", "ogg"),
    ("audio/flac", "flac"),
    ("audio/wav", "wav"),
    ("video/mp4", "mp4"),
    ("video/webm", "webm"),
];

/// What an enclosure is, from what the feed calls it or else from its name. `None` for what
/// no browser plays.
fn media_type(declared: &str, address: &str) -> Option<&'static str> {
    let declared = declared.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let named = match declared.as_str() {
        "audio/mpeg" | "audio/mp3" | "audio/mpeg3" | "audio/x-mpeg" | "audio/x-mp3" => Some("audio/mpeg"),
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/x-m4b" | "audio/mp4a-latm" => Some("audio/mp4"),
        "audio/aac" | "audio/aacp" | "audio/x-aac" => Some("audio/aac"),
        "audio/ogg" | "audio/opus" | "application/ogg" => Some("audio/ogg"),
        "audio/flac" | "audio/x-flac" => Some("audio/flac"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("audio/wav"),
        "video/mp4" | "video/x-m4v" | "video/m4v" => Some("video/mp4"),
        "video/webm" => Some("video/webm"),
        _ => None,
    };
    // A video of another kind is not taken for one of these because of its name.
    if named.is_some() || declared.starts_with("video/") {
        return named;
    }
    let path = address.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let ending = path.rsplit_once('.')?.1;
    let ending = match ending {
        "m4b" => "m4a",
        "opus" => "ogg",
        "m4v" => "mp4",
        // Feeds that call a file audio mean the sound, whatever its name suggests.
        "mp4" if declared.starts_with("audio/") => "m4a",
        "webm" if declared.starts_with("audio/") => return None,
        other => other,
    };
    MEDIA_TYPES.iter().find(|(_, e)| *e == ending).map(|(kind, _)| *kind)
}

fn bad(message: &str) -> MediaError {
    MediaError::Corrupt(message.into())
}

/// Turns the bytes of an XML document into text.
fn decode(bytes: &[u8]) -> Result<String, MediaError> {
    if bytes.starts_with(&[0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe]) {
        let big = bytes[0] == 0xfe;
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units = pairs.iter().map(|&p| if big { u16::from_be_bytes(p) } else { u16::from_le_bytes(p) });
        return Ok(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect());
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_owned());
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_ascii_lowercase();
    if head.contains("iso-8859-1") || head.contains("windows-1252") {
        return Ok(bytes.iter().map(|&b| char::from(b)).collect());
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// Character references and the five predefined entities. A name the document might have
/// defined itself is left as written, for the show notes to read as HTML does.
fn reference(out: &mut String, found: &BytesRef) {
    if let Ok(Some(c)) = found.resolve_char_ref() {
        push(out, c.encode_utf8(&mut [0; 4]));
    } else if let Some(text) = quick_xml::escape::resolve_predefined_entity(found) {
        push(out, text);
    } else if found.len() <= 12 {
        push(out, "&");
        push(out, found);
        push(out, ";");
    }
}

fn push(out: &mut String, text: &str) {
    let mut end = MAX_FIELD.saturating_sub(out.len()).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&text[..end]);
}

#[derive(Default)]
struct Item {
    guid: String,
    title: String,
    description: String,
    content: String,
    summary: String,
    audio: String,
    kind: String,
    size: Option<i64>,
    duration: String,
    published: String,
    season: String,
    number: String,
}

#[derive(Default)]
struct Channel {
    title: String,
    author: String,
    description: String,
    summary: String,
    site: String,
    image: String,
    itunes_image: String,
}

fn address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let web = ["http://", "https://"]
        .iter()
        .any(|scheme| raw.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)));
    let plain = !raw.chars().any(|c| c.is_control() || c.is_whitespace());
    (web && plain && raw.len() <= MAX_ADDRESS).then(|| raw.to_owned())
}

fn short(raw: &str, most: usize) -> String {
    clean(raw).map(|t| t.chars().take(most).collect()).unwrap_or_default()
}

/// Reads an RSS feed. One that breaks off or is damaged partway gives what came before,
/// as long as that includes a title.
pub fn parse(bytes: &[u8]) -> Result<Feed, MediaError> {
    let text = decode(bytes)?;
    let mut reader = Reader::from_str(&text);
    // Many feeds are slightly malformed.
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    let mut path: Vec<String> = Vec::new();
    let mut channel = Channel::default();
    let mut item: Option<Item> = None;
    let mut episodes = Vec::new();
    let mut seen_items = 0;
    let mut field = String::new();
    let mut is_feed = false;
    // A feed that breaks off part way still gives what was read before.
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(tag) => {
                let name = tag.name().as_ref().to_ascii_lowercase();
                if path.len() >= MAX_DEPTH {
                    return Err(bad("the feed is nested too deeply"));
                }
                is_feed |= path.is_empty() && name == "rss";
                if name == "item" && item.is_none() {
                    seen_items += 1;
                    if seen_items > MAX_ITEMS {
                        break;
                    }
                    item = Some(Item::default());
                }
                attributes(&name, &tag, &mut channel, item.as_mut());
                path.push(name);
                // Text inside markup that is not escaped belongs to the field around it.
                if path.len() <= if item.is_some() { 4 } else { 3 } {
                    field.clear();
                }
            }
            Event::Empty(tag) => {
                let name = tag.name().as_ref().to_ascii_lowercase();
                attributes(&name, &tag, &mut channel, item.as_mut());
            }
            Event::Text(text) => push(&mut field, &text),
            Event::CData(text) => push(&mut field, &text),
            Event::GeneralRef(found) => reference(&mut field, &found),
            Event::End(_) => {
                let Some(name) = path.pop() else { continue };
                let parent = path.last().map(String::as_str).unwrap_or_default();
                if name == "item" {
                    if let Some(episode) = item.take().and_then(episode) {
                        episodes.push(episode);
                    }
                } else if parent == "item" {
                    if let Some(item) = item.as_mut() {
                        item_field(item, &name, &field);
                    }
                } else if parent == "channel" {
                    channel_field(&mut channel, &name, &field);
                } else if parent == "image" && name == "url" && item.is_none() {
                    channel.image = field.trim().to_owned();
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let title = short(&channel.title, 300);
    if !is_feed || title.is_empty() {
        return Err(bad("this is not a podcast feed"));
    }
    // Newest first; where dates are missing, the order of the feed is kept.
    episodes.sort_by_key(|(e, _): &(FeedEpisode, String)| std::cmp::Reverse(e.published));
    let mut guids = std::collections::HashSet::new();
    episodes.retain(|(e, _)| guids.insert(e.guid.clone()));
    episodes.truncate(MAX_EPISODES);
    // Only now, so that what is thrown away is never converted.
    let mut room = MAX_ALL_NOTES;
    let episodes = episodes
        .into_iter()
        .map(|(mut episode, body)| {
            if room > 0 {
                episode.notes = notes(&body);
                let size = episode.notes.iter().flat_map(|b| &b.runs);
                let size: usize = size.map(|r| r.text.len() + r.href.as_ref().map_or(0, String::len)).sum();
                room = room.saturating_sub(size);
            }
            episode
        })
        .collect();
    let description =
        if channel.description.trim().is_empty() { &channel.summary } else { &channel.description };
    Ok(Feed {
        title,
        author: short(&channel.author, 300),
        description: notes(description),
        site: address(&channel.site),
        image: address(&channel.itunes_image).or_else(|| address(&channel.image)),
        episodes,
    })
}

fn attributes(name: &str, tag: &BytesStart, channel: &mut Channel, item: Option<&mut Item>) {
    match (name, item) {
        ("enclosure", Some(item)) => {
            let url = attribute(tag, "url").unwrap_or_default();
            let kind = attribute(tag, "type").unwrap_or_default();
            // A feed may give video and audio. The first audio is taken, and video only
            // where there is none.
            let held = media_type(&item.kind, &item.audio);
            let better = media_type(&kind, &url).is_some_and(|new| match held {
                None => true,
                Some(held) => held.starts_with("video/") && !new.starts_with("video/"),
            });
            if better {
                item.size = attribute(tag, "length").and_then(|v| v.trim().parse().ok()).filter(|n| *n > 0);
                item.audio = url;
                item.kind = kind;
            }
        }
        ("itunes:image", None) => {
            if let Some(href) = attribute(tag, "href") {
                channel.itunes_image = href;
            }
        }
        _ => {}
    }
}

fn item_field(item: &mut Item, name: &str, value: &str) {
    let target = match name {
        "guid" => &mut item.guid,
        "title" => &mut item.title,
        "description" => &mut item.description,
        "content:encoded" => &mut item.content,
        "itunes:summary" => &mut item.summary,
        "pubdate" => &mut item.published,
        "itunes:duration" => &mut item.duration,
        "itunes:season" => &mut item.season,
        "itunes:episode" => &mut item.number,
        _ => return,
    };
    value.trim().clone_into(target);
}

fn channel_field(channel: &mut Channel, name: &str, value: &str) {
    let target = match name {
        "title" => &mut channel.title,
        "itunes:author" => &mut channel.author,
        "description" => &mut channel.description,
        "itunes:summary" => &mut channel.summary,
        "link" => &mut channel.site,
        _ => return,
    };
    value.trim().clone_into(target);
}

/// The episode, and the text its notes are still to be made from.
fn episode(item: Item) -> Option<(FeedEpisode, String)> {
    let audio = address(&item.audio)?;
    let audio_type = media_type(&item.kind, &audio)?;
    let guid = if item.guid.is_empty() { audio.clone() } else { item.guid.chars().take(1000).collect() };
    // It is indexed, and so kept within what either database indexes. The whole of it finds
    // an episode stored before it was cut.
    let whole = guid;
    let guid = cut(whole.clone(), 2 * MAX_KEY);
    let uncut_guid = (guid != whole).then_some(whole);
    let body = [item.content, item.description, item.summary]
        .into_iter()
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default();
    let title = short(&item.title, 500);
    let episode = FeedEpisode {
        guid,
        uncut_guid,
        title: if title.is_empty() { "Untitled episode".into() } else { title },
        notes: Vec::new(),
        audio,
        audio_type,
        size: item.size,
        duration_ms: duration_ms(&item.duration),
        published: date_ms(&item.published).unwrap_or(0),
        season: item.season.parse().ok().filter(|n| (0..10_000).contains(n)),
        number: item.number.parse().ok().filter(|n| (0..1_000_000).contains(n)),
    };
    Some((episode, body))
}

/// `3723`, `62:03` or `1:02:03`.
fn duration_ms(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut seconds = 0.0;
    for part in parts {
        let value: f64 = part.trim().parse().ok()?;
        if !(0.0..=1_000_000.0).contains(&value) {
            return None;
        }
        seconds = seconds * 60.0 + value;
    }
    // Longer than two weeks is nonsense.
    (seconds > 0.0 && seconds <= 1_209_600.0).then_some((seconds * 1000.0) as i64)
}

/// A date as RSS writes it: `Tue, 3 Jun 2025 10:30:00 +0200`.
fn date_ms(text: &str) -> Option<i64> {
    const MONTHS: [&str; 12] =
        ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let text = text.rsplit_once(',').map_or(text, |(_, rest)| rest);
    let mut words = text.split_whitespace();
    let day: i64 = words.next()?.parse().ok()?;
    let month = words.next()?.get(..3)?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|m| *m == month)? as i64 + 1;
    let mut year: i64 = words.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let mut clock = words.next().unwrap_or("0:0").split(':').map(|p| p.parse::<i64>().ok());
    let hour = clock.next().flatten()?;
    let minute = clock.next().flatten()?;
    let second = clock.next().flatten().unwrap_or(0);
    if !(1..=31).contains(&day) || !(1970..=9999).contains(&year) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let zone = words.next().unwrap_or("GMT").to_ascii_uppercase();
    let offset = match zone.as_str() {
        "EST" => -300,
        "EDT" => -240,
        "CST" => -360,
        "CDT" => -300,
        "MST" => -420,
        "MDT" => -360,
        "PST" => -480,
        "PDT" => -420,
        _ => match zone.split_at_checked(1) {
            Some((sign @ ("+" | "-"), digits)) if digits.len() == 4 => {
                let value: i64 = digits.parse().ok()?;
                let minutes = value / 100 * 60 + value % 100;
                if sign == "-" { -minutes } else { minutes }
            }
            _ => 0,
        },
    };
    // Howard Hinnant's days-from-civil.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hour * 3600 + (minute - offset) * 60 + second) * 1000)
}

/// The character a named or numbered reference in HTML stands for.
fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let value = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(value);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "hellip" => '\u{2026}',
        "rsquo" => '\u{2019}',
        "lsquo" => '\u{2018}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        "middot" => '\u{b7}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "trade" => '\u{2122}',
        "euro" => '\u{20ac}',
        "pound" => '\u{a3}',
        "deg" => '\u{b0}',
        "eacute" => 'é',
        "egrave" => 'è',
        "aacute" => 'á',
        "agrave" => 'à',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "auml" => 'ä',
        "ccedil" => 'ç',
        "ntilde" => 'ñ',
        _ => return None,
    })
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest[1..]
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .and_then(|(end, _)| Some((entity(&rest[1..=end])?, end + 2)));
        match found {
            Some((c, length)) => {
                out.push(c);
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What is being put together out of the HTML of show notes.
#[derive(Default)]
struct Notes {
    blocks: Vec<Block>,
    runs: Vec<Run>,
    kind: Option<BlockKind>,
    href: Option<String>,
    chars: usize,
    linked: usize,
}

impl Notes {
    fn text(&mut self, raw: &str) {
        let decoded = decode_entities(raw);
        for c in decoded.chars() {
            if self.chars >= MAX_NOTE_CHARS {
                return;
            }
            let c = if c.is_whitespace() || c.is_control() { ' ' } else { c };
            let spaced = self.runs.last().is_none_or(|r| r.text.ends_with(' '));
            if c == ' ' && spaced {
                continue;
            }
            self.chars += 1;
            if self.runs.last().is_none_or(|r| r.href != self.href)
                && let Some(href) = &self.href
            {
                if self.linked + href.len() > MAX_LINK_BYTES {
                    self.href = None;
                } else {
                    self.linked += href.len();
                }
            }
            match self.runs.last_mut() {
                Some(run) if run.href == self.href => run.text.push(c),
                _ => self.runs.push(Run { text: c.into(), href: self.href.clone() }),
            }
        }
    }

    fn end_block(&mut self) {
        let kind = self.kind.take().unwrap_or(BlockKind::Paragraph);
        let mut runs = std::mem::take(&mut self.runs);
        if let Some(last) = runs.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
        runs.retain(|r| !r.text.is_empty());
        if !runs.is_empty() && self.blocks.len() < MAX_BLOCKS {
            self.blocks.push(Block { kind, runs });
        }
    }
}

/// The value of an attribute written inside an HTML tag.
fn html_attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let start = from + found;
        from = start + name.len();
        // `data-href` is not `href`.
        if !lower[..start].ends_with(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
            continue;
        }
        let Some(value) = tag[from..].trim_start().strip_prefix('=') else { continue };
        let value = value.trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].split(quote).next(),
            _ => value.split(char::is_whitespace).next(),
        };
        return value.map(decode_entities);
    }
    None
}

/// Where the tag that began before `text` ends: the next `>` outside quotes.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    let mut previous = ' ';
    for (at, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if (c == '"' || c == '\'') && previous == '=' => quote = Some(c),
            None if c == '>' => return Some(at),
            None => {}
        }
        if !c.is_whitespace() {
            previous = c;
        }
    }
    None
}

/// Reduces the HTML, or plain text, of show notes to paragraphs of text and web links.
pub fn notes(source: &str) -> Vec<Block> {
    let mut out = Notes::default();
    let markup = ["</", "<p", "<br", "<a ", "<div", "<ul", "<li"].iter().any(|t| source.contains(t));
    if !markup {
        for line in source.lines() {
            out.text(line);
            out.end_block();
        }
        return out.blocks;
    }
    let mut rest = source;
    while let Some(open) = rest.find('<') {
        out.text(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(comment) = after.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        // A bare "<" (as in "3 < 4") is text, not a tag.
        if !after.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            out.text("<");
            rest = after;
            continue;
        }
        let Some(close) = tag_end(after) else {
            rest = "";
            break;
        };
        let tag = &after[..close];
        rest = &after[close + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match name.as_str() {
            // What is inside these is not for reading.
            "script" | "style" | "template" | "iframe" | "object" | "svg" | "math" | "noscript"
                if !closing && !tag.ends_with('/') =>
            {
                // Compared in place: a copy in lower case for each such tag takes hours
                // on notes full of them.
                let end = rest.match_indices("</").map(|(at, _)| at).find(|at| {
                    let found = rest.as_bytes().get(at + 2..at + 2 + name.len());
                    found.is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()))
                });
                rest = end.map_or("", |at| {
                    let tail = &rest[at..];
                    tail.find('>').map_or("", |gt| &tail[gt + 1..])
                });
            }
            "a" => {
                out.href =
                    (!closing).then(|| html_attribute(tag, "href")).flatten().and_then(|href| address(&href));
            }
            "p" | "div" | "br" | "ul" | "ol" | "blockquote" | "tr" | "hr" => out.end_block(),
            "li" => {
                out.end_block();
                out.kind = (!closing).then_some(BlockKind::Item);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                out.end_block();
                out.kind = (!closing).then_some(BlockKind::Heading);
            }
            _ => {}
        }
    }
    out.text(rest);
    out.end_block();
    out.blocks
}

/// A podcast named in an OPML list.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub title: String,
    pub feed: String,
}

/// The feeds in an OPML list, at most [`MAX_OPML_FEEDS`] and each once.
pub fn parse_opml(text: &str) -> Result<Vec<Outline>, MediaError> {
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;
    let mut found: Vec<Outline> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut is_opml = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                let name = tag.name().as_ref().to_ascii_lowercase();
                is_opml |= name == "opml";
                if name != "outline" {
                    continue;
                }
                let get = |wanted: &str| {
                    let attribute =
                        tag.attributes().flatten().find(|a| a.key.as_ref().eq_ignore_ascii_case(wanted))?;
                    Some(decode_entities(&attribute.value))
                };
                let Some(feed) = get("xmlUrl").and_then(|v| address(&v)) else { continue };
                if found.len() < MAX_OPML_FEEDS && seen.insert(feed.clone()) {
                    let title = get("title").or_else(|| get("text")).unwrap_or_default();
                    found.push(Outline { title: short(&title, 300), feed });
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) if is_opml => break,
            Err(_) => return Err(bad("this is not an OPML file")),
        }
    }
    if !is_opml {
        return Err(bad("this is not an OPML file"));
    }
    Ok(found)
}

/// An OPML list of the given podcasts.
pub fn write_opml<'a>(feeds: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head>\n    \
         <title>Shelfphonic podcasts</title>\n  </head>\n  <body>\n",
    );
    for (title, feed) in feeds {
        let title = short(title, 300);
        let title = quick_xml::escape::escape(title.as_str());
        let feed = quick_xml::escape::escape(feed);
        out.push_str(&format!(
            "    <outline type=\"rss\" text=\"{title}\" title=\"{title}\" xmlUrl=\"{feed}\"/>\n"
        ));
    }
    out.push_str("  </body>\n</opml>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(blocks: &[Block]) -> Vec<String> {
        blocks.iter().map(|b| b.runs.iter().map(|r| r.text.as_str()).collect()).collect()
    }

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0" xmlns:itunes="i" xmlns:content="c"><channel>
        <title>Night &amp; Day</title><itunes:author>Ann</itunes:author>
        <link>https://example.com/</link>
        <description><![CDATA[<p>About <a href="https://example.com/a?x=1&amp;y=2">us</a>.</p>]]></description>
        <image><url>https://example.com/rss.png</url><title>ignored</title></image>
        <itunes:image href="https://example.com/itunes.png"/>
        <item><title>Older</title><guid>one</guid><pubDate>Mon, 02 Jun 2025 10:00:00 GMT</pubDate>
          <enclosure url="https://example.com/1.mp3" type="audio/mpeg" length="100"/>
          <itunes:duration>1:02:03</itunes:duration></item>
        <item><title>Newer</title><pubDate>Tue, 3 Jun 2025 12:00:00 +0200</pubDate>
          <enclosure url="https://example.com/v.mp4" type="video/mp4"/>
          <enclosure url="https://example.com/2.m4a?t=1" type=""/>
          <description>Short</description>
          <content:encoded><![CDATA[<ul><li>First</li><li>Second</li></ul>]]></content:encoded></item>
        <item><title>No audio</title></item>
        <item><title>A file</title><enclosure url="file:///etc/passwd" type="audio/mpeg"/></item>
        </channel></rss>"#;

    #[test]
    fn a_greedy_feed_is_cut_short() {
        let link = format!("<a href=\"https://example.com/{}\">", "x".repeat(4000));
        let body = format!("{link}{}{}", "a<br>".repeat(300), "<svg></svg>".repeat(5_000));
        let blocks = notes(&body);
        let held: usize =
            blocks.iter().flat_map(|b| &b.runs).map(|r| r.href.as_ref().map_or(0, String::len)).sum();
        assert!(held <= MAX_LINK_BYTES, "{held}");
        let mut field = String::new();
        push(&mut field, &"é".repeat(MAX_FIELD));
        push(&mut field, "more");
        assert!(field.len() <= MAX_FIELD);
    }

    #[test]
    fn takes_video_only_where_there_is_no_audio() {
        let item = |enclosures: &str| {
            let feed = format!(
                "<rss><channel><title>Show</title><item><title>One</title>{enclosures}</item></channel></rss>"
            );
            let feed = parse(feed.as_bytes()).unwrap();
            feed.episodes.first().map(|e| (e.audio.rsplit('/').next().unwrap().to_owned(), e.audio_type))
        };
        let tag = |name: &str, kind: &str| {
            format!("<enclosure url=\"https://example.com/{name}\" type=\"{kind}\"/>")
        };
        let video = tag("v.mp4", "video/mp4");
        assert_eq!(item(&video), Some(("v.mp4".into(), "video/mp4")));
        assert_eq!(item(&tag("v.m4v", "")), Some(("v.m4v".into(), "video/mp4")));
        assert_eq!(item(&tag("v.webm", "video/webm")), Some(("v.webm".into(), "video/webm")));
        let both = video.clone() + &tag("a.mp3", "audio/mpeg") + &tag("b.mp3", "audio/mpeg");
        assert_eq!(item(&both), Some(("a.mp3".into(), "audio/mpeg")));
        assert_eq!(item(&tag("a.mp4", "audio/x-mp4")), Some(("a.mp4".into(), "audio/mp4")));
        assert_eq!(item(&tag("v.mov", "video/quicktime")), None);
        assert_eq!(item(&tag("v.mp4", "video/quicktime")), None);
    }

    #[test]
    fn reads_a_feed() {
        let feed = parse(FEED.as_bytes()).unwrap();
        assert_eq!((feed.title.as_str(), feed.author.as_str()), ("Night & Day", "Ann"));
        assert_eq!(feed.image.as_deref(), Some("https://example.com/itunes.png"));
        assert_eq!(feed.description[0].runs[1].href.as_deref(), Some("https://example.com/a?x=1&y=2"));
        let [newer, older] = &feed.episodes[..] else { panic!("{:#?}", feed.episodes) };
        assert_eq!(newer.title, "Newer");
        assert_eq!(newer.guid, "https://example.com/2.m4a?t=1");
        assert_eq!(newer.audio_type, "audio/mp4");
        assert_eq!(newer.published, 1_748_944_800_000);
        assert_eq!(said(&newer.notes), ["First", "Second"]);
        assert_eq!(newer.notes[0].kind, BlockKind::Item);
        assert_eq!((older.duration_ms, older.size), (Some(3_723_000), Some(100)));
        assert_eq!(older.published, 1_748_858_400_000);
    }

    #[test]
    fn entities_of_its_own_are_never_expanded() {
        let hostile = r#"<?xml version="1.0"?>
            <!DOCTYPE rss [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;"><!ENTITY f SYSTEM "file:///etc/passwd">]>
            <rss><channel><title>x &b; &f;</title></channel></rss>"#;
        let feed = parse(hostile.as_bytes()).unwrap();
        assert_eq!(feed.title, "x &b; &f;");
    }

    #[test]
    fn refuses_what_is_no_feed_and_survives_damage() {
        assert!(parse(b"<html><head><title>Hello</title></head></html>").is_err());
        assert!(parse(b"not xml at all").is_err());
        assert!(parse(("<rss>".to_owned() + &"<a>".repeat(100)).as_bytes()).is_err());
        let cut = &FEED[..FEED.find("<item><title>Newer").unwrap() + 30];
        assert_eq!(parse(cut.as_bytes()).unwrap().episodes.len(), 1);
    }

    #[test]
    fn show_notes_keep_text_and_web_links_only() {
        let hostile = "<p onclick=\"x()\">Hi<script>alert('<p>')</script> <img src=x onerror=y>there &lt;b&gt;</p>\
            <a href=\"javascript:alert(1)\">bad</a> <a data-href=\"https://no.example\">no</a> \
            <a title=\"a>b\" href='https://yes.example/'>yes</a><style>p{}</style><!-- <p>gone</p> -->";
        let blocks = notes(hostile);
        assert_eq!(said(&blocks), ["Hi there <b>", "bad no yes"]);
        let links: Vec<_> = blocks.iter().flat_map(|b| &b.runs).filter_map(|r| r.href.as_deref()).collect();
        assert_eq!(links, ["https://yes.example/"]);
        assert_eq!(said(&notes("One\n\n3 < 4 &amp; 5")), ["One", "3 < 4 & 5"]);
        assert!(said(&notes(&"<p>word</p>".repeat(100_000))).len() <= MAX_BLOCKS);
        assert!(notes("<p <<<< a href=\"").len() <= 1);
        assert!(notes("<a href=>x</a>").iter().all(|b| b.runs.iter().all(|r| r.href.is_none())));
    }

    #[test]
    fn opml_round_trip() {
        let written = write_opml([("A \"quoted\" <show>", "https://example.com/f?a=1&b=2")]);
        let read = parse_opml(&written).unwrap();
        assert_eq!(read[0].title, "A \"quoted\" <show>");
        assert_eq!(read[0].feed, "https://example.com/f?a=1&b=2");
        let nested = r#"<opml><body><outline text="Folder"><outline text="One" xmlurl="http://a.example/f"/>
            <outline xmlUrl="http://a.example/f"/><outline xmlUrl="file:///x"/></outline></body></opml>"#;
        assert_eq!(parse_opml(nested).unwrap().len(), 1);
        assert!(parse_opml("<rss/>").is_err());
    }
}
