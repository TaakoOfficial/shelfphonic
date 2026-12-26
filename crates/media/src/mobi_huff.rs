//! HUFF/CDIC, the compression of MOBI books that PalmDOC isn't. A text record is a run of
//! Huffman codes, each standing for a phrase in a dictionary. A phrase is either plain bytes or
//! is itself such a run, to be unpacked the same way.
//!
//! The tables come from the book, so nothing about them is trusted: phrases that lead back to
//! themselves, endless nesting, output that grows without end and work that does are all
//! refused. See docs/decisions/0028-mobi-reading.md.

use crate::MediaError;
use crate::mobi::{not_a_book, number};

/// The most records that hold the tables.
pub(crate) const MAX_RECORDS: u32 = 512;
const MAX_PHRASES: usize = 1 << 18;
/// The dictionary records together.
const MAX_DICTIONARY: usize = 16 * 1024 * 1024;
/// Phrases that had to be unpacked, together.
const MAX_EXPANDED: usize = 16 * 1024 * 1024;
/// How deep phrases may be made of phrases.
const MAX_DEPTH: usize = 32;
/// Codes decoded in one book. Text needs far fewer; this stops tables made to waste time.
const MAX_CODES: u64 = 1 << 26;

enum Phrase {
    /// Plain bytes: a dictionary record, and where in it.
    Plain {
        record: u16,
        start: u32,
        length: u16,
    },
    /// Codes not yet unpacked.
    Packed {
        record: u16,
        start: u32,
        length: u16,
    },
    /// Being unpacked: meeting one again means it is made of itself.
    Open,
    Unpacked(Vec<u8>),
}

pub(crate) struct Huffman {
    /// By the first eight bits of a code: its length, whether that is certain, and the
    /// largest code of that length.
    first: Vec<(u8, bool, u64)>,
    /// The smallest and largest code of each length, set against the top of 32 bits.
    smallest: [u64; 33],
    largest: [u64; 33],
    dictionaries: Vec<Vec<u8>>,
    phrases: Vec<Phrase>,
    expanded: usize,
    codes: u64,
}

