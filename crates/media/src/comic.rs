//! Comics as CBZ, CBR and CB7 files: a ZIP, RAR or 7z archive of page images, read in the
//! order of their names. Which of them a file is, is told by how it starts, as many are misnamed.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::archive;
use crate::text::natural_cmp;
use crate::{MediaError, cover, sevenz};

pub const MAX_PAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PAGES: usize = 10_000;
const MAX_RAR_ENTRIES: u32 = 50_000;
/// Far more than any `ComicInfo.xml` runs to.
const MAX_DETAILS: u64 = 1024 * 1024;
/// Enough for the dictionaries WinRAR makes, and little enough for several books at once.
const MAX_RAR_MEMORY: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct ComicInfo {
    pub pages: usize,
    /// The first page, if it is small enough to make a cover from.
    pub cover: Option<Vec<u8>>,
    /// From the `AgeRating` of its `ComicInfo.xml`.
    pub age_rating: Option<u8>,
}

enum Comic {
    Zip(archive::Archive),
    Rar(Box<rar_reader::Archive<BufReader<File>>>),
    SevenZ(sevenz::Archive),
}

struct Page {
    name: String,
    /// Where it is in a RAR's or 7z's list of files.
    index: usize,
}

fn rar_error(error: rar_reader::Error) -> MediaError {
    use rar_reader::{Error, Unsupported};
    match error {
        Error::Unsupported(Unsupported::EncryptedData | Unsupported::EncryptedHeaders) => {
            MediaError::Protected
        }
        // Among them the solid archives of RAR 4, of which only the first file can be read.
        Error::Unsupported(_) => MediaError::Unsupported,
        Error::Io(error) => MediaError::Io(error),
        other => MediaError::Corrupt(other.to_string()),
    }
}

impl Comic {
    fn open(path: &Path) -> Result<Self, MediaError> {
        let mut start = Vec::new();
        File::open(path)?.take(6).read_to_end(&mut start)?;
        if start == sevenz::SIGNATURE {
            return sevenz::Archive::open(path).map(Self::SevenZ);
        }
        if !start.starts_with(b"Rar!") {
            return archive::open(path).map(Self::Zip);
        }
        let mut limits = rar_reader::Limits::default();
        limits.max_entries = MAX_RAR_ENTRIES;
        limits.max_memory = MAX_RAR_MEMORY;
        limits.max_entry_size = MAX_PAGE_BYTES;
        // Only an archive in one file, which does not start with a program.
        limits.sfx_search = 0;
        let file = BufReader::new(File::open(path)?);
        let archive = rar_reader::Archive::with_limits(file, limits).map_err(rar_error)?;
        Ok(Self::Rar(Box::new(archive)))
    }

    /// The pictures, in the order they are read.
    fn pages(&self) -> Result<Vec<Page>, MediaError> {
        let named = |name: &str, index| {
            // macOS adds a shadow copy of every file, which is not a picture.
            let hidden = name.split('/').any(|part| part.starts_with('.') || part == "__MACOSX");
            let image = name.rsplit_once('.').is_some_and(|(_, extension)| {
                matches!(extension.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp")
            });
            (!hidden && image).then(|| Page { name: name.to_owned(), index })
        };
        let mut pages: Vec<Page> = match self {
            // A name that can't be decoded can't be asked for either.
            Self::Zip(zip) => zip.file_names().filter_map(|n| n.ok()).filter_map(|n| named(&n, 0)).collect(),
            Self::Rar(rar) => rar
                .entries()
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.is_file())
                .filter_map(|(index, entry)| named(&entry.name, index))
                .collect(),
            Self::SevenZ(archive) => archive
                .entries()
                .iter()
                .enumerate()
                .filter(|(_, entry)| !entry.is_dir && entry.size() > 0)
                .filter_map(|(index, entry)| named(&entry.name, index))
                .collect(),
        };
        if pages.is_empty() {
            return Err(MediaError::Corrupt("the archive holds no pages".into()));
        }
        if pages.len() > MAX_PAGES {
            return Err(MediaError::Corrupt("the archive has too many pages".into()));
        }
        pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        Ok(pages)
    }

    /// `ComicInfo.xml` at the root of the archive, if there is one that can be read.
    fn details(&mut self) -> Option<Vec<u8>> {
        const NAME: &str = "ComicInfo.xml";
        match self {
            Self::Zip(zip) => {
                let name = zip.file_names().filter_map(|n| n.ok()).find(|n| n.eq_ignore_ascii_case(NAME))?;
                let name = name.to_string();
                archive::entry(zip, &name, MAX_DETAILS).ok()
            }
            Self::Rar(rar) => {
                let index = rar.entries().iter().position(|e| {
                    e.is_file() && e.name.eq_ignore_ascii_case(NAME) && e.size <= MAX_DETAILS
                })?;
                rar.extract_to_vec(index).ok()
            }
            Self::SevenZ(archive) => {
                let index = archive.entries().iter().position(|e| {
                    !e.is_dir && e.name.eq_ignore_ascii_case(NAME) && e.size() <= MAX_DETAILS
                })?;
                archive.read(index, MAX_DETAILS).ok()
            }
        }
    }

