//! A reader for the 7z container, which CB7 comics are. It only lists files and unpacks one at
//! a time into memory; nothing is written to disk and no path from an archive is ever opened.
//!
//! The container is read here and LZMA is left to `lzma-rust2`, built without its
//! `optimization` feature so that it holds no `unsafe` code. Every count and size comes from a
//! stranger, so each is checked before room is made for it, and nothing here recurses.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use lzma_rust2::{Lzma2Reader, LzmaReader};

use crate::MediaError;

pub(crate) const SIGNATURE: &[u8] = b"7z\xbc\xaf\x27\x1c";
/// Where packed data starts.
const START: u64 = 32;

const MAX_ENTRIES: usize = 50_000;
/// Both as stored and as unpacked. Enough for the names of every entry allowed.
const MAX_HEADER: u64 = 16 * 1024 * 1024;
/// The largest window a decoder may need, which is what RAR comics are allowed too.
const MAX_WINDOW: u64 = 128 * 1024 * 1024;
/// The most that is unpacked to get at one file, which in a solid archive includes all the
/// files stored before it. It bounds the time one request can take.
const MAX_UNPACK: u64 = 512 * 1024 * 1024;
/// In UTF-16 units. No real page needs more, and sorting very long names is costly.
const MAX_NAME: usize = 1024;
/// How long to wait for a turn at unpacking before giving up.
const WAIT: Duration = Duration::from_secs(30);
/// How many files are unpacked at once, so that memory stays bounded whatever is asked for.
const DECODERS: usize = 2;

const END: u64 = 0x00;
const HEADER: u64 = 0x01;
const ARCHIVE_PROPERTIES: u64 = 0x02;
const ADDITIONAL_STREAMS: u64 = 0x03;
const MAIN_STREAMS: u64 = 0x04;
const FILES_INFO: u64 = 0x05;
const PACK_INFO: u64 = 0x06;
const UNPACK_INFO: u64 = 0x07;
const SUBSTREAMS_INFO: u64 = 0x08;
const SIZE: u64 = 0x09;
const CRC: u64 = 0x0a;
const FOLDER: u64 = 0x0b;
const UNPACK_SIZES: u64 = 0x0c;
const UNPACK_STREAMS: u64 = 0x0d;
const EMPTY_STREAM: u64 = 0x0e;
const EMPTY_FILE: u64 = 0x0f;
const NAME: u64 = 0x11;
const ENCODED_HEADER: u64 = 0x17;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Method {
    Copy,
    Lzma {
        props: u8,
        window: u32,
    },
    Lzma2 {
        window: u32,
    },
    Encrypted,
    /// A filter, another compression, or several chained together.
    Other,
}

/// A run of files packed together.
#[derive(Debug)]
struct Folder {
    method: Method,
    /// Where its packed bytes are in the file, and how many there are.
    at: u64,
    packed: u64,
    size: u64,
    crc: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Stream {
    folder: usize,
    /// How much of the folder's unpacked data comes before this file.
    offset: u64,
    size: u64,
    crc: Option<u32>,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) is_dir: bool,
    stream: Option<Stream>,
}

impl Entry {
    pub(crate) fn size(&self) -> u64 {
        self.stream.map_or(0, |stream| stream.size)
    }
}

pub(crate) struct Archive {
    file: File,
    folders: Vec<Folder>,
    entries: Vec<Entry>,
}

fn corrupt(what: &str) -> MediaError {
    MediaError::Corrupt(format!("7z: {what}"))
}

/// A panic over an archive must become an error about that book. The decoder is not ours.
fn contained<T>(work: impl FnOnce() -> Result<T, MediaError>) -> Result<T, MediaError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(corrupt("the archive could not be read")))
}

struct Slot;

static BUSY: Mutex<usize> = Mutex::new(0);
static FREE: Condvar = Condvar::new();

impl Slot {
    fn take() -> Result<Self, MediaError> {
        let busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut busy, waited) = FREE
            .wait_timeout_while(busy, WAIT, |busy| *busy >= DECODERS)
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            // Not the file's fault, so it is tried again later.
            return Err(MediaError::Io(io::Error::new(io::ErrorKind::TimedOut, "too busy to unpack")));
        }
        *busy += 1;
        Ok(Self)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        FREE.notify_one();
    }
}

