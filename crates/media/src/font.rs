//! Tells whether bytes a person uploaded are a font, before they are kept and handed to a
//! browser. The container and the tables a font can't do without are read; glyphs are not.
//! The browser checks those itself before drawing with them.
//!
//! TrueType, OpenType and WOFF are understood. WOFF2 is not: checking one takes a Brotli
//! decoder.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Read;

use flate2::read::ZlibDecoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontKind {
    TrueType,
    OpenType,
    Woff,
}

impl FontKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::TrueType => "ttf",
            Self::OpenType => "otf",
            Self::Woff => "woff",
        }
    }
}

const MAX_TABLES: usize = 100;
/// The most that the tables of a compressed font may unpack to.
const MAX_UNPACKED: usize = 32 * 1024 * 1024;

type Tables<'a> = BTreeMap<[u8; 4], Cow<'a, [u8]>>;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn part(bytes: &[u8], offset: u32, length: u32) -> Option<&[u8]> {
    let from = usize::try_from(offset).ok()?;
    bytes.get(from..from.checked_add(usize::try_from(length).ok()?)?)
}

/// The outline of a font with `flavor` in front of it.
fn flavor(bytes: &[u8], at: usize) -> Option<FontKind> {
    match u32_at(bytes, at)? {
        0x0001_0000 | 0x7472_7565 => Some(FontKind::TrueType), // "true"
        0x4F54_544F => Some(FontKind::OpenType),               // "OTTO"
        _ => None,
    }
}

fn sfnt(bytes: &[u8]) -> Option<Tables<'_>> {
    let count = usize::from(u16_at(bytes, 4)?);
    if count == 0 || count > MAX_TABLES {
        return None;
    }
    let mut tables = Tables::new();
    for i in 0..count {
        let record = 12 + i * 16;
        let tag = bytes.get(record..record + 4)?.try_into().ok()?;
        let table = part(bytes, u32_at(bytes, record + 8)?, u32_at(bytes, record + 12)?)?;
        if tables.insert(tag, Cow::Borrowed(table)).is_some() {
            return None;
        }
    }
    // Bytes after the last table are left alone: some sellers put a mark there.
    Some(tables)
}

fn woff(bytes: &[u8]) -> Option<Tables<'_>> {
    if usize::try_from(u32_at(bytes, 8)?).ok()? != bytes.len() {
        return None;
    }
    let count = usize::from(u16_at(bytes, 12)?);
    if count == 0 || count > MAX_TABLES {
        return None;
    }
    let mut tables = Tables::new();
    let mut unpacked = 0usize;
    for i in 0..count {
        let record = 44 + i * 20;
        let tag = bytes.get(record..record + 4)?.try_into().ok()?;
        let packed = part(bytes, u32_at(bytes, record + 4)?, u32_at(bytes, record + 8)?)?;
        let length = usize::try_from(u32_at(bytes, record + 12)?).ok()?;
        unpacked = unpacked.checked_add(length)?;
        if unpacked > MAX_UNPACKED || packed.len() > length {
            return None;
        }
        let table = if packed.len() == length {
            Cow::Borrowed(packed)
        } else {
            let mut out = Vec::new();
            let limit = u64::try_from(length).ok()? + 1;
            ZlibDecoder::new(packed).take(limit).read_to_end(&mut out).ok()?;
            if out.len() != length {
                return None;
            }
            Cow::Owned(out)
        };
        if tables.insert(tag, table).is_some() {
            return None;
        }
    }
    Some(tables)
}

/// Whether the tables are those of a font that can draw text.
fn complete(tables: &Tables<'_>) -> bool {
    let has = |tag: &[u8; 4]| tables.get(tag).is_some_and(|t| !t.is_empty());
    let head = tables.get(b"head").is_some_and(|t| t.len() >= 54 && u32_at(t, 12) == Some(0x5F0F_3CF5));
    let glyphs = tables.get(b"maxp").and_then(|t| u16_at(t, 4)).is_some_and(|n| n > 0);
    let metrics = tables.get(b"hhea").is_some_and(|t| t.len() >= 36) && has(b"hmtx");
    let characters = tables.get(b"cmap").and_then(|t| u16_at(t, 2)).is_some_and(|n| n > 0);
    let shapes = (has(b"glyf") && has(b"loca")) || [b"CFF ", b"CFF2", b"CBDT", b"sbix"].into_iter().any(has);
    head && glyphs && metrics && characters && shapes
}