    /// One page's bytes, refused if there are more than `limit`.
    fn read(&mut self, page: &Page, limit: u64) -> Result<Vec<u8>, MediaError> {
        match self {
            Self::Zip(zip) => archive::entry(zip, &page.name, limit),
            Self::Rar(rar) => {
                // The size a RAR states is the most that will be written for it.
                if rar.entries().get(page.index).is_none_or(|entry| entry.size > limit) {
                    return Err(MediaError::Corrupt(format!("{} is too large", page.name)));
                }
                rar.extract_to_vec(page.index).map_err(rar_error)
            }
            Self::SevenZ(archive) => archive.read(page.index, limit),
        }
    }
}

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<ComicInfo, MediaError> {
    let mut comic = Comic::open(path)?;
    let pages = comic.pages()?;
    let cover = match pages.first().map(|page| comic.read(page, cover::MAX_SOURCE_BYTES)) {
        // A book that is locked is better said to be so than shown without a cover.
        Some(Err(MediaError::Protected)) => return Err(MediaError::Protected),
        cover => cover.and_then(Result::ok),
    };
    let age_rating = comic.details().and_then(|xml| age_rating(&xml));
    Ok(ComicInfo { pages: pages.len(), cover, age_rating })
}

/// The text of the `AgeRating` element.
fn age_rating(xml: &[u8]) -> Option<u8> {
    let text = String::from_utf8_lossy(xml);
    let value = text.split_once("<AgeRating>")?.1.split_once("</AgeRating>")?.0;
    crate::rating::from_comic(value)
}

/// Blocking. One page, counted from 0, and its content type. None past the last page.
pub fn page(path: &Path, index: usize) -> Result<Option<(Vec<u8>, &'static str)>, MediaError> {
    let mut comic = Comic::open(path)?;
    let Some(page) = comic.pages()?.into_iter().nth(index) else { return Ok(None) };
    let bytes = comic.read(&page, MAX_PAGE_BYTES)?;
    let kind = archive::image_type(&bytes)
        .ok_or_else(|| MediaError::Corrupt(format!("{} is not an image", page.name)))?;
    Ok(Some((bytes, kind)))
}