/// The CRC-32 that 7z and ZIP files use.
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut n = 0;
        while n < 256 {
            let mut value = n as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 { 0xedb8_8320 ^ (value >> 1) } else { value >> 1 };
                bit += 1;
            }
            table[n] = value;
            n += 1;
        }
        table
    };
    !bytes.iter().fold(!0, |crc, &byte| TABLE[usize::from(crc as u8 ^ byte)] ^ (crc >> 8))
}

/// The header, read from the front.
struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: u64) -> Result<&'a [u8], MediaError> {
        let count = usize::try_from(count).map_err(|_| corrupt("the header ends early"))?;
        let (taken, rest) =
            self.bytes.split_at_checked(count).ok_or_else(|| corrupt("the header ends early"))?;
        self.bytes = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, MediaError> {
        Ok(self.take(1)?[0])
    }

    /// 7z's numbers of one to nine bytes: the leading ones of the first byte say how many follow.
    fn number(&mut self) -> Result<u64, MediaError> {
        let first = self.byte()?;
        let mut value = 0;
        for i in 0..8 {
            let mask = 0x80 >> i;
            if first & mask == 0 {
                return Ok(value | (u64::from(first & (mask - 1)) << (8 * i)));
            }
            value |= u64::from(self.byte()?) << (8 * i);
        }
        Ok(value)
    }

    /// A number of things, refused if there are more than `most`.
    fn count(&mut self, most: usize) -> Result<usize, MediaError> {
        let count = self.number()?;
        usize::try_from(count).ok().filter(|count| *count <= most).ok_or_else(|| corrupt("too many"))
    }

    fn u32(&mut self) -> Result<u32, MediaError> {
        let bytes = self.take(4)?;
        Ok(bytes.iter().rev().fold(0, |n, &b| (n << 8) | u32::from(b)))
    }

    fn bits(&mut self, count: usize) -> Result<Vec<bool>, MediaError> {
        let bytes = self.take(count.div_ceil(8) as u64)?;
        Ok((0..count).map(|i| bytes[i / 8] & (0x80 >> (i % 8)) != 0).collect())
    }

    /// Checksums for `count` things, any of which may be left out.
    fn checksums(&mut self, count: usize) -> Result<Vec<Option<u32>>, MediaError> {
        let defined = if self.byte()? == 0 { self.bits(count)? } else { vec![true; count] };
        defined.into_iter().map(|defined| defined.then(|| self.u32()).transpose()).collect()
    }

    fn expect(&mut self, id: u64) -> Result<(), MediaError> {
        if self.number()? == id { Ok(()) } else { Err(corrupt("the header is not as expected")) }
    }
}

/// How one folder is packed, and how many packed and unpacked streams it has.
struct Coders {
    method: Method,
    packed_streams: usize,
    out_streams: usize,
    /// Which of the unpacked streams is the folder's result.
    result: usize,
}

fn coders(header: &mut Cursor<'_>) -> Result<Coders, MediaError> {
    const MOST: usize = 8;
    let count = header.count(MOST)?;
    if count == 0 {
        return Err(corrupt("a folder with nothing in it"));
    }
    let (mut ins, mut outs) = (0, 0);
    let mut method = Method::Other;
    let mut encrypted = false;
    for _ in 0..count {
        let flags = header.byte()?;
        let id = header.take(u64::from(flags & 0x0f))?;
        let (inputs, outputs) =
            if flags & 0x10 != 0 { (header.count(MOST)?, header.count(MOST)?) } else { (1, 1) };
        let properties = if flags & 0x20 != 0 {
            let length = header.number()?;
            header.take(length)?
        } else {
            &[]
        };
        ins += inputs;
        outs += outputs;
        // AES with SHA-256, the only encryption 7z has.
        encrypted |= id == [0x06, 0xf1, 0x07, 0x01];
        method = match (id, properties) {
            ([0x00], _) => Method::Copy,
            ([0x03, 0x01, 0x01], [props, window @ ..]) if window.len() == 4 => Method::Lzma {
                props: *props,
                window: window.iter().rev().fold(0, |n, &b| (n << 8) | u32::from(b)),
            },
            ([0x21], [bits @ 0..=40]) => Method::Lzma2 {
                window: if *bits == 40 { u32::MAX } else { (2 | u32::from(bits & 1)) << (bits / 2 + 11) },
            },
            _ => Method::Other,
        };
    }
    if outs == 0 || outs > MOST || ins > MOST || ins + 1 < outs {
        return Err(corrupt("a folder that does not add up"));
    }
    let mut bound = [false; MOST];
    for _ in 0..outs - 1 {
        header.count(ins)?;
        let out = header.count(outs - 1)?;
        bound[out] = true;
    }
    let packed_streams = ins + 1 - outs;
    if packed_streams > 1 {
        for _ in 0..packed_streams {
            header.count(ins)?;
        }
    }
    let result = (0..outs).find(|&out| !bound[out]).ok_or_else(|| corrupt("a folder with no end"))?;
    if count > 1 || ins != 1 {
        method = Method::Other;
    }
    if encrypted {
        method = Method::Encrypted;
    }
    Ok(Coders { method, packed_streams, out_streams: outs, result })
}

