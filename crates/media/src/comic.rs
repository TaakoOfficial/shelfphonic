//! Comics as CBZ files: a ZIP archive of page images, read in the order of their names.

use std::path::Path;

use crate::archive::{self, Archive};
use crate::text::natural_cmp;
use crate::{MediaError, cover};

pub const MAX_PAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PAGES: usize = 10_000;

#[derive(Debug)]
pub struct ComicInfo {
    pub pages: usize,
    /// The first page, if it is small enough to make a cover from.
    pub cover: Option<Vec<u8>>,
}

fn page_names(archive: &Archive) -> Result<Vec<String>, MediaError> {
    let mut names: Vec<String> = archive
        .file_names()
        // A name that can't be decoded can't be asked for either.
        .filter_map(|name| name.ok())
        .filter(|name| {
            // macOS adds a shadow copy of every file, which is not a picture.
            let hidden = name.split('/').any(|part| part.starts_with('.') || part == "__MACOSX");
            let image = name.rsplit_once('.').is_some_and(|(_, extension)| {
                matches!(extension.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp")
            });
            !hidden && image
        })
        .map(|name| name.into_owned())
        .collect();
    if names.is_empty() {
        return Err(MediaError::Corrupt("the archive holds no pages".into()));
    }
    if names.len() > MAX_PAGES {
        return Err(MediaError::Corrupt("the archive has too many pages".into()));
    }
    names.sort_by(|a, b| natural_cmp(a, b));
    Ok(names)
}

/// Blocking: call from the blocking pool.
pub fn read(path: &Path) -> Result<ComicInfo, MediaError> {
    let mut archive = archive::open(path)?;
    let names = page_names(&archive)?;
    let cover = names.first().and_then(|n| archive::entry(&mut archive, n, cover::MAX_SOURCE_BYTES).ok());
    Ok(ComicInfo { pages: names.len(), cover })
}

/// Blocking. One page, counted from 0, and its content type. None past the last page.
pub fn page(path: &Path, index: usize) -> Result<Option<(Vec<u8>, &'static str)>, MediaError> {
    let mut archive = archive::open(path)?;
    let Some(name) = page_names(&archive)?.into_iter().nth(index) else { return Ok(None) };
    let bytes = archive::entry(&mut archive, &name, MAX_PAGE_BYTES)?;
    let kind =
        archive::image_type(&bytes).ok_or_else(|| MediaError::Corrupt(format!("{name} is not an image")))?;
    Ok(Some((bytes, kind)))
}

/// Blocking.
pub fn page_count(path: &Path) -> Result<usize, MediaError> {
    Ok(page_names(&archive::open(path)?)?.len())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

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
}
