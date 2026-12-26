//! EPUB 3 Media Overlays: which stretch of which recording reads which element of a chapter.
//! The times come from the book itself; nothing is estimated. The overlays and the audio are
//! as hostile as the rest of the book. See docs/decisions/0048-read-along.md.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::archive::{self, Archive};
use crate::epub::{self, Package, attribute, find_opf, percent_decode, resolve};
use crate::{MediaError, reading};

/// More sentences than a chapter has. What comes after is ignored.
const MAX_CLIPS: usize = 10_000;
/// The longest element id that is believed, in bytes.
const MAX_ANCHOR: usize = 1_000;
/// Longer than any recording: 100 hours.
const MAX_MS: u64 = 100 * 60 * 60 * 1000;
/// A recording stored as it is is sent from the book's file in pieces, never held whole.
const MAX_STORED: u64 = 1024 * 1024 * 1024;
/// A compressed one has to be unpacked up to the part asked for, each time.
const MAX_PACKED: u64 = 128 * 1024 * 1024;
const PIECE: usize = 64 * 1024;

/// One element of a chapter and the audio that reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    /// The element inside the chapter, or none if the overlay names the whole chapter.
    pub anchor: Option<String>,
    /// The recording's name inside the book.
    pub audio: String,
    pub start_ms: u64,
    /// None: to the end of the recording.
    pub end_ms: Option<u64>,
}

/// A recording inside a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recording {
    pub content_type: &'static str,
    pub size: u64,
    /// Where it lies in the book's file, if it is stored as it is.
    pub offset: Option<u64>,
}

/// The kinds of audio a book may name. Told by the name: the answer forbids sniffing.
fn audio_type(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "mp3" => Some("audio/mpeg"),
        "mp4" | "m4a" | "m4b" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        _ => None,
    }
}

/// A link that stays inside the book. Addresses with a scheme or a host are refused.
fn inside(from: &str, href: &str) -> Option<String> {
    let first = href.split(['/', '?', '#']).next().unwrap_or_default();
    if first.contains(':') || href.starts_with("//") || href.contains('\\') {
        return None;
    }
    resolve(from, href)
}

/// A SMIL clock value: `h:mm:ss.f`, `mm:ss.f`, or a number with `h`, `min`, `s` or `ms`.
fn clock(raw: &str) -> Option<u64> {
    fn number(part: &str) -> Option<f64> {
        let plain =
            !part.is_empty() && part.len() <= 20 && part.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        plain.then(|| part.parse::<f64>().ok()).flatten()
    }
    let raw = raw.trim().strip_prefix("npt=").unwrap_or(raw.trim());
    let seconds = if raw.contains(':') {
        let parts: Vec<&str> = raw.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        parts.iter().try_fold(0.0, |sum, part| Some(sum * 60.0 + number(part)?))?
    } else if let Some(value) = raw.strip_suffix("ms") {
        number(value)? / 1000.0
    } else if let Some(value) = raw.strip_suffix("min") {
        number(value)? * 60.0
    } else if let Some(value) = raw.strip_suffix('h') {
        number(value)? * 3600.0
    } else {
        number(raw.strip_suffix('s').unwrap_or(raw))?
    };
    let ms = (seconds * 1000.0).round();
    // In range, so the conversion keeps the value.
    (ms >= 0.0 && ms <= MAX_MS as f64).then_some(ms as u64)
}

#[derive(Default)]
struct Par {
    text: Option<String>,
    audio: Option<(String, Option<String>, Option<String>)>,
}

/// The clips of one overlay that read `chapter`, in the order they are read.
fn clips(xml: &[u8], overlay: &str, chapter: &str) -> Result<Vec<Clip>, MediaError> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut found = Vec::new();
    let mut par: Option<Par> = None;
    loop {
        match reader.read_event_into(&mut buffer).map_err(|e| MediaError::Corrupt(e.to_string()))? {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                "par" => par = Some(Par::default()),
                "text" => {
                    if let Some(par) = &mut par {
                        par.text = attribute(&tag, "src");
                    }
                }
                "audio" => {
                    if let Some(par) = &mut par {
                        par.audio = attribute(&tag, "src")
                            .map(|src| (src, attribute(&tag, "clipBegin"), attribute(&tag, "clipEnd")));
                    }
                }
                _ => {}
            },
            Event::End(tag) if tag.local_name().as_ref() == "par" => {
                found.extend(par.take().and_then(|par| clip(par, overlay, chapter)));
                if found.len() >= MAX_CLIPS {
                    return Ok(found);
                }
            }
            Event::Eof => return Ok(found),
            _ => {}
        }
        buffer.clear();
    }
}