/// What kind of font these bytes are, or `None` if they are not one.
pub fn check(bytes: &[u8]) -> Option<FontKind> {
    let (kind, tables) = if bytes.starts_with(b"wOFF") {
        flavor(bytes, 4)?;
        (FontKind::Woff, woff(bytes)?)
    } else {
        (flavor(bytes, 0)?, sfnt(bytes)?)
    };
    complete(&tables).then_some(kind)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;

    fn tables() -> Vec<([u8; 4], Vec<u8>)> {
        let mut head = vec![0; 54];
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        let mut maxp = vec![0; 6];
        maxp[5] = 1;
        let mut cmap = vec![0; 12];
        cmap[3] = 1;
        vec![
            (*b"cmap", cmap),
            (*b"glyf", vec![0; 4]),
            (*b"head", head),
            (*b"hhea", vec![0; 36]),
            (*b"hmtx", vec![0; 4]),
            (*b"loca", vec![0; 4]),
            (*b"maxp", maxp),
        ]
    }

    fn truetype(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = 0x0001_0000u32.to_be_bytes().to_vec();
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut at = 12 + tables.len() * 16;
        let mut body = Vec::new();
        for (tag, data) in tables {
            out.extend(tag);
            out.extend([0; 4]);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            let padded = data.len().next_multiple_of(4);
            body.extend(data);
            body.resize(body.len() + padded - data.len(), 0);
            at += padded;
        }
        out.extend(body);
        out
    }

    fn packed(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut records = Vec::new();
        let mut body = Vec::new();
        let start = 44 + tables.len() * 20;
        for (tag, data) in tables {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
            encoder.write_all(data).unwrap();
            let mut small = encoder.finish().unwrap();
            if small.len() >= data.len() {
                small = data.clone();
            }
            records.extend(tag);
            records.extend(((start + body.len()) as u32).to_be_bytes());
            records.extend((small.len() as u32).to_be_bytes());
            records.extend((data.len() as u32).to_be_bytes());
            records.extend([0; 4]);
            body.extend(small);
        }
        let mut out = b"wOFF".to_vec();
        out.extend(0x0001_0000u32.to_be_bytes());
        out.extend(((start + body.len()) as u32).to_be_bytes());
        out.extend((tables.len() as u16).to_be_bytes());
        out.resize(44, 0);
        out.extend(records);
        out.extend(body);
        out
    }

    #[test]
    fn fonts_are_recognised() {
        assert_eq!(check(&truetype(&tables())), Some(FontKind::TrueType));
        assert_eq!(check(&packed(&tables())), Some(FontKind::Woff));
        let mut open = truetype(&tables());
        open[..4].copy_from_slice(b"OTTO");
        assert_eq!(check(&open), Some(FontKind::OpenType));
    }

    #[test]
    fn other_things_are_not() {
        let good = truetype(&tables());
        for bytes in [
            &b""[..],
            b"<html><script>alert(1)</script></html>",
            b"wOF2 and then anything at all, which can't be checked",
            b"ttcf\0\x01\0\0\0\0\0\x01",
            b"\0\x01\0\0",
            b"\0\x01\0\0\xff\xff\0\0\0\0\0\0",
            &good[..good.len() - 8],
        ] {
            assert_eq!(check(bytes), None, "{:?}", String::from_utf8_lossy(bytes));
        }
        // A table said to be outside the file.
        let mut outside = good.clone();
        outside[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(check(&outside), None);
        // Each table a font can't do without.
        for i in 0..tables().len() {
            let mut fewer = tables();
            fewer.remove(i);
            assert_eq!(check(&truetype(&fewer)), None, "without table {i}");
            assert_eq!(check(&packed(&fewer)), None, "packed, without table {i}");
        }
    }

    #[test]
    fn a_packed_font_unpacks_to_what_it_says_and_no_more() {
        let mut big = tables();
        big[1].1 = vec![0; 100_000];
        let good = packed(&big);
        assert_eq!(check(&good), Some(FontKind::Woff));
        for claimed in [10u32, 99_999, 100_001, u32::MAX] {
            let mut lying = good.clone();
            let at = 44 + 20 + 12;
            lying[at..at + 4].copy_from_slice(&claimed.to_be_bytes());
            assert_eq!(check(&lying), None, "{claimed}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert_eq!(check(&longer), None);
    }
}
