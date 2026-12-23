//! Finds the backup's books among the ones here.
//!
//! The folders above a library usually have different names on two servers, but the part
//! below stays the same. So a book is the same if one path ends with the other. Where that
//! leaves a choice, the way that fits most of the folder's books wins. Books that moved are
//! looked for by identifier or title, and then their length must agree too.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use shelfphonic_media::text::{asin, isbn, name_key};
use sqlx::{FromRow, SqliteConnection};

use super::source::{Item, millis};
use crate::error::Result;

#[derive(FromRow)]
struct Edition {
    id: String,
    work_id: String,
    library_id: String,
    library: String,
    location_id: String,
    root_path: String,
    title: String,
    duration_ms: Option<i64>,
    isbn: Option<String>,
    asin: Option<String>,
    present: bool,
}

pub enum Found {
    Nothing,
    Several,
    Edition { id: String, duration_ms: Option<i64>, same_length: bool },
}

pub struct Matches {
    found: Vec<Found>,
    /// Books found by path, for each folder and each location here.
    places: HashMap<String, HashMap<String, usize>>,
    /// For each library there, the one here that holds at least half its books: id and name.
    libraries: HashMap<String, (String, String)>,
}

impl Matches {
    pub fn of(&self, item: usize) -> &Found {
        &self.found[item]
    }
    pub fn places_of(&self, folder: &str) -> Vec<(String, usize)> {
        self.places.get(folder).into_iter().flatten().map(|(k, v)| (k.clone(), *v)).collect()
    }
    /// Strict, because access must not spread to a library over one stray book.
    pub fn library_of(&self, library: &str) -> Option<(&str, &str)> {
        self.libraries.get(library).map(|(id, name)| (id.as_str(), name.as_str()))
    }
}

/// The path itself, and what is left after each folder.
fn endings(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once(path).chain(path.match_indices('/').map(|(at, _)| &path[at + 1..]))
}

/// What one path has in front that the other lacks: folders to drop, folders to add.
fn difference<'a>(theirs: &'a str, ours: &'a str) -> (&'a str, &'a str) {
    let shared = theirs.len().min(ours.len());
    (&theirs[..theirs.len() - shared], &ours[..ours.len() - shared])
}

/// Two programs measure the same file a little differently.
fn lengths_agree(a: i64, b: i64) -> bool {
    a.abs_diff(b) <= (a.max(b).unsigned_abs() / 200).max(2000)
}

pub async fn find(conn: &mut SqliteConnection, items: &[Item]) -> Result<Matches> {
    let editions: Vec<Edition> = sqlx::query_as(
        "SELECT e.id, e.work_id, w.library_id, l.name AS library, e.location_id, e.root_path, w.title,
                e.duration_ms, e.isbn, e.asin, e.status = 'present' AS present
         FROM editions e JOIN works w ON w.id = e.work_id JOIN libraries l ON l.id = w.library_id
         WHERE e.kind = 'audiobook' ORDER BY e.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut authors: HashMap<String, HashSet<String>> = HashMap::new();
    for (work, name) in sqlx::query_as::<_, (String, String)>(
        "SELECT a.work_id, p.name FROM work_authors a JOIN people p ON p.id = a.person_id",
    )
    .fetch_all(conn)
    .await?
    {
        authors.entry(work).or_default().insert(name_key(&name));
    }
    Ok(Index::new(&editions, &authors).match_all(items))
}

struct Index<'a> {
    editions: &'a [Edition],
    authors: &'a HashMap<String, HashSet<String>>,
    by_path: HashMap<&'a str, Vec<usize>>,
    by_ending: HashMap<&'a str, Vec<usize>>,
    /// `asin:…`, `isbn:…` and `title:…`.
    by_name: HashMap<String, Vec<usize>>,
}

impl<'a> Index<'a> {
    fn new(editions: &'a [Edition], authors: &'a HashMap<String, HashSet<String>>) -> Self {
        let mut index = Self {
            editions,
            authors,
            by_path: HashMap::new(),
            by_ending: HashMap::new(),
            by_name: HashMap::new(),
        };
        for (i, edition) in editions.iter().enumerate() {
            index.by_path.entry(&edition.root_path).or_default().push(i);
            for ending in endings(&edition.root_path) {
                index.by_ending.entry(ending).or_default().push(i);
            }
            for name in names(&edition.title, edition.asin.as_deref(), edition.isbn.as_deref()) {
                index.by_name.entry(name).or_default().push(i);
            }
        }
        index
    }

