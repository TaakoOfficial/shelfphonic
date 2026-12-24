//! A Calibre library: `metadata.db` at the top, then `Author/Title (id)/` with one file per
//! format, `cover.jpg`, `metadata.opf` and perhaps a `data` folder of extra files. Each book
//! folder is one book. The database is not read; its presence says whose folders these are.

use std::collections::{BTreeMap, BTreeSet};

use shelfphonic_storage::ObjectMeta;

use super::{FileKind, FoundBook, FoundEdition, Sidecar, classify};
use crate::catalog::EditionKind;

const DATABASE: &str = "metadata.db";
const RECORD: &str = "metadata.opf";
const COVER: &str = "cover.jpg";

#[derive(Default)]
struct Book {
    editions: Vec<FoundEdition>,
    cover: Option<ObjectMeta>,
}

/// The path below the Calibre library that holds it, if one does.
fn below<'a>(path: &'a str, libraries: &BTreeSet<String>) -> Option<&'a str> {
    libraries.iter().find_map(|library| match library.as_str() {
        "" => Some(path),
        library => path.strip_prefix(library)?.strip_prefix('/'),
    })
}

/// Takes the books of any Calibre library out of a listing, and leaves the rest.
pub(super) fn take(objects: Vec<ObjectMeta>) -> (Vec<FoundBook>, Vec<ObjectMeta>) {
    let libraries: BTreeSet<String> =
        objects.iter().filter(|o| o.key.file_name() == DATABASE).map(|o| o.key.parent().to_owned()).collect();
    if libraries.is_empty() {
        return (Vec::new(), objects);
    }
    let records: BTreeMap<String, ObjectMeta> = objects
        .iter()
        .filter(|o| o.key.file_name() == RECORD)
        .filter(|o| below(o.key.parent(), &libraries).is_some_and(|dir| !dir.is_empty()))
        .map(|o| (o.key.parent().to_owned(), o.clone()))
        .collect();

    let mut books: BTreeMap<&str, Book> = BTreeMap::new();
    let mut rest = Vec::new();
    for object in objects {
        if let Some(path) = below(object.key.as_str(), &libraries) {
            let parts: Vec<&str> = path.split('/').collect();
            // Calibre's bin and notes, and the extra files it keeps with a book.
            if parts.iter().any(|p| p.starts_with('.')) || (parts.len() > 3 && parts[2] == "data") {
                continue;
            }
        }
        let Some((dir, _)) = records.get_key_value(object.key.parent()) else {
            rest.push(object);
            continue;
        };
        let kind = match classify(&object.key) {
            Some(FileKind::Audio) => EditionKind::Audiobook,
            Some(FileKind::Ebook) => EditionKind::Ebook,
            Some(FileKind::Image) if object.key.file_name() == COVER => {
                books.entry(dir).or_default().cover = Some(object);
                continue;
            }
            _ => continue,
        };
        let root = object.key.as_str().to_owned();
        books.entry(dir).or_default().editions.push(FoundEdition { root, kind, files: vec![object] });
    }

    let found = books
        .into_iter()
        .filter(|(_, book)| !book.editions.is_empty())
        .filter_map(|(dir, mut book)| {
            book.editions.sort_by(|a, b| a.root.cmp(&b.root));
            let opf = records.get(dir)?.clone();
            let seen = |meta: &ObjectMeta| format!("{}:{}", meta.size, meta.modified_ms);
            let cover = book.cover.as_ref().map(seen).unwrap_or_default();
            let stamp = format!("{}/{cover}", seen(&opf));
            Some(FoundBook {
                name_path: name_path(dir),
                editions: book.editions,
                images: book.cover.into_iter().map(|c| c.key).collect(),
                sidecar: Some(Sidecar { opf, stamp }),
            })
        })
        .collect();
    (found, rest)
}

/// `Author/Title`, without the number Calibre adds, which would otherwise pass for a year.
fn name_path(dir: &str) -> String {
    let mut parts = dir.rsplit('/');
    let leaf = parts.next().unwrap_or(dir);
    let title = leaf
        .strip_suffix(')')
        .and_then(|l| l.rsplit_once(" ("))
        .filter(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map_or(leaf, |(title, _)| title);
    match parts.next() {
        Some(author) => format!("{author}/{title}"),
        None => title.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use shelfphonic_storage::ObjectKey;

    use super::super::group;
    use super::*;

    fn listing(paths: &[&str]) -> Vec<ObjectMeta> {
        paths
            .iter()
            .map(|p| ObjectMeta { key: ObjectKey::new(*p).unwrap(), size: 1, modified_ms: 1 })
            .collect()
    }

    const BOOK: [&str; 8] = [
        "Jane Austen/Emma (1815)/Emma - Jane Austen.epub",
        "Jane Austen/Emma (1815)/Emma - Jane Austen.pdf",
        "Jane Austen/Emma (1815)/cover.jpg",
        "Jane Austen/Emma (1815)/metadata.opf",
        "Jane Austen/Emma (1815)/data/notes.pdf",
        "Jane Austen/Emma (1815)/data/scans/page.jpg",
        ".caltrash/b/3/Old - Someone.epub",
        "metadata_db_prefs_backup.json",
    ];

    #[test]
    fn each_book_folder_is_one_book() {
        for prefix in ["", "Ebooks/Calibre/"] {
            let mut paths: Vec<String> = BOOK.iter().map(|p| format!("{prefix}{p}")).collect();
            paths.push(format!("{prefix}metadata.db"));
            let books = group(listing(&paths.iter().map(String::as_str).collect::<Vec<_>>()));
            let [book] = books.as_slice() else { panic!("{books:#?}") };
            assert_eq!(book.name_path, "Jane Austen/Emma");
            assert_eq!(book.editions.len(), 2, "extra files and the bin are not editions");
            assert_eq!(book.images.len(), 1);
            assert_eq!(book.sidecar.as_ref().unwrap().stamp, "1:1/1:1");
        }
    }

    #[test]
    fn without_a_database_a_folder_is_read_as_usual() {
        let books = group(listing(&BOOK[..4]));
        assert!(books.iter().all(|b| b.sidecar.is_none()));
    }
}