struct Streams {
    folders: Vec<Folder>,
    /// The files packed in those folders, in order.
    files: Vec<Stream>,
}

/// Everything about where packed data is and what it unpacks to. `length` is the file's.
fn streams(header: &mut Cursor<'_>, length: u64) -> Result<Streams, MediaError> {
    let mut id = header.number()?;

    let mut position = START;
    let mut packed: Vec<u64> = Vec::new();
    if id == PACK_INFO {
        position = header.number()?.checked_add(START).ok_or_else(|| corrupt("bad offset"))?;
        let count = header.count(MAX_ENTRIES)?;
        id = header.number()?;
        if id == SIZE {
            for _ in 0..count {
                packed.push(header.number()?);
            }
            id = header.number()?;
        }
        if id == CRC {
            header.checksums(count)?;
            id = header.number()?;
        }
        if id != END || packed.len() != count {
            return Err(corrupt("packed sizes are missing"));
        }
        id = header.number()?;
    }

    let mut folders: Vec<Folder> = Vec::new();
    if id == UNPACK_INFO {
        header.expect(FOLDER)?;
        let count = header.count(MAX_ENTRIES)?;
        if header.byte()? != 0 {
            return Err(MediaError::Unsupported);
        }
        let all: Vec<Coders> = (0..count).map(|_| coders(header)).collect::<Result<_, _>>()?;
        header.expect(UNPACK_SIZES)?;
        let mut next = packed.iter();
        for coders in &all {
            let mut size = 0;
            for out in 0..coders.out_streams {
                let value = header.number()?;
                if out == coders.result {
                    size = value;
                }
            }
            let at = position;
            let mut bytes = 0;
            for n in 0..coders.packed_streams {
                let stream = *next.next().ok_or_else(|| corrupt("packed data is missing"))?;
                if n == 0 {
                    bytes = stream;
                }
                position = position
                    .checked_add(stream)
                    .filter(|end| *end <= length)
                    .ok_or_else(|| corrupt("packed data is cut short"))?;
            }
            folders.push(Folder { method: coders.method, at, packed: bytes, size, crc: None });
        }
        id = header.number()?;
        if id == CRC {
            for (folder, crc) in folders.iter_mut().zip(header.checksums(count)?) {
                folder.crc = crc;
            }
            id = header.number()?;
        }
        if id != END {
            return Err(corrupt("the header is not as expected"));
        }
        id = header.number()?;
    }

    // Without this part, each folder holds one file.
    let mut counts = vec![1; folders.len()];
    let mut sizes = Vec::new();
    let mut checksums = Vec::new();
    if id == SUBSTREAMS_INFO {
        id = header.number()?;
        if id == UNPACK_STREAMS {
            let mut total = 0;
            for count in &mut counts {
                *count = header.count(MAX_ENTRIES - total)?;
                total += *count;
            }
            id = header.number()?;
        }
        if id == SIZE {
            for (folder, &count) in folders.iter().zip(&counts) {
                if count == 0 {
                    continue;
                }
                let mut left = folder.size;
                for _ in 1..count {
                    let size = header.number()?;
                    left = left.checked_sub(size).ok_or_else(|| corrupt("sizes do not add up"))?;
                    sizes.push(size);
                }
                sizes.push(left);
            }
            id = header.number()?;
        }
        if id == CRC {
            let unknown = folders
                .iter()
                .zip(&counts)
                .map(|(folder, &count)| if count == 1 && folder.crc.is_some() { 0 } else { count })
                .sum();
            checksums = header.checksums(unknown)?;
            id = header.number()?;
        }
        if id != END {
            return Err(corrupt("the header is not as expected"));
        }
        id = header.number()?;
    }
    if id != END {
        return Err(corrupt("the header is not as expected"));
    }

    let mut files = Vec::new();
    let mut sizes = sizes.into_iter();
    let mut checksums = checksums.into_iter();
    for (index, (folder, &count)) in folders.iter().zip(&counts).enumerate() {
        let mut offset = 0;
        for _ in 0..count {
            let size = match sizes.next() {
                Some(size) => size,
                None if count == 1 => folder.size,
                None => return Err(corrupt("sizes are missing")),
            };
            let crc = match folder.crc.filter(|_| count == 1) {
                Some(crc) => Some(crc),
                None => checksums.next().flatten(),
            };
            files.push(Stream { folder: index, offset, size, crc });
            // Cannot overflow: the sizes of a folder add up to its own.
            offset += size;
        }
    }
    Ok(Streams { folders, files })
}

