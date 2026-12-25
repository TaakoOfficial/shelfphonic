//! Decides which files form one edition and which editions form one book.

use std::collections::{BTreeMap, BTreeSet};

use shelfphonic_media::naming::is_disc_folder;
use shelfphonic_media::text::{name_key, natural_cmp};
use shelfphonic_storage::{ObjectKey, ObjectMeta};

use crate::catalog::EditionKind;

#[derive(Debug, Clone)]
pub struct FoundEdition {
    /// The folder or file that identifies this edition within its location.
    pub root: String,
    pub kind: EditionKind,
    pub files: Vec<ObjectMeta>,
}

#[derive(Debug, Clone)]
pub struct FoundBook {
    /// Used to guess metadata: `Author/Series/Title`.
    pub name_path: String,
    pub editions: Vec<FoundEdition>,
    /// Artwork beside the book, best first.
    pub images: Vec<ObjectKey>,
    /// Calibre's record of the book, when the folder is part of a Calibre library.
    pub sidecar: Option<Sidecar>,
}

#[derive(Debug, Clone)]
pub struct Sidecar {
    /// The `metadata.opf` beside the book.
    pub opf: ObjectMeta,
    /// Changes when the record or the cover does, which need not touch the book's files.
    pub stamp: String,
}

mod calibre;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Audio,
    Ebook,
    Image,
}

/// What a file is, by its name. A FictionBook in a ZIP, `book.fb2.zip` or `book.fbz`, is `fbz`:
/// any other ZIP is no book.
pub(crate) fn format_of(key: &ObjectKey) -> Option<String> {
    let zipped = key.file_name().to_ascii_lowercase().ends_with(".fb2.zip");
    if zipped { Some("fbz".into()) } else { key.extension() }
}

fn classify(key: &ObjectKey) -> Option<FileKind> {
    Some(match format_of(key)?.as_str() {
        "m4b" | "m4a" | "mp3" | "flac" | "aac" | "ogg" | "opus" | "wav" | "wma" => FileKind::Audio,
        "epub" | "kepub" | "pdf" | "mobi" | "azw3" | "fb2" | "fbz" | "cbz" | "cbr" | "cb7" => FileKind::Ebook,
        "jpg" | "jpeg" | "png" | "webp" => FileKind::Image,
        _ => return None,
    })
}

pub fn is_media(key: &ObjectKey) -> bool {
    matches!(classify(key), Some(FileKind::Audio | FileKind::Ebook))
}

#[derive(Default)]
struct Folder {
    audio: Vec<ObjectMeta>,
    ebooks: Vec<ObjectMeta>,
    images: Vec<ObjectKey>,
}

/// File name without its extension, treating `.kepub.epub` and `.fb2.zip` as one.
fn stem(key: &ObjectKey) -> &str {
    let name = key.file_name();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    if format_of(key).as_deref() == Some("fbz")
        && let Some((book, inner)) = stem.rsplit_once('.')
        && inner.eq_ignore_ascii_case("fb2")
    {
        return book;
    }
    stem.strip_suffix(".kepub").unwrap_or(stem)
}

pub fn group(objects: Vec<ObjectMeta>) -> Vec<FoundBook> {
    let (calibre, objects) = calibre::take(objects);
    let mut folders: BTreeMap<String, Folder> = BTreeMap::new();
    for object in objects {
        let Some(kind) = classify(&object.key) else { continue };
        let parent = object.key.parent();
        // "Book/CD 1/01.mp3" belongs to "Book".
        let dir = match parent.rsplit_once('/') {
            Some((above, leaf)) if kind != FileKind::Ebook && is_disc_folder(leaf) => above,
            _ => parent,
        };
        let folder = folders.entry(dir.to_owned()).or_default();
        match kind {
            FileKind::Audio => folder.audio.push(object),
            FileKind::Ebook => folder.ebooks.push(object),
            FileKind::Image => folder.images.push(object.key),
        }
    }
    let ordinary = folders.into_iter().flat_map(|(dir, folder)| group_folder(&dir, folder));
    ordinary.chain(calibre).collect()
}

