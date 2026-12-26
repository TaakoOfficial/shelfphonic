//! Tells whether bytes a person uploaded are a font, before they are kept and handed to a
//! browser. The container and the tables a font can't do without are read; glyphs are not.
//! The browser checks those itself before drawing with them.
//!
//! TrueType, OpenType, WOFF and WOFF2 are understood.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Read;

use brotli_decompressor::Decompressor;
use flate2::read::ZlibDecoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontKind {
    TrueType,
    OpenType,
    Woff,
    Woff2,
}

impl FontKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::TrueType => "ttf",
            Self::OpenType => "otf",
            Self::Woff => "woff",
            Self::Woff2 => "woff2",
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

/// The tags WOFF2 writes as a number, in the order of its specification.
const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf",
    b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT",
    b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH", b"CBDT",
    b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar",
    b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd",
    b"prop", b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

/// A number written seven bits to a byte, the last one with its high bit clear.
fn base128(bytes: &[u8], at: &mut usize) -> Option<usize> {
    let mut value = 0_u32;
    for n in 0..5 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        // A leading zero is forbidden.
        if n == 0 && byte == 0x80 {
            return None;
        }
        value = value.checked_mul(128)?.checked_add(u32::from(byte & 0x7f))?;
        if byte & 0x80 == 0 {
            return usize::try_from(value).ok();
        }
    }
    None
}