/// A clip, if the pair is whole, stays inside the book and reads this chapter. One with a
/// time that can't be made out is dropped rather than guessed.
fn clip(par: Par, overlay: &str, chapter: &str) -> Option<Clip> {
    let text = par.text?;
    if inside(overlay, &text)? != chapter {
        return None;
    }
    let anchor = match text.split_once('#') {
        Some((_, anchor)) if !anchor.is_empty() => {
            Some(percent_decode(anchor)).filter(|a| a.len() <= MAX_ANCHOR)
        }
        _ => None,
    };
    let (source, begin, end) = par.audio?;
    let audio = inside(overlay, &source)?;
    audio_type(&audio)?;
    let start_ms = match begin {
        Some(begin) => clock(&begin)?,
        None => 0,
    };
    let end_ms = match end {
        Some(end) => Some(clock(&end).filter(|&end| end > start_ms)?),
        None => None,
    };
    Some(Clip { anchor, audio, start_ms, end_ms })
}

fn package(archive: &mut Archive) -> Result<(String, Package), MediaError> {
    let container = archive::entry(archive, "META-INF/container.xml", epub::MAX_XML)?;
    let opf_path = find_opf(&container)?;
    let package = Package::parse(&archive::entry(archive, &opf_path, epub::MAX_XML)?)?;
    Ok((opf_path, package))
}

/// Blocking. The clips that read the chapter of this name, or None if the book has no overlay
/// for it. Clips whose recording is not in the book are left out.
pub fn narration(path: &Path, chapter: &str) -> Result<Option<Vec<Clip>>, MediaError> {
    let mut archive = archive::open(path)?;
    reading::refuse_protected(&mut archive)?;
    let (opf_path, package) = package(&mut archive)?;
    let overlay = package
        .manifest
        .iter()
        .find(|item| resolve(&opf_path, &item.href).is_some_and(|name| name == chapter))
        .and_then(|item| package.overlay_of(item))
        .and_then(|item| resolve(&opf_path, &item.href));
    let Some(overlay) = overlay.filter(|name| archive.index_for_name(name).is_some()) else {
        return Ok(None);
    };
    let xml = archive::entry(&mut archive, &overlay, epub::MAX_XML)?;
    let mut clips = clips(&xml, &overlay, chapter)?;
    let names: HashSet<&str> = clips.iter().map(|c| c.audio.as_str()).collect();
    let missing: HashSet<String> =
        names.into_iter().filter(|n| archive.index_for_name(n).is_none()).map(str::to_owned).collect();
    clips.retain(|c| !missing.contains(&c.audio));
    Ok(Some(clips))
}

/// Blocking. What is known about a recording, or None if the book has no audio of that name.
pub fn recording(path: &Path, name: &str) -> Result<Option<Recording>, MediaError> {
    let Some(content_type) = audio_type(name) else { return Ok(None) };
    let mut archive = archive::open(path)?;
    reading::refuse_protected(&mut archive)?;
    if archive.index_for_name(name).is_none() {
        return Ok(None);
    }
    let file = archive.by_name(name).map_err(|e| MediaError::Corrupt(e.to_string()))?;
    let stored = file.compression() == zip::CompressionMethod::Stored;
    let size = file.size();
    let offset = stored.then(|| file.data_start()).flatten();
    drop(file);
    let limit = if offset.is_some() { MAX_STORED } else { MAX_PACKED };
    // A stored entry's two sizes agree, or what would be sent is not what the archive says.
    let true_size = match offset {
        Some(offset) => std::fs::metadata(path)?.len().checked_sub(offset).is_some_and(|left| size <= left),
        None => true,
    };
    if size > limit || !true_size {
        return Err(MediaError::Corrupt(format!("{name} is too large")));
    }
    Ok(Some(Recording { content_type, size, offset }))
}