fn corrupt() -> MediaError {
    not_a_book()
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

/// The largest code of a length, from the number the table holds.
fn ceiling(value: u32, length: usize) -> u64 {
    ((u64::from(value) + 1) << (32 - length)) - 1
}

/// The 32 bits from bit `at`, with zeros past the end.
fn peek(bytes: &[u8], at: usize) -> u64 {
    let from = at / 8;
    let mut window = 0_u64;
    for n in 0..5 {
        window = window << 8 | u64::from(bytes.get(from + n).copied().unwrap_or(0));
    }
    (window >> (8 - at % 8)) & u64::from(u32::MAX)
}

impl Huffman {
    /// `tables` is the HUFF record and `dictionaries` the CDIC records after it.
    pub(crate) fn new(tables: &[u8], dictionaries: Vec<Vec<u8>>) -> Result<Self, MediaError> {
        if !tables.starts_with(b"HUFF\0\0\0\x18") {
            return Err(corrupt());
        }
        let by_byte = number(tables, 8).ok_or_else(corrupt)? as usize;
        let by_length = number(tables, 12).ok_or_else(corrupt)? as usize;
        let at = |table: usize, n: usize| {
            table.checked_add(n * 4).and_then(|at| number(tables, at)).ok_or_else(corrupt)
        };
        let mut first = Vec::with_capacity(256);
        for byte in 0..256 {
            let value = at(by_byte, byte)?;
            let length = (value & 0x1f) as usize;
            if length == 0 {
                return Err(corrupt());
            }
            first.push((length as u8, value & 0x80 != 0, ceiling(value >> 8, length)));
        }
        let (mut smallest, mut largest) = ([0_u64; 33], [0_u64; 33]);
        for length in 1..=32 {
            smallest[length] = u64::from(at(by_length, (length - 1) * 2)?) << (32 - length);
            largest[length] = ceiling(at(by_length, (length - 1) * 2 + 1)?, length);
        }

        if dictionaries.iter().map(Vec::len).sum::<usize>() > MAX_DICTIONARY {
            return Err(corrupt());
        }
        let mut phrases = Vec::new();
        for (record, bytes) in dictionaries.iter().enumerate() {
            if !bytes.starts_with(b"CDIC\0\0\0\x10") {
                return Err(corrupt());
            }
            let total = number(bytes, 8).ok_or_else(corrupt)? as usize;
            let bits = number(bytes, 12).ok_or_else(corrupt)?;
            if total > MAX_PHRASES || bits > 16 {
                return Err(corrupt());
            }
            let here = total.saturating_sub(phrases.len()).min(1 << bits);
            let record = u16::try_from(record).map_err(|_| corrupt())?;
            for n in 0..here {
                let start = 16 + usize::from(short(bytes, 16 + n * 2).ok_or_else(corrupt)?);
                let head = short(bytes, start).ok_or_else(corrupt)?;
                let (length, start) = (head & 0x7fff, start + 2);
                if bytes.get(start..start + usize::from(length)).is_none() {
                    return Err(corrupt());
                }
                let start = u32::try_from(start).map_err(|_| corrupt())?;
                phrases.push(if head & 0x8000 != 0 {
                    Phrase::Plain { record, start, length }
                } else {
                    Phrase::Packed { record, start, length }
                });
            }
        }
        Ok(Self { first, smallest, largest, dictionaries, phrases, expanded: 0, codes: 0 })
    }

    /// Appends what one text record stands for, at most `most` bytes of it.
    pub(crate) fn unpack(&mut self, packed: &[u8], out: &mut Vec<u8>, most: usize) -> Result<(), MediaError> {
        let end = out.len().saturating_add(most);
        self.run(packed, out, end, 0)
    }

    fn run(&mut self, packed: &[u8], out: &mut Vec<u8>, end: usize, depth: usize) -> Result<(), MediaError> {
        let bits = packed.len() * 8;
        let mut at = 0;
        while at < bits {
            let code = peek(packed, at);
            let (length, certain, mut largest) = self.first[(code >> 24) as usize];
            let mut length = usize::from(length);
            if !certain {
                while length < 32 && code < self.smallest[length] {
                    length += 1;
                }
                largest = self.largest[length];
            }
            // What is left over is filling.
            if length > bits - at {
                break;
            }
            at += length;
            self.codes += 1;
            if self.codes > MAX_CODES {
                return Err(corrupt());
            }
            let index = largest.checked_sub(code).ok_or_else(corrupt)? >> (32 - length);
            let index = usize::try_from(index).map_err(|_| corrupt())?;
            self.phrase(index, out, end, depth)?;
        }
        Ok(())
    }

    fn phrase(
        &mut self,
        index: usize,
        out: &mut Vec<u8>,
        end: usize,
        depth: usize,
    ) -> Result<(), MediaError> {
        if let Phrase::Packed { record, start, length } = *self.phrases.get(index).ok_or_else(corrupt)? {
            if depth >= MAX_DEPTH {
                return Err(corrupt());
            }
            self.phrases[index] = Phrase::Open;
            let from = start as usize;
            let packed = self.dictionaries[usize::from(record)][from..from + usize::from(length)].to_vec();
            let mut unpacked = Vec::new();
            // A phrase is no longer than the record it is used in.
            self.run(&packed, &mut unpacked, super::mobi_pages::MAX_RECORD as usize, depth + 1)?;
            self.expanded += unpacked.len();
            if self.expanded > MAX_EXPANDED {
                return Err(corrupt());
            }
            self.phrases[index] = Phrase::Unpacked(unpacked);
        }
        let bytes = match &self.phrases[index] {
            Phrase::Plain { record, start, length } => {
                let from = *start as usize;
                &self.dictionaries[usize::from(*record)][from..from + usize::from(*length)]
            }
            Phrase::Unpacked(bytes) => bytes,
            Phrase::Open | Phrase::Packed { .. } => return Err(corrupt()),
        };
        if out.len() + bytes.len() > end {
            return Err(corrupt());
        }
        out.extend_from_slice(bytes);
        Ok(())
    }
}

/// Writes HUFF/CDIC, to have something to read. No tool that writes it is at hand.
#[cfg(test)]
pub(crate) mod writer {
    /// A dictionary phrase: its code's length, its bytes, and whether those are plain.
    pub(crate) struct Entry {
        pub length: usize,
        pub bytes: Vec<u8>,
        pub plain: bool,
    }

    pub(crate) struct Written {
        pub huff: Vec<u8>,
        pub cdic: Vec<Vec<u8>>,
        /// The code of each phrase, and its length.
        pub codes: Vec<(u32, usize)>,
    }

    /// Phrases must come shortest code first. Shorter codes get the higher values, as the
    /// format wants. Each dictionary record holds `1 << bits` phrases.
    pub(crate) fn write(entries: &[Entry], bits: u32) -> Written {
        let mut top = 1_u64 << 32;
        let mut codes = Vec::new();
        let mut smallest = [0_u64; 33];
        let mut largest = [0_u32; 33];
        let mut next = 0;
        for length in 1..=32 {
            let base = next;
            let first = (top >> (32 - length)).wrapping_sub(1);
            while next < entries.len() && entries[next].length == length {
                top -= 1 << (32 - length);
                codes.push(((top >> (32 - length)) as u32, length));
                next += 1;
            }
            smallest[length] = top >> (32 - length);
            if next > base {
                largest[length] = (first + base as u64) as u32;
            }
        }
        assert_eq!(next, entries.len(), "phrases in order of code length");
        // The rest of the values stand for one code longer than any used, so that every run of
        // bits is some code. The filling at the end of a record is then a code too long for it.
        let longest = entries.last().map_or(0, |e| e.length);
        smallest[longest + 1..].fill(0);

        let mut huff = b"HUFF\0\0\0\x18".to_vec();
        huff.extend(24_u32.to_be_bytes());
        huff.extend((24 + 1024_u32).to_be_bytes());
        huff.resize(24, 0);
        for byte in 0..256_u64 {
            // The shortest code that a code starting with this byte can have.
            let covering = codes.iter().find(|&&(code, length)| {
                let from = u64::from(code) << (32 - length);
                let to = from + (1 << (32 - length));
                from < (byte + 1) << 24 && to > byte << 24
            });
            let value = match covering {
                Some(&(_, length)) if length <= 8 => largest[length] << 8 | 0x80 | length as u32,
                Some(&(_, length)) => length.min(9) as u32,
                None => 9,
            };
            huff.extend(value.to_be_bytes());
        }
        for length in 1..=32 {
            huff.extend((smallest[length] as u32).to_be_bytes());
            huff.extend(largest[length].to_be_bytes());
        }

        let cdic = entries
            .chunks(1 << bits)
            .map(|chunk| {
                let mut record = b"CDIC\0\0\0\x10".to_vec();
                record.extend((entries.len() as u32).to_be_bytes());
                record.extend(bits.to_be_bytes());
                let mut body = Vec::new();
                for entry in chunk {
                    record.extend(((chunk.len() * 2 + body.len()) as u16).to_be_bytes());
                    let flag = if entry.plain { 0x8000 } else { 0 };
                    body.extend((entry.bytes.len() as u16 | flag).to_be_bytes());
                    body.extend(&entry.bytes);
                }
                record.extend(body);
                record
            })
            .collect();
        Written { huff, cdic, codes }
    }

    /// The codes of these phrases, packed into bytes.
    pub(crate) fn pack(codes: &[(u32, usize)], phrases: &[usize]) -> Vec<u8> {
        let mut out = Vec::new();
        let (mut held, mut count) = (0_u64, 0);
        for &phrase in phrases {
            let (code, length) = codes[phrase];
            held = held << length | u64::from(code);
            count += length;
            while count >= 8 {
                count -= 8;
                out.push((held >> count) as u8);
            }
        }
        if count > 0 {
            // Filled with zeros, which begin a code too long to be in what is left.
            out.push((held << (8 - count)) as u8);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::writer::{Entry, Written, pack, write};
    use super::*;

    fn entry(length: usize, bytes: &[u8], plain: bool) -> Entry {
        Entry { length, bytes: bytes.to_vec(), plain }
    }

    fn huffman(written: &Written) -> Result<Huffman, MediaError> {
        Huffman::new(&written.huff, written.cdic.clone())
    }

    fn unpack(written: &Written, packed: &[u8], most: usize) -> Result<Vec<u8>, MediaError> {
        let mut out = Vec::new();
        huffman(written)?.unpack(packed, &mut out, most)?;
        Ok(out)
    }

    /// Short codes, long ones, two dictionary records and phrases made of phrases.
    #[test]
    fn unpacks_phrases_of_phrases() {
        let mut entries = vec![entry(2, b"the ", true), entry(3, b"", false), entry(3, b"", false)];
        entries.extend((0..=255_u8).map(|b| entry(11, &[b], true)));
        // A phrase of two phrases, and one of that twice.
        let codes = write(&entries, 8).codes;
        entries[1].bytes = pack(&codes, &[0, 3 + usize::from(b'a')]);
        entries[2].bytes = pack(&codes, &[1, 1]);
        let written = write(&entries, 8);
        assert_eq!(written.cdic.len(), 2);
        let text = [2, 0, 3 + usize::from(b'b'), 2, 3 + usize::from(b'!')];
        let out = unpack(&written, &pack(&written.codes, &text), 100).unwrap();
        assert_eq!(out, b"the athe athe bthe athe a!");
        // No more than asked for.
        assert!(unpack(&written, &pack(&written.codes, &text), out.len() - 1).is_err());
    }

    #[test]
    fn hostile_tables_are_refused() {
        // A phrase made of itself, and two made of each other.
        for (first, second) in [(0, 0), (1, 0)] {
            let mut entries = vec![entry(1, b"", false), entry(2, b"", false)];
            let codes = write(&entries, 8).codes;
            entries[0].bytes = pack(&codes, &[first]);
            entries[1].bytes = pack(&codes, &[second]);
            let written = write(&entries, 8);
            assert!(unpack(&written, &pack(&written.codes, &[0]), 1 << 16).is_err());
        }

        // Nested deeper than any book needs.
        let nested = |levels: usize| {
            let mut entries: Vec<Entry> = (0..levels).map(|_| entry(16, b"", false)).collect();
            entries.push(entry(16, b"x", true));
            let codes = write(&entries, 8).codes;
            for (n, entry) in entries.iter_mut().take(levels).enumerate() {
                entry.bytes = pack(&codes, &[n + 1]);
            }
            let written = write(&entries, 8);
            unpack(&written, &pack(&written.codes, &[0]), 100)
        };
        assert_eq!(nested(MAX_DEPTH).unwrap(), b"x");
        assert!(nested(MAX_DEPTH + 1).is_err());

        // Each phrase ten of the next: a billion from a few bytes.
        let mut entries: Vec<Entry> = (0..9).map(|_| entry(8, b"", false)).collect();
        entries.push(entry(8, b"x", true));
        let codes = write(&entries, 8).codes;
        for (n, entry) in entries.iter_mut().take(9).enumerate() {
            entry.bytes = pack(&codes, &[n + 1; 10]);
        }
        let written = write(&entries, 8);
        assert!(unpack(&written, &pack(&written.codes, &[0]), 1 << 16).is_err());

        // Cut short or changed anywhere, the tables are refused or read, and nothing panics.
        let entries = [entry(1, b"ab", true), entry(9, b"c", true)];
        let written = write(&entries, 8);
        let packed = pack(&written.codes, &[0, 1, 0]);
        assert_eq!(unpack(&written, &packed, 100).unwrap(), b"abcab");
        let try_it = |huff: &[u8], cdic: &[u8]| {
            if let Ok(mut huffman) = Huffman::new(huff, vec![cdic.to_vec()]) {
                let _ = huffman.unpack(&packed, &mut Vec::new(), 100);
            }
        };
        for length in 0..written.huff.len() {
            try_it(&written.huff[..length], &written.cdic[0]);
        }
        for length in 0..written.cdic[0].len() {
            try_it(&written.huff, &written.cdic[0][..length]);
        }
        for at in 0..written.huff.len() {
            for value in [0, 0x7f, 0xff] {
                let mut huff = written.huff.clone();
                huff[at] = value;
                try_it(&huff, &written.cdic[0]);
            }
        }
        for at in 0..written.cdic[0].len() {
            for value in [0, 0x7f, 0xff] {
                let mut cdic = written.cdic[0].clone();
                cdic[at] = value;
                try_it(&written.huff, &cdic);
            }
        }
    }
}