/// All the tables of a WOFF2 are one Brotli stream, one after another. Some may be rearranged to
/// compress better, so their contents are only looked at where the check needs them.
fn woff2(bytes: &[u8]) -> Option<Tables<'_>> {
    if usize::try_from(u32_at(bytes, 8)?).ok()? != bytes.len() {
        return None;
    }
    let count = usize::from(u16_at(bytes, 12)?);
    if count == 0 || count > MAX_TABLES {
        return None;
    }
    let compressed = u32_at(bytes, 20)?;
    let mut at = 48;
    let (mut unpacked, mut claimed) = (0_usize, 0_usize);
    let mut listed: Vec<([u8; 4], usize, bool)> = Vec::new();
    for _ in 0..count {
        let flags = *bytes.get(at)?;
        at += 1;
        let tag: [u8; 4] = match usize::from(flags & 0x3f) {
            63 => {
                let tag = bytes.get(at..at + 4)?.try_into().ok()?;
                at += 4;
                tag
            }
            known => **KNOWN_TAGS.get(known)?,
        };
        // For `glyf` and `loca`, 0 means rearranged and 3 as they were; for `hmtx`, 1 and 0.
        let rearranged = match (&tag, flags >> 6) {
            (b"glyf" | b"loca", 0) => true,
            (b"glyf" | b"loca", 3) => false,
            (b"glyf" | b"loca", _) => return None,
            (b"hmtx", 1) => true,
            (_, 0) => false,
            _ => return None,
        };
        let original = base128(bytes, &mut at)?;
        let length = if rearranged { base128(bytes, &mut at)? } else { original };
        // A rearranged `loca` is rebuilt from `glyf` and holds nothing.
        if rearranged && &tag == b"loca" && length != 0 {
            return None;
        }
        claimed = claimed.checked_add(original)?;
        unpacked = unpacked.checked_add(length)?;
        if claimed > MAX_UNPACKED || unpacked > MAX_UNPACKED {
            return None;
        }
        listed.push((tag, length, rearranged));
    }
    let rearranged = |wanted: &[u8; 4]| listed.iter().find(|t| &t.0 == wanted).map(|t| t.2);
    if rearranged(b"glyf") != rearranged(b"loca") {
        return None;
    }

    let packed = part(bytes, u32::try_from(at).ok()?, compressed)?;
    let mut all = Vec::new();
    let limit = u64::try_from(unpacked).ok()? + 1;
    Decompressor::new(packed, 4096).take(limit).read_to_end(&mut all).ok()?;
    if all.len() != unpacked {
        return None;
    }
    let mut tables = Tables::new();
    let mut from = 0;
    for (tag, length, rearranged) in listed {
        let table = if rearranged && &tag == b"loca" {
            // There, though empty here.
            vec![0]
        } else {
            all.get(from..from + length)?.to_vec()
        };
        from += length;
        if tables.insert(tag, Cow::Owned(table)).is_some() {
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
    let (kind, tables) = if bytes.starts_with(b"wOF2") {
        flavor(bytes, 4)?;
        (FontKind::Woff2, woff2(bytes)?)
    } else if bytes.starts_with(b"wOFF") {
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

    /// A WOFF2 of these tables. `glyf` and `loca` are marked as rearranged if asked, which
    /// here means only that the directory says so: nothing looks inside them.
    fn packed2(tables: &[([u8; 4], Vec<u8>)], rearranged: bool) -> Vec<u8> {
        fn number(value: usize, out: &mut Vec<u8>) {
            let digits = (1..5).rev().filter(|n| value >> (7 * n) != 0);
            out.extend(digits.map(|n| 0x80 | (value >> (7 * n)) as u8 & 0x7f));
            out.push(value as u8 & 0x7f);
        }
        let mut directory = Vec::new();
        let mut all = Vec::new();
        for (tag, data) in tables {
            let known = KNOWN_TAGS.iter().position(|t| *t == tag);
            let glyphs = matches!(tag, b"glyf" | b"loca");
            let version: u8 = if glyphs && !rearranged { 3 } else { 0 };
            directory.push(version << 6 | known.map_or(63, |n| n as u8));
            if known.is_none() {
                directory.extend(tag);
            }
            number(data.len(), &mut directory);
            if glyphs && rearranged {
                let length = if tag == b"loca" { 0 } else { data.len() };
                number(length, &mut directory);
                all.extend(&data[..length]);
            } else {
                all.extend(data);
            }
        }
        let mut stream = Vec::new();
        brotli::CompressorWriter::new(&mut stream, 4096, 9, 22).write_all(&all).unwrap();
        let mut out = b"wOF2".to_vec();
        out.extend(0x0001_0000u32.to_be_bytes());
        out.extend(((48 + directory.len() + stream.len()) as u32).to_be_bytes());
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        out.extend((stream.len() as u32).to_be_bytes());
        out.resize(48, 0);
        out.extend(directory);
        out.extend(stream);
        out
    }

    #[test]
    fn woff2_is_recognised_whole_and_refused_otherwise() {
        for rearranged in [false, true] {
            let good = packed2(&tables(), rearranged);
            assert_eq!(check(&good), Some(FontKind::Woff2), "{rearranged}");
            for length in 0..good.len() {
                let mut cut = good[..length].to_vec();
                // Also with the length it claims put right, so the rest is looked at.
                assert_eq!(check(&cut), None, "{length}");
                if length >= 12 {
                    cut[8..12].copy_from_slice(&(length as u32).to_be_bytes());
                    assert_eq!(check(&cut), None, "{length}");
                }
            }
            for at in 0..good.len() {
                let mut broken = good.clone();
                broken[at] ^= 0xff;
                let _ = check(&broken);
            }
            for i in 0..tables().len() {
                let mut fewer = tables();
                fewer.remove(i);
                assert_eq!(check(&packed2(&fewer, rearranged)), None, "without table {i}");
            }
        }
        // A tag written out in full.
        let mut more = tables();
        more.push((*b"XTRA", vec![1; 300]));
        assert_eq!(check(&packed2(&more, false)), Some(FontKind::Woff2));
    }

    #[test]
    fn a_woff2_bomb_is_refused() {
        // Far more in the stream than the directory says.
        let mut small = tables();
        small[1].1 = vec![0; 4];
        let good = packed2(&small, false);
        let mut bomb = Vec::new();
        brotli::CompressorWriter::new(&mut bomb, 4096, 9, 22).write_all(&vec![0; 64 << 20]).unwrap();
        let directory_end = good.len() - u32_at(&good, 20).unwrap() as usize;
        let mut lying = good[..directory_end].to_vec();
        lying.extend(&bomb);
        lying[20..24].copy_from_slice(&(bomb.len() as u32).to_be_bytes());
        let length = lying.len() as u32;
        lying[8..12].copy_from_slice(&length.to_be_bytes());
        assert_eq!(check(&lying), None);
        // More than is ever unpacked, said openly.
        let mut huge = tables();
        huge.push((*b"XTRA", vec![0; MAX_UNPACKED + 1]));
        assert_eq!(check(&packed2(&huge, false)), None);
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
            b"wOF2 and then anything at all",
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