/// The names in a list of UTF-16 strings, each ending in a zero.
fn names(bytes: &[u8], count: usize) -> Result<Vec<String>, MediaError> {
    let mut units = bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair));
    (0..count)
        .map(|_| {
            let mut name = Vec::new();
            loop {
                match units.next() {
                    Some(0) => break,
                    Some(_) if name.len() >= MAX_NAME => return Err(corrupt("a name is too long")),
                    Some(unit) => name.push(unit),
                    None => return Err(corrupt("a name is cut short")),
                }
            }
            Ok(String::from_utf16_lossy(&name).replace('\\', "/"))
        })
        .collect()
}

fn files(header: &mut Cursor<'_>, streams: &[Stream]) -> Result<Vec<Entry>, MediaError> {
    let count = header.count(MAX_ENTRIES)?;
    let mut empty = vec![false; count];
    let mut empty_file = Vec::new();
    let mut named = None;
    let mut seen = [false; NAME as usize + 1];
    loop {
        let property = header.number()?;
        if property == END {
            break;
        }
        let length = header.number()?;
        let mut data = Cursor { bytes: header.take(length)? };
        // Each of these costs time over every entry, so a header may give it only once.
        if matches!(property, EMPTY_STREAM | EMPTY_FILE | NAME)
            && std::mem::replace(&mut seen[property as usize], true)
        {
            return Err(corrupt("a property is repeated"));
        }
        match property {
            EMPTY_STREAM => empty = data.bits(count)?,
            EMPTY_FILE => empty_file = data.bits(empty.iter().filter(|e| **e).count())?,
            NAME => {
                if data.byte()? != 0 {
                    return Err(MediaError::Unsupported);
                }
                named = Some(names(data.bytes, count)?);
            }
            // Times, attributes and padding, none of which matter here.
            _ => {}
        }
    }
    let named = named.ok_or_else(|| corrupt("the files have no names"))?;
    let mut streams = streams.iter();
    let mut empties = 0;
    named
        .into_iter()
        .zip(empty)
        .map(|(name, empty)| {
            if empty {
                // An empty entry is a folder unless it is said to be a file.
                let is_dir = !empty_file.get(empties).copied().unwrap_or(false);
                empties += 1;
                return Ok(Entry { name, is_dir, stream: None });
            }
            let stream = *streams.next().ok_or_else(|| corrupt("a file has no data"))?;
            Ok(Entry { name, is_dir: false, stream: Some(stream) })
        })
        .collect()
}