/// Blocking.
pub fn page_count(path: &Path) -> Result<usize, MediaError> {
    Ok(Comic::open(path)?.pages()?.len())
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, Write};

    use super::*;
    use zip::write::SimpleFileOptions;

    const PNG: &[u8] = b"\x89PNG rest";

    fn cbz(files: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    #[test]
    fn pages_are_the_images_in_name_order() {
        let file = cbz(&[
            ("p10.png", b"\x89PNG ten"),
            ("p2.png", b"\x89PNG two"),
            ("ComicInfo.xml", b"<x/>"),
            ("__MACOSX/p2.png", b"junk"),
            (".hidden.png", b"junk"),
        ]);
        let info = read(file.path()).unwrap();
        assert_eq!((info.pages, info.cover.as_deref()), (2, Some(&b"\x89PNG two"[..])));
        assert_eq!(page(file.path(), 1).unwrap(), Some((b"\x89PNG ten".to_vec(), "image/png")));
        assert_eq!(page(file.path(), 2).unwrap(), None);
    }

    /// Archives made with WinRAR 6.24 (RAR 4) and 7.22 (RAR 5). Page 10 is stored first.
    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    /// The width of a PNG, which tells the pages of the fixtures apart.
    fn width(path: &Path, index: usize) -> u32 {
        let (bytes, kind) = page(path, index).unwrap().unwrap();
        assert_eq!(kind, "image/png");
        u32::from_be_bytes(bytes[16..20].try_into().unwrap())
    }

    #[test]
    fn rar_comics_of_either_version_are_read_in_name_order() {
        for name in ["rar4.cbr", "rar5.cbr", "solid5.cbr"] {
            let path = fixture(name);
            let info = read(&path).unwrap();
            assert_eq!(info.pages, 3, "{name}");
            assert_eq!(&info.cover.unwrap()[16..20], 60_u32.to_be_bytes(), "{name}");
            // Asked for out of order, as a reader may.
            assert_eq!([2, 0, 1].map(|n| width(&path, n)), [50, 60, 40], "{name}");
            assert_eq!(page(&path, 3).unwrap(), None);
        }
    }

    #[test]
    fn what_a_rar_cannot_give_is_said_plainly() {
        // Only the first file stored in a solid RAR 4 archive can be unpacked.
        let solid = fixture("solid4.cbr");
        assert_eq!(page_count(&solid).unwrap(), 3);
        assert_eq!(width(&solid, 2), 50);
        assert!(matches!(page(&solid, 0), Err(MediaError::Unsupported)));
        assert!(matches!(read(&fixture("locked.cbr")), Err(MediaError::Protected)));
    }

    #[test]
    fn damaged_rar_comics_never_panic() {
        // One file written over and over: Windows can balk at thousands of new ones.
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut try_it = |bytes: &[u8]| {
            let handle = file.as_file_mut();
            handle.set_len(0).unwrap();
            handle.rewind().unwrap();
            handle.write_all(bytes).unwrap();
            let _ = read(file.path());
            let _ = page(file.path(), 1);
        };
        for name in ["rar4.cbr", "rar5.cbr", "solid5.cbr"] {
            let whole = std::fs::read(fixture(name)).unwrap();
            (0..whole.len()).for_each(|length| try_it(&whole[..length]));
            for at in 0..whole.len() {
                for value in [0xff, whole[at] ^ 1] {
                    let mut broken = whole.clone();
                    broken[at] = value;
                    try_it(&broken);
                }
            }
        }
    }

    #[test]
    fn seven_zip_comics_are_read_in_name_order() {
        // Made with 7-Zip: solid and not, with each way it packs that is read here.
        for name in ["lzma2-solid.cb7", "lzma2.cb7", "lzma.cb7", "stored.cb7"] {
            let path = fixture(name);
            let info = read(&path).unwrap();
            assert_eq!(info.pages, 3, "{name}");
            assert_eq!(&info.cover.unwrap()[16..20], 60_u32.to_be_bytes(), "{name}");
            assert_eq!([2, 0, 1].map(|n| width(&path, n)), [50, 60, 40], "{name}");
            assert_eq!(page(&path, 3).unwrap(), None);
        }
    }

    #[test]
    fn what_a_7z_cannot_give_is_said_plainly() {
        assert!(matches!(read(&fixture("locked.cb7")), Err(MediaError::Protected)));
        assert!(matches!(read(&fixture("locked-names.cb7")), Err(MediaError::Protected)));
        let other = fixture("bzip2.cb7");
        assert_eq!(page_count(&other).unwrap(), 3);
        assert!(matches!(page(&other, 0), Err(MediaError::Unsupported)));
    }

    #[test]
    fn a_7z_bomb_is_refused_before_it_is_unpacked() {
        // 34 million zeros called p1.png, packed by 7-Zip into a few kilobytes.
        let bomb = fixture("bomb.cb7");
        assert!(std::fs::metadata(&bomb).unwrap().len() < 100_000, "it should compress well");
        assert_eq!(page_count(&bomb).unwrap(), 1);
        let refused = page(&bomb, 0).unwrap_err().to_string();
        assert!(refused.contains("too large"), "{refused}");
        // It is within what a cover may be made from, and is not a picture.
        assert_eq!(read(&bomb).unwrap().pages, 1);
    }

    #[test]
    fn damaged_7z_comics_never_panic() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut try_it = |bytes: &[u8]| {
            let handle = file.as_file_mut();
            handle.set_len(0).unwrap();
            handle.rewind().unwrap();
            handle.write_all(bytes).unwrap();
            let _ = read(file.path());
            let _ = page(file.path(), 2);
        };
        for name in ["lzma2-solid.cb7", "lzma.cb7", "stored.cb7"] {
            let whole = std::fs::read(fixture(name)).unwrap();
            (0..whole.len()).for_each(|length| try_it(&whole[..length]));
            for at in 0..whole.len() {
                for value in [0xff, whole[at] ^ 1] {
                    let mut broken = whole.clone();
                    broken[at] = value;
                    try_it(&broken);
                }
            }
        }
    }

    #[test]
    fn refuses_what_is_not_a_picture_or_too_large() {
        let file = cbz(&[("a.png", b"<svg onload=alert(1)>")]);
        assert!(page(file.path(), 0).is_err());
        let mut bomb = PNG.to_vec();
        bomb.resize(MAX_PAGE_BYTES as usize + 1, 0);
        let file = cbz(&[("a.png", &bomb)]);
        assert!(file.as_file().metadata().unwrap().len() < 100_000, "it should compress well");
        assert!(page(file.path(), 0).is_err());
        assert!(read(cbz(&[("notes.txt", b"x")]).path()).is_err());
        assert!(read(cbz(&[]).path()).is_err());
    }

    #[test]
    fn a_7z_comic_says_its_age_rating() {
        let rated = read(&fixture("rated.cb7")).unwrap();
        assert_eq!(rated.age_rating, Some(13));
        assert_eq!(rated.pages, read(&fixture("lzma2-solid.cb7")).unwrap().pages);
    }
}