fn group_folder(dir: &str, mut folder: Folder) -> Vec<FoundBook> {
    folder.audio.sort_by(|a, b| natural_cmp(a.key.as_str(), b.key.as_str()));
    let single =
        |file: ObjectMeta, kind| FoundEdition { root: file.key.as_str().to_owned(), kind, files: vec![file] };

    let one_audiobook = !folder.audio.is_empty() && !dir.is_empty() && !holds_separate_books(&folder.audio);
    if one_audiobook {
        // PDFs beside an audiobook are its companions. Two different ebooks are not.
        let titles: BTreeSet<String> = folder
            .ebooks
            .iter()
            .filter(|f| f.key.extension().as_deref() != Some("pdf"))
            .map(|f| stem(&f.key).to_lowercase())
            .collect();
        let companions = if titles.len() <= 1 { std::mem::take(&mut folder.ebooks) } else { Vec::new() };
        let mut editions = vec![FoundEdition {
            root: dir.to_owned(),
            kind: EditionKind::Audiobook,
            files: std::mem::take(&mut folder.audio),
        }];
        editions.extend(companions.into_iter().map(|f| single(f, EditionKind::Ebook)));
        let mut books = vec![FoundBook {
            name_path: dir.to_owned(),
            editions,
            images: ranked_images(&folder.images, None),
            sidecar: None,
        }];
        books.extend(by_stem(dir, folder, false));
        return books;
    }
    by_stem(dir, folder, true)
}

/// Every distinct file name is a book; the same name in several formats is one book.
fn by_stem(dir: &str, folder: Folder, owns_images: bool) -> Vec<FoundBook> {
    let mut books: BTreeMap<String, (String, Vec<FoundEdition>)> = BTreeMap::new();
    let audio = folder.audio.into_iter().map(|f| (f, EditionKind::Audiobook));
    let ebooks = folder.ebooks.into_iter().map(|f| (f, EditionKind::Ebook));
    for (file, kind) in audio.chain(ebooks) {
        let stem = stem(&file.key).to_owned();
        let book = books.entry(stem.to_lowercase()).or_insert_with(|| (stem, Vec::new()));
        book.1.push(FoundEdition { root: file.key.as_str().to_owned(), kind, files: vec![file] });
    }
    let alone = owns_images && books.len() == 1 && !dir.is_empty();
    books
        .into_values()
        .map(|(stem, editions)| {
            let name_path = if alone && folder_names_book(dir, &stem) {
                dir.to_owned()
            } else if dir.is_empty() {
                stem.clone()
            } else {
                format!("{dir}/{stem}")
            };
            let images = ranked_images(&folder.images, (!alone).then_some(stem.as_str()));
            FoundBook { name_path, editions, images, sidecar: None }
        })
        .collect()
}

/// `Emma (42)/Emma - Jane Austen.epub`: the folder is the book.
/// `Discworld/Sourcery.epub`: the folder is not.
fn folder_names_book(dir: &str, stem: &str) -> bool {
    let leaf = dir.rsplit('/').next().unwrap_or(dir);
    let leaf = name_key(
        leaf.split([' ', '_'])
            .take_while(|w| !w.starts_with(['(', '[']))
            .collect::<Vec<_>>()
            .join(" ")
            .as_str(),
    );
    let stem = name_key(stem);
    !leaf.is_empty() && dir.contains('/') && (stem.contains(&leaf) || leaf.contains(&stem))
}

/// Several M4B files whose names carry no track numbers are several books.
fn holds_separate_books(files: &[ObjectMeta]) -> bool {
    if files.len() < 2 || files.iter().any(|f| f.key.extension().as_deref() != Some("m4b")) {
        return false;
    }
    let numbered = |s: &str| {
        let s = s.trim();
        s.starts_with(|c: char| c.is_ascii_digit()) || s.ends_with(|c: char| c.is_ascii_digit())
    };
    !files.iter().all(|f| numbered(stem(&f.key)))
}