/// A folder's data, unpacked as it is read. No more than `need` bytes will be read.
fn decoder<'a>(file: &'a mut File, folder: &Folder, need: u64) -> Result<Box<dyn Read + 'a>, MediaError> {
    if need > MAX_UNPACK {
        return Err(MediaError::Unsupported);
    }
    file.seek(SeekFrom::Start(folder.at))?;
    let input = BufReader::new(file.take(folder.packed));
    // Nothing can point further back than the start of the data, whatever the header says.
    let window = |declared: u32| {
        let window = u64::from(declared).min(folder.size).max(4096);
        if window > MAX_WINDOW { Err(MediaError::Unsupported) } else { Ok(window as u32) }
    };
    Ok(match folder.method {
        Method::Copy => Box::new(input),
        Method::Lzma2 { window: declared } => Box::new(Lzma2Reader::new(input, window(declared)?, None)),
        Method::Lzma { props, window: declared } => Box::new(
            LzmaReader::new_with_props(input, folder.size, props, window(declared)?, None)
                .map_err(unpack_error)?,
        ),
        Method::Encrypted => return Err(MediaError::Protected),
        Method::Other => return Err(MediaError::Unsupported),
    })
}

/// The decoder reports bad data as an I/O error, which would read as a fault of the disk.
fn unpack_error(error: io::Error) -> MediaError {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => {
            corrupt("the data is damaged")
        }
        io::ErrorKind::OutOfMemory => MediaError::Unsupported,
        io::ErrorKind::Other => corrupt("the data is damaged"),
        _ => MediaError::Io(error),
    }
}

/// Unpacks `size` bytes that start `offset` bytes into a folder.
fn unpack(
    file: &mut File,
    folder: &Folder,
    offset: u64,
    size: u64,
    crc: Option<u32>,
) -> Result<Vec<u8>, MediaError> {
    let need = offset.checked_add(size).ok_or_else(|| corrupt("bad size"))?;
    let _slot = Slot::take()?;
    let mut data = decoder(file, folder, need)?;
    let skipped = io::copy(&mut data.by_ref().take(offset), &mut io::sink()).map_err(unpack_error)?;
    let mut out = Vec::new();
    data.take(size).read_to_end(&mut out).map_err(unpack_error)?;
    if skipped != offset || out.len() as u64 != size {
        return Err(corrupt("the data ends early"));
    }
    if crc.is_some_and(|crc| crc != crc32(&out)) {
        return Err(corrupt("the data is damaged"));
    }
    Ok(out)
}

fn parse(path: &Path) -> Result<Archive, MediaError> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut start = [0; START as usize];
    file.read_exact(&mut start).map_err(unpack_error)?;
    let mut fields = Cursor { bytes: &start };
    if fields.take(6)? != SIGNATURE || fields.take(1)? != [0] {
        return Err(corrupt("not a 7z archive"));
    }
    fields.take(1)?;
    if fields.u32()? != crc32(&start[12..]) {
        return Err(corrupt("the start of the archive is damaged"));
    }
    let wide = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |n, &b| (n << 8) | u64::from(b));
    let offset = wide(fields.take(8)?);
    let size = wide(fields.take(8)?);
    let crc = fields.u32()?;
    let mut archive = Archive { file, folders: Vec::new(), entries: Vec::new() };
    if size == 0 {
        return Ok(archive);
    }
    let at = START.checked_add(offset).filter(|at| at.checked_add(size).is_some_and(|end| end <= length));
    let at = at.ok_or_else(|| corrupt("the archive is cut short"))?;
    if size > MAX_HEADER {
        return Err(corrupt("the header is too large"));
    }
    archive.file.seek(SeekFrom::Start(at))?;
    let mut bytes = vec![0; size as usize];
    archive.file.read_exact(&mut bytes)?;
    if crc32(&bytes) != crc {
        return Err(corrupt("the header is damaged"));
    }

    // The header is usually packed, the same way as a file is. Only once: a packed header that
    // unpacks to another is refused below.
    if (Cursor { bytes: &bytes }).number()? == ENCODED_HEADER {
        let mut header = Cursor { bytes: &bytes };
        header.number()?;
        let packed = streams(&mut header, length)?;
        let folder = packed.folders.first().ok_or_else(|| corrupt("the header is empty"))?;
        if folder.size > MAX_HEADER {
            return Err(corrupt("the header is too large"));
        }
        bytes = unpack(&mut archive.file, folder, 0, folder.size, folder.crc)?;
    }

    let mut header = Cursor { bytes: &bytes };
    header.expect(HEADER)?;
    let mut id = header.number()?;
    if id == ARCHIVE_PROPERTIES {
        while header.number()? != END {
            let length = header.number()?;
            header.take(length)?;
        }
        id = header.number()?;
    }
    if id == ADDITIONAL_STREAMS {
        return Err(MediaError::Unsupported);
    }
    let mut packed = Streams { folders: Vec::new(), files: Vec::new() };
    if id == MAIN_STREAMS {
        packed = streams(&mut header, length)?;
        id = header.number()?;
    }
    if id == FILES_INFO {
        archive.entries = files(&mut header, &packed.files)?;
        id = header.number()?;
    }
    if id != END {
        return Err(corrupt("the header is not as expected"));
    }
    archive.folders = packed.folders;
    Ok(archive)
}

