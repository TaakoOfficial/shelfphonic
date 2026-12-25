//! What the home page shows beyond the shelves: each person's choice of sections, and the
//! books picked for them from their own listening and reading. Everything here comes from this
//! server's catalogue, limited to what the viewer may see.
//! See docs/decisions/0038-home-and-recommendations.md.

use crate::db;
use crate::db::QueryBuilder;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, WorkSummary, push_scope};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use crate::podcasts::{self, EpisodeDetail};

/// Books shown in a row.
const ROW: usize = 18;
/// Of your books, the latest ones that recommendations are drawn from.
const SIGNALS: usize = 200;
/// Books recommended for the same reason, so that one author does not fill the row.
const PER_REASON: usize = 4;
const PEOPLE: usize = 8;
const EPISODES: i64 = 8;
/// An episode is new for this long.
const NEW_FOR_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SectionId {
    Continue,
    Collection,
    AlsoStarted,
    NextInSeries,
    Recommended,
    NewEpisodes,
    Favourites,
    Lists,
    RecentlyAdded,
    Shelves,
}

/// The default order.
const SECTIONS: [SectionId; 10] = [
    SectionId::Continue,
    SectionId::Collection,
    SectionId::AlsoStarted,
    SectionId::NextInSeries,
    SectionId::Recommended,
    SectionId::NewEpisodes,
    SectionId::RecentlyAdded,
    SectionId::Favourites,
    SectionId::Lists,
    SectionId::Shelves,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: SectionId,
    pub hidden: bool,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    /// Every section, in the order shown.
    pub sections: Vec<Section>,
}

/// Each known section once: those given in their order, then the rest, shown.
fn complete(given: impl IntoIterator<Item = Section>) -> Layout {
    let mut seen = HashSet::new();
    let mut sections: Vec<Section> = given.into_iter().filter(|s| seen.insert(s.id)).collect();
    sections
        .extend(SECTIONS.into_iter().filter(|id| !seen.contains(id)).map(|id| Section { id, hidden: false }));
    Layout { sections }
}

pub async fn layout(db: &Db, viewer: &Viewer) -> Result<Layout> {
    let saved: Option<String> = db::query_scalar("SELECT sections FROM home_layouts WHERE user_id = ?")
        .bind(&viewer.user_id)
        .fetch_optional(&db.read)
        .await?;
    // A section a newer version saved is passed over rather than losing the rest.
    let saved: Vec<serde_json::Value> =
        saved.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    Ok(complete(saved.into_iter().filter_map(|value| serde_json::from_value(value).ok())))
}

pub async fn save_layout(db: &Db, viewer: &Viewer, wanted: Layout) -> Result<Layout> {
    let distinct: HashSet<SectionId> = wanted.sections.iter().map(|s| s.id).collect();
    if distinct.len() != wanted.sections.len() {
        return Err(AppError::invalid("invalid_layout", "Each section can be listed once."));
    }
    let saved = complete(wanted.sections);
    db::query(
        "INSERT INTO home_layouts (user_id, sections, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET sections = excluded.sections, updated_at = excluded.updated_at",
    )
    .bind(&viewer.user_id)
    .bind(serde_json::to_string(&saved.sections).map_err(AppError::internal)?)
    .bind(now_ms())
    .execute(&db.write)
    .await?;
    Ok(saved)
}

pub async fn reset_layout(db: &Db, viewer: &Viewer) -> Result<Layout> {
    db::query("DELETE FROM home_layouts WHERE user_id = ?").bind(&viewer.user_id).execute(&db.write).await?;
    Ok(complete([]))
}

/// A book you have listened to or read some of.
#[derive(Debug)]
struct Mine {
    work_id: String,
    title: String,
    finished: bool,
    /// The editions you took up, which say whose voices you heard.
    editions: Vec<String>,
}