    fn by_path(&self, path: &str) -> Vec<usize> {
        if path.is_empty() {
            return Vec::new();
        }
        let below = self.by_ending.get(path).into_iter().flatten();
        let above = endings(path).skip(1).filter_map(|e| self.by_path.get(e)).flatten();
        below.chain(above).copied().collect()
    }

    fn by_name(&self, item: &Item) -> Found {
        let length = millis(item.duration_s);
        let keys: HashSet<String> = item.authors.iter().map(|a| name_key(a)).collect();
        let mut fits = Vec::new();
        for name in names(&item.title, item.asin.as_deref(), item.isbn.as_deref()) {
            let by_title = name.starts_with("title:");
            for &i in self.by_name.get(&name).into_iter().flatten() {
                let edition = &self.editions[i];
                let same_length =
                    length > 0 && edition.duration_ms.is_some_and(|ours| lengths_agree(ours, length));
                let same_author =
                    self.authors.get(&edition.work_id).is_some_and(|theirs| !theirs.is_disjoint(&keys));
                if same_length && (same_author || !by_title) {
                    fits.push(i);
                }
            }
        }
        fits.sort_unstable();
        fits.dedup();
        if fits.iter().any(|i| self.editions[*i].present) {
            fits.retain(|i| self.editions[*i].present);
        }
        match fits[..] {
            [] => Found::Nothing,
            [only] => self.edition(only, true),
            _ => Found::Several,
        }
    }

    fn edition(&self, i: usize, same_length: bool) -> Found {
        let edition = &self.editions[i];
        Found::Edition { id: edition.id.clone(), duration_ms: edition.duration_ms, same_length }
    }

    fn match_all(&self, items: &[Item]) -> Matches {
        let candidates: Vec<Vec<usize>> = items
            .iter()
            .map(|item| if item.has_audio { self.by_path(&item.path) } else { Vec::new() })
            .collect();
        let mut votes: HashMap<(&str, &str, &str, &str), usize> = HashMap::new();
        for (item, candidates) in items.iter().zip(&candidates) {
            for &i in candidates {
                let edition = &self.editions[i];
                let (drop, add) = difference(&item.path, &edition.root_path);
                *votes.entry((&item.folder_id, &edition.location_id, drop, add)).or_default() += 1;
            }
        }
        let mut matches = Matches { found: Vec::new(), places: HashMap::new(), libraries: HashMap::new() };
        let mut libraries: HashMap<&str, HashMap<(&str, &str), usize>> = HashMap::new();
        for (item, candidates) in items.iter().zip(&candidates) {
            let length = millis(item.duration_s);
            let best = candidates
                .iter()
                .map(|&i| {
                    let edition = &self.editions[i];
                    let same = match edition.duration_ms {
                        Some(ours) if length > 0 => lengths_agree(ours, length),
                        _ => true,
                    };
                    let (drop, add) = difference(&item.path, &edition.root_path);
                    let votes = votes[&(item.folder_id.as_str(), edition.location_id.as_str(), drop, add)];
                    (same, votes, edition.present, Reverse(i))
                })
                .max();
            let found = match best {
                Some((true, _, _, Reverse(i))) => self.edition(i, true),
                _ if !item.has_audio => Found::Nothing,
                // The folder holds another recording now. The right one may be elsewhere.
                other => match (self.by_name(item), other) {
                    (Found::Nothing, Some((_, _, _, Reverse(i)))) => self.edition(i, false),
                    (found, _) => found,
                },
            };
            if let Some((true, _, _, Reverse(i))) = best {
                let edition = &self.editions[i];
                let places = matches.places.entry(item.folder_id.clone()).or_default();
                *places.entry(edition.location_id.clone()).or_default() += 1;
                let library = (edition.library_id.as_str(), edition.library.as_str());
                *libraries.entry(&item.library_id).or_default().entry(library).or_default() += 1;
            }
            matches.found.push(found);
        }
        for (theirs, ours) in libraries {
            let all = items.iter().filter(|i| i.library_id == theirs && i.has_audio).count();
            let most = ours.into_iter().max_by_key(|(library, books)| (*books, *library));
            if let Some(((id, name), books)) = most
                && books * 2 >= all
            {
                matches.libraries.insert(theirs.to_owned(), (id.to_owned(), name.to_owned()));
            }
        }
        matches
    }
}