impl Archive {
    /// Blocking.
    pub(crate) fn open(path: &Path) -> Result<Self, MediaError> {
        contained(|| parse(path))
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Blocking. One file's bytes, refused if there are more than `limit`.
    pub(crate) fn read(&mut self, index: usize, limit: u64) -> Result<Vec<u8>, MediaError> {
        let entry = self.entries.get(index).ok_or_else(|| corrupt("no such file"))?;
        if entry.size() > limit {
            return Err(MediaError::Corrupt(format!("{} is too large", entry.name)));
        }
        let Some(stream) = entry.stream else { return Ok(Vec::new()) };
        let folder = self.folders.get(stream.folder).ok_or_else(|| corrupt("no such folder"))?;
        let file = &mut self.file;
        contained(|| unpack(file, folder, stream.offset, stream.size, stream.crc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_property_given_twice_is_refused() {
        // One file, then "which entries are empty files" twice over.
        let bytes = [1, 0x0f, 0, 0x0f, 0, 0];
        let found = files(&mut Cursor { bytes: &bytes }, &[]);
        assert!(matches!(found, Err(MediaError::Corrupt(why)) if why.contains("repeated")));
    }

    #[test]
    fn a_name_longer_than_any_page_needs_is_refused() {
        let long: Vec<u8> = "a".repeat(MAX_NAME + 1).encode_utf16().flat_map(u16::to_le_bytes).collect();
        let bytes = [long, vec![0, 0]].concat();
        assert!(matches!(names(&bytes, 1), Err(MediaError::Corrupt(why)) if why.contains("too long")));
    }

    /// A number in 7z's form, always the longest, which readers must accept.
    fn number(value: u64) -> Vec<u8> {
        let mut out = vec![0xff];
        out.extend(value.to_le_bytes());
        out
    }

    /// An archive with the given packed bytes and the given header after them.
    fn archive(packed: &[u8], header: &[u8]) -> Vec<u8> {
        let mut start = Vec::new();
        start.extend((packed.len() as u64).to_le_bytes());
        start.extend((header.len() as u64).to_le_bytes());
        start.extend(crc32(header).to_le_bytes());
        let mut out = SIGNATURE.to_vec();
        out.extend([0, 4]);
        out.extend(crc32(&start).to_le_bytes());
        out.extend(start);
        out.extend(packed);
        out.extend(header);
        out
    }

    /// A header for one folder of one file, `a`, packed with the given coder.
    fn header(coder: &[u8], packed: u64, size: u64) -> Vec<u8> {
        let mut out = vec![1, 4, 6, 0, 1, 9];
        out.extend(number(packed));
        out.extend([0, 7, 0x0b, 1, 0]);
        out.extend(coder);
        out.push(0x0c);
        out.extend(number(size));
        out.extend([0, 0, 5, 1, 0x11, 5, 0, b'a', 0, 0, 0, 0, 0]);
        out
    }

    const COPY: &[u8] = &[1, 1, 0];
    const LZMA2: &[u8] = &[1, 0x21, 0x21, 1, 40];
    const AES: &[u8] = &[1, 0x04, 0x06, 0xf1, 0x07, 0x01];

    fn open(bytes: &[u8]) -> Result<Archive, MediaError> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        Archive::open(file.path())
    }

    #[test]
    fn a_file_is_unpacked() {
        let mut found = open(&archive(b"hello", &header(COPY, 5, 5))).unwrap();
        assert_eq!(found.entries()[0].name, "a");
        assert_eq!(found.read(0, 5).unwrap(), b"hello");
        assert!(found.read(0, 4).is_err(), "over the limit");
        // An LZMA2 stream of one stored chunk, which declares the largest window there is.
        let chunk = [1, 0, 4, b'h', b'e', b'l', b'l', b'o', 0];
        let mut found = open(&archive(&chunk, &header(LZMA2, 9, 5))).unwrap();
        assert_eq!(found.read(0, 5).unwrap(), b"hello");
    }

    #[test]
    fn what_cannot_be_given_is_said_plainly() {
        let mut locked = open(&archive(b"hello", &header(AES, 5, 5))).unwrap();
        assert!(matches!(locked.read(0, 5), Err(MediaError::Protected)));
        let mut odd = open(&archive(b"hello", &header(&[1, 1, 9], 5, 5))).unwrap();
        assert!(matches!(odd.read(0, 5), Err(MediaError::Unsupported)));
    }

    #[test]
    fn claims_beyond_the_limits_are_refused_without_making_room_for_them() {
        let huge = u64::MAX - 7;
        // A file of exabytes: refused by the caller's limit, and by the reader's own.
        let mut bomb = open(&archive(b"x", &header(LZMA2, 1, huge))).unwrap();
        assert!(bomb.read(0, 32 << 20).is_err());
        assert!(matches!(bomb.read(0, u64::MAX), Err(MediaError::Unsupported)));
        // More packed data than the file holds.
        assert!(open(&archive(b"x", &header(COPY, huge, 1))).is_err());
        // Counts of files, folders and packed streams.
        for at in [vec![1, 5], vec![1, 4, 6, 0], vec![1, 4, 7, 0x0b]] {
            let mut bytes = at;
            bytes.extend(number(huge));
            assert!(open(&archive(b"", &bytes)).is_err());
        }
        // A header larger than allowed.
        assert!(open(&archive(b"", &vec![0; MAX_HEADER as usize + 1])).is_err());
    }

    #[test]
    fn a_packed_header_cannot_hold_another_without_end() {
        // A header "packed" by copying, whose unpacked form is again a packed header.
        let mut inner = vec![0x17, 6, 0, 1, 9];
        inner.extend(number(1));
        inner.extend([0, 7, 0x0b, 1, 0]);
        inner.extend(COPY);
        inner.push(0x0c);
        inner.extend(number(1));
        inner.extend([0, 0]);
        let mut outer = vec![0x17, 6, 0, 1, 9];
        outer.extend(number(inner.len() as u64));
        outer.extend([0, 7, 0x0b, 1, 0]);
        outer.extend(COPY);
        outer.push(0x0c);
        outer.extend(number(inner.len() as u64));
        outer.extend([0, 0]);
        assert!(open(&archive(&inner, &outer)).is_err());
    }

    #[test]
    fn made_up_headers_with_true_checksums_never_panic() {
        // Changing a byte of a real archive is caught by its checksums, so the header is
        // changed before they are worked out.
        let packed = [1, 0, 4, b'h', b'e', b'l', b'l', b'o', 0];
        let whole = header(LZMA2, 9, 5);
        let file = tempfile::NamedTempFile::new().unwrap();
        let try_it = |packed: &[u8], header: &[u8]| {
            std::fs::write(file.path(), archive(packed, header)).unwrap();
            // Straight to the parser, so that a panic fails the test and is not caught.
            if let Ok(mut found) = parse(file.path()) {
                for index in 0..found.entries.len() {
                    let _ = found.read(index, 1 << 20);
                }
            }
        };
        (0..whole.len()).for_each(|length| try_it(&packed, &whole[..length]));
        for at in 0..whole.len() {
            for value in [0, 1, 0x17, 0x7f, 0x80, 0xfe, 0xff, whole[at] ^ 1] {
                let mut broken = whole.clone();
                broken[at] = value;
                try_it(&packed, &broken);
            }
        }
        for at in 0..packed.len() {
            for value in [0, 1, 2, 0x80, 0xe0, 0xff] {
                let mut broken = packed;
                broken[at] = value;
                try_it(&broken, &whole);
            }
        }
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let result: Result<(), _> = contained(|| panic!("as a decoder might"));
        assert!(matches!(result, Err(MediaError::Corrupt(_))));
    }

    #[test]
    fn checksums_are_the_usual_ones() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