/// With `only_named`, an image must share the book's file name, because the folder holds
/// other books too.
fn ranked_images(images: &[ObjectKey], only_named: Option<&str>) -> Vec<ObjectKey> {
    let rank = |key: &ObjectKey| {
        let stem = stem(key).to_lowercase();
        if let Some(name) = only_named {
            return (stem == name.to_lowercase()).then_some(0);
        }
        match stem.as_str() {
            "cover" => Some(0),
            "folder" | "front" => Some(1),
            _ if images.len() == 1 => Some(2),
            _ => None,
        }
    };
    let mut ranked: Vec<_> = images.iter().filter_map(|k| Some((rank(k)?, k.clone()))).collect();
    ranked.sort();
    ranked.into_iter().map(|(_, key)| key).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn books(paths: &[&str]) -> Vec<(String, Vec<(String, usize)>)> {
        let objects = paths
            .iter()
            .map(|p| ObjectMeta { key: ObjectKey::new(*p).unwrap(), size: 1, modified_ms: 1 })
            .collect();
        group(objects)
            .into_iter()
            .map(|b| {
                let editions = b.editions.into_iter().map(|e| (e.root, e.files.len())).collect();
                (b.name_path, editions)
            })
            .collect()
    }

    fn expect(paths: &[&str], expected: &[(&str, &[(&str, usize)])]) {
        let expected: Vec<_> = expected
            .iter()
            .map(|(name, e)| {
                ((*name).to_owned(), e.iter().map(|(r, n)| ((*r).to_owned(), *n)).collect::<Vec<_>>())
            })
            .collect();
        assert_eq!(books(paths), expected);
    }

    #[test]
    fn a_folder_of_tracks_is_one_book() {
        expect(&["A/B/01.mp3", "A/B/02.mp3", "A/B/notes.txt"], &[("A/B", &[("A/B", 2)])]);
        expect(&["A/B/CD 1/01.mp3", "A/B/CD 2/01.mp3"], &[("A/B", &[("A/B", 2)])]);
    }

    #[test]
    fn unnumbered_m4b_files_are_separate_books() {
        expect(
            &["Herbert/Dune.m4b", "Herbert/Dune Messiah.m4b"],
            &[
                ("Herbert/Dune", &[("Herbert/Dune.m4b", 1)]),
                ("Herbert/Dune Messiah", &[("Herbert/Dune Messiah.m4b", 1)]),
            ],
        );
        expect(
            &["Herbert/Dune/Dune Part 1.m4b", "Herbert/Dune/Dune Part 2.m4b"],
            &[("Herbert/Dune", &[("Herbert/Dune", 2)])],
        );
    }

    #[test]
    fn loose_files_at_the_root_stand_alone() {
        expect(&["a.mp3", "b.mp3"], &[("a", &[("a.mp3", 1)]), ("b", &[("b.mp3", 1)])]);
    }

    #[test]
    fn formats_of_one_book_are_editions() {
        expect(
            &["Austen/Emma (42)/Emma - Jane Austen.epub", "Austen/Emma (42)/Emma - Jane Austen.pdf"],
            &[(
                "Austen/Emma (42)",
                &[
                    ("Austen/Emma (42)/Emma - Jane Austen.epub", 1),
                    ("Austen/Emma (42)/Emma - Jane Austen.pdf", 1),
                ],
            )],
        );
        expect(
            &["A/B/01.mp3", "A/B/B.epub", "A/B/maps.pdf"],
            &[("A/B", &[("A/B", 1), ("A/B/B.epub", 1), ("A/B/maps.pdf", 1)])],
        );
    }

    #[test]
    fn different_ebooks_are_never_joined() {
        expect(&["A/x.epub", "A/y.epub"], &[("A/x", &[("A/x.epub", 1)]), ("A/y", &[("A/y.epub", 1)])]);
        assert_eq!(books(&["A/B/01.mp3", "A/B/x.epub", "A/B/y.epub"]).len(), 3);
    }

    #[test]
    fn a_series_folder_does_not_name_its_only_book() {
        expect(
            &["Pratchett/Discworld/Sourcery.epub"],
            &[("Pratchett/Discworld/Sourcery", &[("Pratchett/Discworld/Sourcery.epub", 1)])],
        );
    }
}