fn names(title: &str, raw_asin: Option<&str>, raw_isbn: Option<&str>) -> Vec<String> {
    let title = name_key(title);
    [
        raw_asin.and_then(asin).map(|v| format!("asin:{v}")),
        raw_isbn.and_then(isbn).map(|v| format!("isbn:{v}")),
        (!title.is_empty()).then(|| format!("title:{title}")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edition(id: usize, location: &str, path: &str, title: &str, seconds: i64) -> Edition {
        Edition {
            id: id.to_string(),
            work_id: id.to_string(),
            library_id: format!("library of {location}"),
            library: location.to_owned(),
            location_id: location.to_owned(),
            root_path: path.to_owned(),
            title: title.to_owned(),
            duration_ms: Some(seconds * 1000),
            isbn: None,
            asin: None,
            present: true,
        }
    }

    fn item(path: &str, title: &str, seconds: f64) -> Item {
        Item {
            id: path.to_owned(),
            media_id: path.to_owned(),
            library_id: "L".to_owned(),
            folder_id: "F".to_owned(),
            path: path.to_owned(),
            title: title.to_owned(),
            duration_s: seconds,
            asin: None,
            isbn: None,
            has_audio: true,
            authors: vec!["Frank Herbert".to_owned()],
        }
    }

    /// Edition ids; "~" marks another length, "?" several, "-" none.
    fn matched(editions: &[Edition], items: &[Item]) -> (Vec<String>, Matches) {
        let authors = editions
            .iter()
            .map(|e| (e.work_id.clone(), HashSet::from([name_key("Frank Herbert")])))
            .collect();
        let matches = Index::new(editions, &authors).match_all(items);
        let ids = matches
            .found
            .iter()
            .map(|f| match f {
                Found::Edition { id, same_length: true, .. } => id.clone(),
                Found::Edition { id, .. } => format!("~{id}"),
                Found::Several => "?".to_owned(),
                Found::Nothing => "-".to_owned(),
            })
            .collect();
        (ids, matches)
    }

    #[test]
    fn folders_above_the_books_may_differ() {
        // Theirs is a level deeper for one half and a level shallower for the other.
        let editions =
            [edition(0, "A", "Herbert/Dune", "Dune", 100), edition(1, "B", "audio/King/It", "It", 100)];
        let items = [item("scifi/Herbert/Dune", "x", 100.0), item("King/It", "y", 101.0)];
        assert_eq!(matched(&editions, &items).0, ["0", "1"]);
    }

    #[test]
    fn the_way_that_fits_most_books_wins() {
        let editions = [
            edition(0, "A", "Copy/King/It", "It", 100),
            edition(1, "B", "King/It", "It", 100),
            edition(2, "B", "King/Cujo", "Cujo", 100),
        ];
        let items = [item("King/It", "It", 100.0), item("King/Cujo", "Cujo", 100.0)];
        let (ids, matches) = matched(&editions, &items);
        assert_eq!(ids, ["1", "2"]);
        assert_eq!(matches.places_of("F"), [("B".to_owned(), 2)]);
        assert_eq!(matches.library_of("L").unwrap().1, "B");
    }

    #[test]
    fn a_moved_book_is_found_by_name_if_its_length_agrees() {
        let editions = [
            edition(0, "A", "New/Dune", "Dune", 36_000),
            edition(1, "A", "Old/Dune Messiah", "Dune Messiah", 100),
            edition(2, "A", "1/Emma", "Emma", 500),
            edition(3, "A", "2/Emma", "Emma", 500),
        ];
        let items = [
            item("Old/Dune (1965)", "Dune", 36_010.0),
            item("Old/Dune (short)", "Dune", 20_000.0),
            item("Old/Dune Messiah", "Dune Messiah", 200.0),
            item("Austen/Emma!", "Emma", 500.0),
        ];
        let (ids, matches) = matched(&editions, &items);
        assert_eq!(ids, ["0", "-", "~1", "?"]);
        // No library is shared over books that were only found by name.
        assert!(matches.library_of("L").is_none());
    }

    #[test]
    fn part_of_a_folder_name_is_not_a_match() {
        let (ids, _) = matched(&[edition(0, "A", "Dune", "a", 9)], &[item("x/The Dune", "b", 9.0)]);
        assert_eq!(ids, ["-"]);
    }
}