/// Blocking. Unpacks the bytes from `start` up to `end` of a compressed recording that
/// [`recording`] has accepted, and hands them on a piece at a time until `take` says stop.
pub fn unpack(
    path: &Path,
    name: &str,
    start: u64,
    end: u64,
    mut take: impl FnMut(&[u8]) -> bool,
) -> Result<(), MediaError> {
    let mut archive = archive::open(path)?;
    let mut file = archive.by_name(name).map_err(|e| MediaError::Corrupt(e.to_string()))?;
    std::io::copy(&mut (&mut file).take(start), &mut std::io::sink())?;
    let mut left = end.saturating_sub(start).min(MAX_PACKED);
    let mut piece = vec![0; PIECE];
    while left > 0 {
        let wanted = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
        let got = file.read(&mut piece[..wanted])?;
        if got == 0 {
            return Err(MediaError::Corrupt(format!("{name} is shorter than it claims")));
        }
        if !take(&piece[..got]) {
            break;
        }
        left -= got as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    const CONTAINER: &str =
        r#"<container><rootfiles><rootfile full-path="O/book.opf"/></rootfiles></container>"#;
    const OPF: &str = r#"<package><metadata/><manifest>
        <item id="a" href="text/a.xhtml" media-type="application/xhtml+xml" media-overlay="am"/>
        <item id="b" href="text/b.xhtml" media-type="application/xhtml+xml"/>
        <item id="am" href="smil/a.smil" media-type="application/smil+xml"/>
      </manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;

    fn epub(files: &[(&str, &[u8], CompressionMethod)]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, data, method) in files {
            zip.start_file(*name, SimpleFileOptions::default().compression_method(*method)).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    fn book(smil: &str, audio: CompressionMethod) -> tempfile::NamedTempFile {
        let plain = CompressionMethod::Deflated;
        epub(&[
            ("META-INF/container.xml", CONTAINER.as_bytes(), plain),
            ("O/book.opf", OPF.as_bytes(), plain),
            ("O/text/a.xhtml", b"<html/>", plain),
            ("O/text/b.xhtml", b"<html/>", plain),
            ("O/smil/a.smil", smil.as_bytes(), plain),
            ("O/audio/a one.mp3", b"0123456789", audio),
        ])
    }

    fn par(text: &str, audio: &str) -> String {
        format!(r#"<par><text src="{text}"/><audio {audio}/></par>"#)
    }

    #[test]
    fn clock_values() {
        for (raw, ms) in [
            ("0:00:01.5", 1_500),
            ("1:02:03", 3_723_000),
            ("02:03.25", 123_250),
            ("12.5s", 12_500),
            ("12", 12_000),
            ("250ms", 250),
            ("1.5min", 90_000),
            ("0.5h", 1_800_000),
            (" npt=3s ", 3_000),
        ] {
            assert_eq!(clock(raw), Some(ms), "{raw}");
        }
        for raw in ["", "-1s", "1:2:3:4", "s", "NaN", "inf", "1e9", "999999h", "1..2", "::", "+4"] {
            assert_eq!(clock(raw), None, "{raw}");
        }
    }

    #[test]
    fn clips_of_a_chapter_in_order() {
        let audio = "../audio/a%20one.mp3";
        let smil = format!(
            r#"<smil xmlns="http://www.w3.org/ns/SMIL"><body><seq>{}<seq>{}</seq>{}</seq></body></smil>"#,
            par("../text/a.xhtml#s1", &format!(r#"src="{audio}" clipBegin="0s" clipEnd="2s""#)),
            par("../text/a.xhtml#s%202", &format!(r#"src="{audio}" clipBegin="0:00:02""#)),
            par("../text/a.xhtml", &format!(r#"src="{audio}""#)),
        );
        let file = book(&smil, CompressionMethod::Stored);
        let clips = narration(file.path(), "O/text/a.xhtml").unwrap().unwrap();
        let name = "O/audio/a one.mp3".to_owned();
        let expected = |anchor: Option<&str>, start_ms, end_ms| Clip {
            anchor: anchor.map(str::to_owned),
            audio: name.clone(),
            start_ms,
            end_ms,
        };
        assert_eq!(
            clips,
            [
                expected(Some("s1"), 0, Some(2_000)),
                expected(Some("s 2"), 2_000, None),
                expected(None, 0, None)
            ]
        );
        assert_eq!(narration(file.path(), "O/text/b.xhtml").unwrap(), None);
        assert_eq!(narration(file.path(), "O/nothing.xhtml").unwrap(), None);
    }

    #[test]
    fn clips_that_leave_the_book_or_make_no_sense_are_dropped() {
        let good = r#"src="../audio/a%20one.mp3""#;
        let pairs = [
            par("../text/a.xhtml#ok", good),
            par("../text/b.xhtml#other-chapter", good),
            par("../text/a.xhtml#away", r#"src="http://tracker.invalid/a.mp3""#),
            par("../text/a.xhtml#host", r#"src="//tracker.invalid/a.mp3""#),
            par("../text/a.xhtml#out", r#"src="../../../etc/passwd.mp3""#),
            par("../text/a.xhtml#encoded", r#"src="%2e%2e/%2e%2e/%2e%2e/x.mp3""#),
            par("../text/a.xhtml#back", r#"src="..\..\x.mp3""#),
            par("../text/a.xhtml#kind", r#"src="../text/b.xhtml""#),
            par("../text/a.xhtml#gone", r#"src="../audio/gone.mp3""#),
            par("../text/a.xhtml#backwards", &format!(r#"{good} clipBegin="3s" clipEnd="2s""#)),
            par("../text/a.xhtml#garbled", &format!(r#"{good} clipBegin="soon""#)),
            "<par><text src=\"../text/a.xhtml#silent\"/></par>".to_owned(),
        ];
        let file = book(&format!("<smil><body>{}</body></smil>", pairs.concat()), CompressionMethod::Stored);
        let clips = narration(file.path(), "O/text/a.xhtml").unwrap().unwrap();
        assert_eq!(clips.iter().map(|c| c.anchor.as_deref()).collect::<Vec<_>>(), [Some("ok")]);
    }

    #[test]
    fn a_crowded_overlay_is_cut_short() {
        let pairs = par("../text/a.xhtml#s", r#"src="../audio/a%20one.mp3""#).repeat(MAX_CLIPS + 5);
        let file = book(&format!("<smil>{pairs}</smil>"), CompressionMethod::Stored);
        let clips = narration(file.path(), "O/text/a.xhtml").unwrap().unwrap();
        assert_eq!(clips.len(), MAX_CLIPS);
    }

    #[test]
    fn recordings_are_found_stored_or_packed() {
        let stored = book("<smil/>", CompressionMethod::Stored);
        let found = recording(stored.path(), "O/audio/a one.mp3").unwrap().unwrap();
        assert_eq!((found.content_type, found.size), ("audio/mpeg", 10));
        let offset = usize::try_from(found.offset.unwrap()).unwrap();
        assert_eq!(&std::fs::read(stored.path()).unwrap()[offset..offset + 10], b"0123456789");

        let packed = book("<smil/>", CompressionMethod::Deflated);
        let found = recording(packed.path(), "O/audio/a one.mp3").unwrap().unwrap();
        assert_eq!((found.offset, found.size), (None, 10));
        let part = |start, end| {
            let mut out = Vec::new();
            unpack(packed.path(), "O/audio/a one.mp3", start, end, |piece| {
                out.extend_from_slice(piece);
                true
            })
            .map(|()| out)
        };
        assert_eq!(part(3, 7).unwrap(), b"3456");
        assert!(part(8, 20).is_err());

        assert_eq!(recording(packed.path(), "O/text/a.xhtml").unwrap(), None);
        assert_eq!(recording(packed.path(), "O/audio/none.mp3").unwrap(), None);
    }
}
