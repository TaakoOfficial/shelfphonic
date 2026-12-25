//! Turning what someone typed into a full-text query, and correcting it when it finds
//! little. Words are compared with the words the index holds, not with every book, which
//! is what keeps this fast in a large library.

use crate::db;
use crate::db::{Pool, QueryBuilder};
use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use futures::TryStreamExt;
use shelfphonic_media::text;
use tokio::sync::Semaphore;

use crate::auth::Viewer;
use crate::error::{AppError, Result};

/// With at least this many exact matches, close spellings are not looked for.
pub(crate) const ENOUGH: i64 = 5;

/// Corrections read every word in the index, so only a few run at once.
static LOOKUPS: Semaphore = Semaphore::const_new(2);

const MAX_WORDS: usize = 12;
/// Words past this many are searched for as typed.
const MAX_CORRECTED: usize = 6;
const CHOICES: usize = 8;
/// Spellings tried against what a limited account may see, to find its choices.
const CONSIDERED: usize = 40;

/// Who has a correction running or waiting.
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// One correction at a time for each person, so nobody holds up everyone else's.
struct Turn(String);

impl Turn {
    fn take(person: &str) -> Option<Self> {
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        busy.get_or_insert_default().insert(person.to_owned()).then(|| Self(person.to_owned()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        busy.get_or_insert_default().remove(&self.0);
    }
}

/// One search, written for SQLite's full-text index and for PostgreSQL's.
#[derive(Clone, Debug)]
pub(crate) struct Expression {
    fts5: String,
    tsquery: String,
}

/// Keeps the rows of a joined `works_fts` that match.
pub(crate) fn push_match(query: &mut QueryBuilder, expression: &Expression) {
    query.push_either("works_fts MATCH ", "works_fts.doc @@ CAST(");
    query.push_bind_either(expression.fts5.clone(), expression.tsquery.clone());
    query.push_either("", " AS tsquery)");
}

/// How well a row of `works_fts` matches, lower being better. The title counts for most,
/// then the people, the series and the rest.
pub(crate) fn push_rank(query: &mut QueryBuilder, expression: &Expression) {
    query.push_either(
        "bm25(works_fts, 10.0, 6.0, 4.0, 1.0)",
        "-ts_rank(CAST('{0.1,0.4,0.6,1.0}' AS real[]), works_fts.doc, CAST(",
    );
    query.push_bind_postgres(expression.tsquery.clone());
    query.push_either("", " AS tsquery), 1)");
}

/// Words as PostgreSQL's index holds them: lower case, without accents, letters and digits.
pub(crate) fn tokens(input: &str) -> impl Iterator<Item = String> {
    let folded = text::fold(input);
    let split: Vec<String> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        // PostgreSQL refuses very long words.
        .map(|w| w.chars().take(200).collect())
        .collect();
    split.into_iter()
}

/// Words beginning with each of the words in `input`, as a `tsquery`.
fn beginning_with(input: &str) -> String {
    let words: Vec<String> = tokens(input).take(MAX_WORDS).map(|w| format!("'{w}':*")).collect();
    words.join(" & ")
}

/// Whether any book the viewer may see has this word.
async fn seen_by(pool: &Pool, viewer: &Viewer, term: &Expression) -> Result<bool> {
    let mut query = QueryBuilder::new(
        "SELECT CAST(1 AS BIGINT) FROM works_fts JOIN works w ON w.seq = works_fts.rowid WHERE ",
    );
    push_match(&mut query, term);
    super::push_scope(&mut query, viewer);
    query.push(" LIMIT 1");
    let found: Option<i64> = query.build_query_scalar().fetch_optional(pool).await?;
    Ok(found.is_some())
}

fn words(input: &str) -> impl Iterator<Item = &str> {
    input.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(MAX_WORDS)
}

/// Turns free text into a search. Each word is quoted, so nothing the user types is read
/// as query syntax.
pub(crate) fn expression(input: &str) -> Option<Expression> {
    let words: Vec<String> = words(input).map(|w| format!("\"{w}\"*")).collect();
    (!words.is_empty()).then(|| Expression { fts5: words.join(" "), tsquery: beginning_with(input) })
}

/// As the index stores words: lower case without accents.
fn fold(word: &str) -> Vec<char> {
    text::fold(word).chars().collect()
}

/// How many mistakes a word of this length may hold. Short words have too many
/// neighbours, and numbers are identifiers, where a near miss is another book.
fn allowed(word: &[char]) -> usize {
    match word.len() {
        _ if word.iter().any(char::is_ascii_digit) => 0,
        0..=3 | 33.. => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// The number of letters to add, drop, change or swap with a neighbour to get from `a`
/// to `b`, if it is at most `limit`.
fn distance(a: &[char], b: &[char], limit: usize, rows: &mut [Vec<usize>; 3]) -> Option<usize> {
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let [older, previous, current] = rows;
    previous.clear();
    previous.extend(0..=b.len());
    older.clone_from(previous);
    for i in 1..=a.len() {
        current.clear();
        current.push(i);
        let mut best = i;
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            let mut cost = (previous[j - 1] + change).min(previous[j] + 1).min(current[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cost = cost.min(older[j - 2] + 1);
            }
            current.push(cost);
            best = best.min(cost);
        }
        if best > limit {
            return None;
        }
        std::mem::swap(older, previous);
        std::mem::swap(previous, current);
    }
    previous.last().copied().filter(|d| *d <= limit)
}

struct Word {
    typed: String,
    folded: Vec<char>,
    limit: usize,
    /// Books with exactly this word.
    books: i64,
    /// Whether the index has a longer word beginning with it.
    begins_one: bool,
    /// Distance, books, spelling.
    close: Vec<(usize, i64, String)>,
}

/// Whether enough books have this word that it is surely meant, or it is the start of a
/// longer one that someone may still be typing.
async fn spelled_right(pool: &Pool, word: &[char]) -> Result<bool> {
    let word: String = word.iter().collect();
    // The index's words are in order, so this one, or the first to begin with it, is here.
    let next: Option<(String, i64)> =
        db::query_as("SELECT term, doc FROM works_terms WHERE term >= ? ORDER BY term LIMIT 1")
            .bind(&word)
            .fetch_optional(pool)
            .await?;
    Ok(next.is_some_and(|(term, books)| if term == word { books >= ENOUGH } else { term.starts_with(&word) }))
}

/// An expression that also matches close spellings of the words typed, or None if there
/// are none to add. When something was already found, only words that look misspelled are
/// corrected: ones the index doesn't have, or has far less often than a near neighbour.
pub(crate) async fn wider(
    pool: &Pool,
    viewer: &Viewer,
    input: &str,
    nothing_found: bool,
) -> Result<Option<Expression>> {
    let mut words: Vec<Word> = words(input)
        .enumerate()
        .map(|(i, typed)| {
            let folded = fold(typed);
            let limit = if i < MAX_CORRECTED { allowed(&folded) } else { 0 };
            let typed = typed.to_owned();
            Word { typed, folded, limit, books: 0, begins_one: false, close: Vec::new() }
        })
        .collect();
    if !nothing_found {
        // Cheap to check, and spares reading the index's words for a search spelled right.
        for word in words.iter_mut().filter(|w| w.limit > 0) {
            if spelled_right(pool, &word.folded).await? {
                word.limit = 0;
            }
        }
    }
    let corrected = || words.iter().filter(|w| w.limit > 0);
    let Some(shortest) = corrected().map(|w| w.folded.len() - w.limit).min() else {
        return Ok(None);
    };
    let longest = corrected().map(|w| w.folded.len() + w.limit).max().unwrap_or(shortest);

    let Some(_mine) = Turn::take(&viewer.user_id) else { return Ok(None) };
    let _turn = LOOKUPS.acquire().await.map_err(AppError::internal)?;
    let mut terms = db::query_as::<(String, i64)>(
        // Longer words are read too, to tell a half-typed word from a misspelled one. Words
        // with digits, mostly ISBNs, are never corrected, so they needn't leave the database.
        db::either(
            "SELECT term, doc FROM works_terms WHERE length(term) >= ? AND term NOT GLOB '*[0-9]*'",
            "SELECT term, doc FROM works_terms WHERE length(term) >= ? AND term !~ '[0-9]'",
        ),
    )
    .bind(shortest as i64)
    .fetch(pool);
    let mut rows = [Vec::new(), Vec::new(), Vec::new()];
    let mut letters = Vec::new();
    while let Some((term, books)) = terms.try_next().await? {
        letters.clear();
        letters.extend(term.chars());
        for word in words.iter_mut().filter(|w| w.limit > 0) {
            if letters.starts_with(&word.folded) {
                if letters.len() == word.folded.len() {
                    word.books = books;
                } else {
                    word.begins_one = true;
                }
            } else if letters.len() <= longest
                && let Some(d) = distance(&word.folded, &letters, word.limit, &mut rows)
            {
                word.close.push((d, books, term.clone()));
            }
        }
    }

    let mut added = false;
    let mut parts = Vec::new();
    let mut ts_parts = Vec::new();
    for mut word in words {
        if !nothing_found {
            if word.books > 0 {
                let common = (word.books * 10).max(ENOUGH);
                word.close.retain(|c| c.1 >= common);
            } else if word.begins_one {
                word.close.clear();
            }
        }
        word.close.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then_with(|| a.2.cmp(&b.2)));
        let mut choices = vec![format!("\"{}\"*", word.typed)];
        let mut ts_choices = vec![format!("({})", beginning_with(&word.typed))];
        for (_, _, term) in word.close.iter().take(CONSIDERED) {
            // Terms come from the index's tokenizer, which leaves no quotes in them.
            let term = Expression {
                fts5: format!("\"{}\"", term.replace('"', "")),
                tsquery: format!("'{}'", term.replace(['\'', '\\'], "")),
            };
            // Words from books the viewer can't see must not crowd out those they can.
            if viewer.sees_every_book() || seen_by(pool, viewer, &term).await? {
                choices.push(term.fts5);
                ts_choices.push(term.tsquery);
            }
            if choices.len() > CHOICES {
                break;
            }
        }
        added |= choices.len() > 1;
        parts.push(format!("({})", choices.join(" OR ")));
        ts_parts.push(format!("({})", ts_choices.join(" | ")));
    }
    Ok(added.then(|| Expression { fts5: parts.join(" AND "), tsquery: ts_parts.join(" & ") }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(a: &str, b: &str, limit: usize) -> Option<usize> {
        distance(&fold(a), &fold(b), limit, &mut [Vec::new(), Vec::new(), Vec::new()])
    }

    #[test]
    fn search_text_is_never_query_syntax() {
        let both = |input| expression(input).map(|e| (e.fts5, e.tsquery));
        let written = |fts5: &str, tsquery: &str| Some((fts5.to_owned(), tsquery.to_owned()));
        assert_eq!(both("le guin"), written("\"le\"* \"guin\"*", "'le':* & 'guin':*"));
        assert_eq!(
            both("a\" OR title:*"),
            written("\"a\"* \"OR\"* \"title\"*", "'a':* & 'or':* & 'title':*"),
        );
        assert_eq!(both("Émile's"), written("\"Émile\"* \"s\"*", "'emile':* & 's':*"));
        assert_eq!(both("\"*()"), None);
    }

    #[test]
    fn mistakes_are_counted() {
        assert_eq!(apart("tolkein", "tolkien", 1), Some(1), "swapped letters are one mistake");
        assert_eq!(apart("hobit", "hobbit", 1), Some(1));
        assert_eq!(apart("Émile", "emile", 1), Some(0));
        assert_eq!(apart("kitten", "sitting", 3), Some(3));
        assert_eq!(apart("kitten", "sitting", 2), None);
        assert_eq!(apart("ca", "abc", 3), Some(3));
        assert_eq!(apart("dune", "dune messiah", 2), None);
    }

    #[test]
    fn short_words_and_numbers_stay_as_typed() {
        assert_eq!(allowed(&fold("the")), 0);
        assert_eq!(allowed(&fold("9780306406157")), 0);
        assert_eq!(allowed(&fold("dune")), 1);
        assert_eq!(allowed(&fold("sanderson")), 2);
    }
}