/// Your books that you may still see, the latest first.
async fn mine(db: &Db, viewer: &Viewer) -> Result<Vec<Mine>> {
    let mut query = QueryBuilder::new(
        "SELECT w.id, w.title, x.edition_id, x.finished FROM (
           SELECT edition_id, finished, updated_at FROM progress
           WHERE (position_ms > 0 OR finished) AND user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    query.push(
        " UNION ALL SELECT edition_id, finished, updated_at FROM reading
           WHERE (fraction > 0 OR finished) AND user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    query.push(") x JOIN editions e ON e.id = x.edition_id JOIN works w ON w.id = e.work_id WHERE 1 = 1");
    push_scope(&mut query, viewer);
    query.push(" ORDER BY x.updated_at DESC, w.id");
    let rows: Vec<(String, String, String, bool)> = query.build_query_as().fetch_all(&db.read).await?;

    let mut books: Vec<Mine> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for (work_id, title, edition, finished) in rows {
        let at = *places.entry(work_id.clone()).or_insert_with(|| {
            books.push(Mine { work_id, title, finished: false, editions: Vec::new() });
            books.len() - 1
        });
        books[at].finished |= finished;
        books[at].editions.push(edition);
    }
    Ok(books)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Trait {
    Series,
    Author,
    Narrator,
    Genre,
}

impl Trait {
    const ALL: [Self; 4] = [Self::Series, Self::Author, Self::Narrator, Self::Genre];

    /// How much sharing one says about whether you will like a book.
    fn weight(self) -> u32 {
        match self {
            Self::Series => 8,
            Self::Author => 4,
            Self::Narrator => 3,
            Self::Genre => 1,
        }
    }
}

/// The series, people or genres of the books named by `ids`, which are works, or editions for
/// narrators. Gives the book, the trait's id and its name. The caller has checked access.
async fn traits(db: &Db, kind: Trait, ids: &[&str]) -> Result<Vec<(String, String, String)>> {
    let sql = match kind {
        Trait::Series => {
            "SELECT x.work_id, t.id, t.name FROM work_series x JOIN series t ON t.id = x.series_id
             WHERE x.work_id IN (SELECT value FROM json_each(?))"
        }
        Trait::Author => {
            "SELECT x.work_id, t.id, t.name FROM work_authors x JOIN people t ON t.id = x.person_id
             WHERE x.work_id IN (SELECT value FROM json_each(?))"
        }
        Trait::Narrator => {
            "SELECT e.work_id, t.id, t.name FROM edition_narrators x JOIN people t ON t.id = x.person_id
             JOIN editions e ON e.id = x.edition_id
             WHERE x.edition_id IN (SELECT value FROM json_each(?))"
        }
        Trait::Genre => {
            "SELECT x.work_id, t.id, t.name FROM work_genres x JOIN genres t ON t.id = x.genre_id
             WHERE x.work_id IN (SELECT value FROM json_each(?))"
        }
    };
    let ids = serde_json::to_string(ids).map_err(AppError::internal)?;
    Ok(db::query_as(sql).bind(ids).fetch_all(&db.read).await?)
}

/// Which books that you may see and can open have one of these traits. Gives the book and the
/// trait's id, newest book first.
async fn holders(db: &Db, viewer: &Viewer, kind: Trait, ids: &[&str]) -> Result<Vec<(String, String)>> {
    let mut query = QueryBuilder::new(match kind {
        Trait::Series => {
            "SELECT w.id, x.series_id FROM work_series x JOIN works w ON w.id = x.work_id
             WHERE x.series_id IN (SELECT value FROM json_each("
        }
        Trait::Author => {
            "SELECT w.id, x.person_id FROM work_authors x JOIN works w ON w.id = x.work_id
             WHERE x.person_id IN (SELECT value FROM json_each("
        }
        Trait::Narrator => {
            "SELECT w.id, x.person_id FROM edition_narrators x
             JOIN editions n ON n.id = x.edition_id AND n.status = 'present'
             JOIN works w ON w.id = n.work_id
             WHERE x.person_id IN (SELECT value FROM json_each("
        }
        Trait::Genre => {
            "SELECT w.id, x.genre_id FROM work_genres x JOIN works w ON w.id = x.work_id
             WHERE x.genre_id IN (SELECT value FROM json_each("
        }
    });
    query.push_bind(serde_json::to_string(ids).map_err(AppError::internal)?).push("))");
    query.push(" AND EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.status = 'present')");
    push_scope(&mut query, viewer);
    query.push(" ORDER BY w.created_at DESC, w.id");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReasonKind {
    Series,
    Author,
    Narrator,
    Genre,
}

/// Why a book is suggested: what it has in common with one of yours.
#[derive(Debug, Serialize, ToSchema)]
pub struct Reason {
    pub kind: ReasonKind,
    /// The series, person or genre.
    pub id: String,
    pub name: String,
    /// The latest of your books that has it too.
    pub work_id: String,
    pub title: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Recommendation {
    pub work: WorkSummary,
    pub reason: Reason,
}

/// A trait of your books.
struct Liked<'a> {
    name: String,
    /// The latest of your books that has it.
    book: &'a Mine,
    books: HashSet<String>,
    /// A finished book counts twice as much as one only begun.
    strength: u32,
}

/// The traits of your latest books.
async fn liked<'a>(db: &Db, books: &'a [Mine], kind: Trait) -> Result<HashMap<String, Liked<'a>>> {
    let books = &books[..books.len().min(SIGNALS)];
    let ids: Vec<&str> = match kind {
        Trait::Narrator => books.iter().flat_map(|b| b.editions.iter().map(String::as_str)).collect(),
        _ => books.iter().map(|b| b.work_id.as_str()).collect(),
    };
    let order: HashMap<&str, usize> =
        books.iter().enumerate().map(|(i, b)| (b.work_id.as_str(), i)).collect();
    let mut rows = traits(db, kind, &ids).await?;
    rows.sort_by_key(|row| order.get(row.0.as_str()).copied());
    let mut found: HashMap<String, Liked<'a>> = HashMap::new();
    for (work, id, name) in rows {
        let Some(&at) = order.get(work.as_str()) else { continue };
        let book = &books[at];
        let entry =
            found.entry(id).or_insert_with(|| Liked { name, book, books: HashSet::new(), strength: 0 });
        if entry.books.insert(work) {
            entry.strength += if book.finished { 2 } else { 1 };
        }
    }
    Ok(found)
}

/// The books this person asked not to be recommended.
async fn dismissed_ids(db: &Db, viewer: &Viewer) -> Result<Vec<String>> {
    Ok(db::query_scalar(
        "SELECT work_id FROM dismissed_recommendations WHERE user_id = ?
         ORDER BY dismissed_at DESC, work_id",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?)
}

/// Those of them that you may still see, the latest first.
pub async fn dismissed(db: &Db, viewer: &Viewer) -> Result<Vec<WorkSummary>> {
    let ids = dismissed_ids(db, viewer).await?;
    catalog::works_by_ids(&db.read, viewer, &ids).await
}

/// Stops recommending a book to this person.
pub async fn dismiss(db: &Db, viewer: &Viewer, work_id: &str) -> Result<()> {
    // Only a book that may be seen, so that asking says nothing about others.
    if catalog::works_by_ids(&db.read, viewer, &[work_id.to_owned()]).await?.is_empty() {
        return Err(AppError::not_found("work_not_found", "That book does not exist."));
    }
    db::query(
        "INSERT INTO dismissed_recommendations (user_id, work_id, dismissed_at) VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id, work_id) DO NOTHING",
    )
    .bind(&viewer.user_id)
    .bind(work_id)
    .bind(now_ms())
    .execute(&db.write)
    .await?;
    Ok(())
}

/// Lets a book be recommended again. Nothing to undo is no error.
pub async fn restore(db: &Db, viewer: &Viewer, work_id: &str) -> Result<()> {
    db::query("DELETE FROM dismissed_recommendations WHERE user_id = ? AND work_id = ?")
        .bind(&viewer.user_id)
        .bind(work_id)
        .execute(&db.write)
        .await?;
    Ok(())
}

/// Books you have not started, ranked by what they share with the ones you have.
pub async fn recommendations(db: &Db, viewer: &Viewer) -> Result<Vec<Recommendation>> {
    let books = mine(db, viewer).await?;
    if books.is_empty() {
        return Ok(Vec::new());
    }
    let started: HashSet<&str> = books.iter().map(|b| b.work_id.as_str()).collect();
    // Left out before the rows are filled, so that another takes the place of each.
    let unwanted: HashSet<String> = dismissed_ids(db, viewer).await?.into_iter().collect();

    struct Candidate {
        score: u32,
        genres: u8,
        /// The weight of the best reason, and which it is.
        best: (u32, Trait, String),
    }
    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    // Where each was first met, which keeps newer books first among equals.
    let mut order: Vec<String> = Vec::new();
    let mut tastes = HashMap::new();
    for kind in Trait::ALL {
        let taste = liked(db, &books, kind).await?;
        let ids: Vec<&str> = taste.keys().map(String::as_str).collect();
        let mut seen = HashSet::new();
        for (work, id) in holders(db, viewer, kind, &ids).await? {
            if started.contains(work.as_str())
                || unwanted.contains(&work)
                || !seen.insert((work.clone(), id.clone()))
            {
                continue;
            }
            let Some(liked) = taste.get(&id) else { continue };
            let worth = kind.weight() * liked.strength.min(4);
            let candidate = candidates.entry(work.clone()).or_insert_with(|| {
                order.push(work);
                Candidate { score: 0, genres: 0, best: (0, kind, String::new()) }
            });
            // Books of many genres are not for that much the better.
            if kind == Trait::Genre {
                if candidate.genres == 2 {
                    continue;
                }
                candidate.genres += 1;
            }
            candidate.score += worth;
            let better = worth > candidate.best.0
                || (worth == candidate.best.0 && kind == candidate.best.1 && id < candidate.best.2);
            if better {
                candidate.best = (worth, kind, id);
            }
        }
        tastes.insert(kind, taste);
    }

    // Stable, so equals stay as they were met.
    order.sort_by_key(|work| std::cmp::Reverse(candidates[work].score));
    let mut used: HashMap<(Trait, &str), usize> = HashMap::new();
    let mut chosen = Vec::new();
    for work in &order {
        let (_, kind, id) = &candidates[work].best;
        let count = used.entry((*kind, id)).or_default();
        if *count < PER_REASON {
            *count += 1;
            chosen.push(work.clone());
            if chosen.len() == ROW {
                break;
            }
        }
    }

    Ok(catalog::works_by_ids(&db.read, viewer, &chosen)
        .await?
        .into_iter()
        .filter_map(|work| {
            let (_, kind, id) = &candidates.get(&work.id)?.best;
            let liked = tastes.get(kind)?.get(id)?;
            let reason = Reason {
                kind: match kind {
                    Trait::Series => ReasonKind::Series,
                    Trait::Author => ReasonKind::Author,
                    Trait::Narrator => ReasonKind::Narrator,
                    Trait::Genre => ReasonKind::Genre,
                },
                id: id.clone(),
                name: liked.name.clone(),
                work_id: liked.book.work_id.clone(),
                title: liked.book.title.clone(),
            };
            Some(Recommendation { work, reason })
        })
        .collect())
}

/// The first and last number a place in a series covers: "2.5", or "1-3" for three in one.
fn numbers(sequence: &str) -> Option<(f64, f64)> {
    fn leading(text: &str) -> Option<(f64, &str)> {
        let text = text.trim_start();
        let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
        Some((text[..end].parse().ok()?, &text[end..]))
    }
    let (first, rest) = leading(sequence)?;
    let last = rest.trim_start().strip_prefix('-').and_then(leading).map_or(first, |(n, _)| n);
    Some((first, last.max(first)))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeriesPlace {
    pub id: String,
    pub name: String,
    /// The number the book has in the series.
    pub sequence: String,
}

/// The book that follows the furthest one you have finished in a series.
#[derive(Debug, Serialize, ToSchema)]
pub struct NextInSeries {
    pub work: WorkSummary,
    pub series: SeriesPlace,
    /// The title of the book you finished.
    pub after: String,
}

/// For each series you are part way through and not in the middle of, the next book.
pub async fn next_in_series(db: &Db, viewer: &Viewer) -> Result<Vec<NextInSeries>> {
    let books = mine(db, viewer).await?;
    let started: HashMap<&str, (usize, &Mine)> =
        books.iter().enumerate().map(|(i, b)| (b.work_id.as_str(), (i, b))).collect();
    let finished: Vec<&str> = books.iter().filter(|b| b.finished).map(|b| b.work_id.as_str()).collect();
    let series: HashMap<String, String> =
        traits(db, Trait::Series, &finished).await?.into_iter().map(|row| (row.1, row.2)).collect();
    if series.is_empty() {
        return Ok(Vec::new());
    }

    // Every book of those series that you may see, whether or not it can be opened.
    let mut query = QueryBuilder::new(
        "SELECT x.series_id, w.id, w.title, x.sequence,
                EXISTS (SELECT 1 FROM editions e WHERE e.work_id = w.id AND e.status = 'present')
         FROM work_series x JOIN works w ON w.id = x.work_id
         WHERE x.series_id IN (SELECT value FROM json_each(",
    );
    let ids: Vec<&str> = series.keys().map(String::as_str).collect();
    query.push_bind(serde_json::to_string(&ids).map_err(AppError::internal)?).push("))");
    push_scope(&mut query, viewer);
    query.push(" ORDER BY x.sequence_sort NULLS FIRST, w.sort_title, w.id");
    type Row = (String, String, String, Option<String>, bool);
    let rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;
    let mut members: HashMap<&str, Vec<&Row>> = HashMap::new();
    for row in &rows {
        members.entry(&row.0).or_default().push(row);
    }

    // With how recently you were in the series, to order them by.
    let mut next: Vec<(usize, &str, &Row, &str)> = Vec::new();
    for (&id, members) in &members {
        let place = |row: &Row| row.3.as_deref().and_then(numbers);
        let Some((last, after)) = members
            .iter()
            .filter(|row| started.get(row.1.as_str()).is_some_and(|(_, b)| b.finished))
            .filter_map(|row| Some((place(row)?.1, row.2.as_str())))
            .max_by(|a, b| a.0.total_cmp(&b.0))
        else {
            continue;
        };
        let mut recent = usize::MAX;
        let mut busy = false;
        for row in members {
            if let Some((at, book)) = started.get(row.1.as_str()) {
                recent = recent.min(*at);
                // You are on your way through a later one already.
                busy |= !book.finished && place(row).is_none_or(|(first, _)| first > last);
            }
        }
        if busy {
            continue;
        }
        let following = members
            .iter()
            .filter(|row| row.4 && !started.contains_key(row.1.as_str()))
            .filter_map(|row| Some((place(row)?.0, *row)))
            .filter(|(first, _)| *first > last)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, row)) = following {
            next.push((recent, id, row, after));
        }
    }
    next.sort_by_key(|n| (n.0, n.1));
    let mut chosen = HashSet::new();
    next.retain(|n| chosen.insert(n.2.1.as_str()));
    next.truncate(ROW);

    let ids: Vec<String> = next.iter().map(|n| n.2.1.clone()).collect();
    let mut works: HashMap<String, WorkSummary> = catalog::works_by_ids(&db.read, viewer, &ids)
        .await?
        .into_iter()
        .map(|work| (work.id.clone(), work))
        .collect();
    Ok(next
        .into_iter()
        .filter_map(|(_, id, row, after)| {
            Some(NextInSeries {
                work: works.remove(&row.1)?,
                series: SeriesPlace {
                    id: id.to_owned(),
                    name: series.get(id)?.clone(),
                    sequence: row.3.clone()?,
                },
                after: after.to_owned(),
            })
        })
        .collect())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FavouritePerson {
    pub id: String,
    pub name: String,
    /// How many of their books you have started or finished.
    pub yours: usize,
    /// How many more of their books you can open and have not started.
    pub more: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Favourites {
    /// Those whose books you have taken up most.
    pub authors: Vec<FavouritePerson>,
    pub narrators: Vec<FavouritePerson>,
}

async fn favourite(db: &Db, viewer: &Viewer, books: &[Mine], kind: Trait) -> Result<Vec<FavouritePerson>> {
    let taste = liked(db, books, kind).await?;
    let mut people: Vec<(&String, &Liked<'_>)> = taste.iter().collect();
    people.sort_by(|a, b| {
        (b.1.books.len(), b.1.strength)
            .cmp(&(a.1.books.len(), a.1.strength))
            .then_with(|| a.1.name.cmp(&b.1.name))
            .then_with(|| a.0.cmp(b.0))
    });
    people.truncate(PEOPLE);
    let ids: Vec<&str> = people.iter().map(|p| p.0.as_str()).collect();
    let started: HashSet<&str> = books.iter().map(|b| b.work_id.as_str()).collect();
    let mut more: HashMap<String, HashSet<String>> = HashMap::new();
    for (work, id) in holders(db, viewer, kind, &ids).await? {
        if !started.contains(work.as_str()) {
            more.entry(id).or_default().insert(work);
        }
    }
    Ok(people
        .into_iter()
        .map(|(id, liked)| FavouritePerson {
            id: id.clone(),
            name: liked.name.clone(),
            yours: liked.books.len(),
            more: more.get(id).map_or(0, HashSet::len),
        })
        .collect())
}

pub async fn favourites(db: &Db, viewer: &Viewer) -> Result<Favourites> {
    let books = mine(db, viewer).await?;
    Ok(Favourites {
        authors: favourite(db, viewer, &books, Trait::Author).await?,
        narrators: favourite(db, viewer, &books, Trait::Narrator).await?,
    })
}

/// Episodes published lately that you have not started, newest first.
pub async fn new_episodes(db: &Db, viewer: &Viewer) -> Result<Vec<EpisodeDetail>> {
    let now = now_ms();
    let ids: Vec<String> = db::query_scalar(
        "SELECT e.id FROM episodes e
         WHERE e.published_at BETWEEN ?2 AND ?3 AND NOT EXISTS (
           SELECT 1 FROM episode_progress p WHERE p.episode_id = e.id AND p.user_id = ?1
             AND (p.position_ms > 0 OR p.finished))
         ORDER BY e.published_at DESC, e.id LIMIT ?4",
    )
    .bind(&viewer.user_id)
    .bind(now - NEW_FOR_MS)
    // A feed dated far ahead must not stay at the top for good.
    .bind(now + 24 * 60 * 60 * 1000)
    .bind(EPISODES)
    .fetch_all(&db.read)
    .await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let mut found = podcasts::episode(db, viewer, &id).await?;
        // Not shown in the list, and they can be long.
        found.notes.clear();
        out.push(found);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_in_a_series_are_numbers_or_ranges() {
        assert_eq!(numbers("2"), Some((2.0, 2.0)));
        assert_eq!(numbers(" 2.5"), Some((2.5, 2.5)));
        assert_eq!(numbers("1 - 3"), Some((1.0, 3.0)));
        assert_eq!(numbers("3-1"), Some((3.0, 3.0)));
        assert_eq!(numbers("prequel"), None);
        assert_eq!(numbers(""), None);
    }

    #[test]
    fn a_layout_holds_every_section_once() {
        let layout = complete([
            Section { id: SectionId::Lists, hidden: true },
            Section { id: SectionId::Lists, hidden: false },
        ]);
        assert_eq!(layout.sections.len(), SECTIONS.len());
        assert_eq!(layout.sections[0], Section { id: SectionId::Lists, hidden: true });
        assert_eq!(layout.sections[1].id, SectionId::Continue);
    }
}
