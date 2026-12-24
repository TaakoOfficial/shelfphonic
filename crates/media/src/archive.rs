//! Capped reads from ZIP archives, which EPUB and CBZ files are. Nothing is unpacked to
//! disk, and no entry is read past its limit, whatever size the archive claims.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use zip::ZipArchive;

use crate::MediaError;

const MAX_ENTRIES: usize = 50_000;

pub(crate) type Archive = ZipArchive<BufReader<File>>;

pub(crate) fn open(path: &Path) -> Result<Archive, MediaError> {
    let mut file = File::open(path)?;
    // Before the parser makes room for every entry the archive says it has.
    if declared_entries(&mut file)? > MAX_ENTRIES as u64 {
        return Err(too_many());
    }
    file.rewind()?;
    let archive = ZipArchive::new(BufReader::new(file)).map_err(|e| MediaError::Corrupt(e.to_string()))?;
    if archive.len() > MAX_ENTRIES {
        return Err(too_many());
    }
    Ok(archive)
}

fn too_many() -> MediaError {
    MediaError::Corrupt("the archive has too many entries".into())
}

/// The largest number of entries claimed by any end record in the file, in either form.
/// The parser is left to decide which record counts, so all of them must be modest.
fn declared_entries(file: &mut File) -> std::io::Result<u64> {
    // An end record, its comment, and the larger records that may come before it.
    const TAIL: u64 = 22 + 65_535 + 20 + 56;
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail)?;
    let number = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |n, &b| (n << 8) | u64::from(b));
    let mut most = 0;
    for at in 0..tail.len() {
        let record = &tail[at..];
        match record.get(..4) {
            Some(b"PK\x05\x06") => {
                let count = record.get(10..12).map_or(0, number);
                // All ones means that the count is in the larger record.
                if count != 0xffff {
                    most = most.max(count);
                }
            }
            Some(b"PK\x06\x06") => most = most.max(record.get(32..40).map_or(0, number)),
            // Says where the larger record is, which need not be near the end.
            Some(b"PK\x06\x07") => {
                let Some(place) = record.get(8..16).map(number) else { continue };
                let mut larger = [0; 40];
                if file.seek(SeekFrom::Start(place)).is_ok()
                    && file.read_exact(&mut larger).is_ok()
                    && larger.starts_with(b"PK\x06\x06")
                {
                    most = most.max(number(&larger[32..40]));
                }
            }
            _ => {}
        }
    }
    Ok(most)
}

pub(crate) fn entry(archive: &mut Archive, name: &str, limit: u64) -> Result<Vec<u8>, MediaError> {
    let file = archive.by_name(name).map_err(|e| MediaError::Corrupt(format!("{name}: {e}")))?;
    let mut out = Vec::new();
    file.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(MediaError::Corrupt(format!("{name} is too large")));
    }
    Ok(out)
}

/// The type of an image a browser can show, told from its first bytes rather than its name.
pub(crate) fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn an_archive_claiming_too_much_is_refused_before_it_is_parsed() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        zip.start_file("a", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"a").unwrap();
        zip.finish().unwrap();
        assert!(open(file.path()).is_ok());

        let mut bytes = std::fs::read(file.path()).unwrap();
        let end = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        bytes[end + 10..end + 12].copy_from_slice(&60_000u16.to_le_bytes());
        std::fs::write(file.path(), bytes).unwrap();
        let refused = open(file.path()).err().unwrap().to_string();
        assert!(refused.contains("too many entries"), "{refused}");
    }
}
