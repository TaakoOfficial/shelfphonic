//! Metadata guessed from folder and file names. Used only where tags are silent.

use crate::text::{clean, split_people, year};
use crate::{BookTags, SeriesTag};

/// Reads `Author/Series/Title` or `Author/Title`. `path` names the book itself: a
/// folder, or a file without its extension.
pub fn from_path(path: &str) -> BookTags {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let Some((&leaf, parents)) = parts.split_last() else {
        return BookTags::default();
    };
    let mut tags = parse_title(leaf);
    if let Some(author) = parents.first() {
        tags.authors = split_people(author);
    }
    if parents.len() >= 2 {
        let sequence = tags.series.take().and_then(|s| s.sequence);
        tags.series = clean(parents[parents.len() - 1]).map(|name| SeriesTag { name, sequence });
    } else {
        // A leading number means nothing without a series folder: put it back.
        if tags.series.take().is_some() {
            tags.title = strip_annotations(leaf).0;
        }
    }
    tags
}

/// Understands `Book 2 - Title (1999) {Narrator}`. A sequence is returned as a series
/// with an empty name, for the caller to complete.
fn parse_title(raw: &str) -> BookTags {
    let (title, narrators, published_year) = strip_annotations(raw);
    let mut tags = BookTags { narrators, published_year, ..BookTags::default() };
    let title = title.unwrap_or_else(|| raw.trim().to_owned());
    match split_sequence(&title) {
        Some((sequence, rest)) => {
            tags.series = Some(SeriesTag { name: String::new(), sequence: Some(sequence) });
            tags.title = clean(rest);
        }
        None => tags.title = clean(&title),
    }
    tags
}

fn strip_annotations(raw: &str) -> (Option<String>, Vec<String>, Option<i32>) {
    let mut text = raw.replace('_', " ");
    let mut narrators = Vec::new();
    let mut published = None;
    if let (Some(open), Some(close)) = (text.find('{'), text.rfind('}'))
        && open < close
    {
        narrators = split_people(&text[open + 1..close]);
        text.replace_range(open..=close, " ");
    }
    // "(1999)" is a year. Any other bracketed number is a catalogue id, as Calibre adds.
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let (Some(start), Some(end)) = (text.find(open), text.rfind(close))
            && start < end
        {
            let inner = text[start + 1..end].trim();
            if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
                published = published.or_else(|| (inner.len() == 4).then(|| year(inner)).flatten());
                text.replace_range(start..=end, " ");
            }
        }
    }
    if published.is_none()
        && let Some((head, rest)) = text.split_once(" - ")
        && head.trim().len() == 4
        && let Some(found) = year(head)
    {
        published = Some(found);
        text = rest.to_owned();
    }
    (clean(&text), narrators, published)
}

/// `Book 2 - Title`, `Vol. 2 - Title`, `2.5 - Title`, `02. Title`.
fn split_sequence(title: &str) -> Option<(String, &str)> {
    let lower = title.to_ascii_lowercase();
    let word =
        ["book ", "volume ", "vol. ", "vol "].into_iter().find(|w| lower.starts_with(w)).map_or(0, str::len);
    let rest = &title[word..];
    let number_len = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    let number = rest[..number_len].trim_end_matches('.');
    if number.is_empty() || number.parse::<f64>().is_err() || number.len() > 5 {
        return None;
    }
    let after = &rest[number_len..];
    let title = after
        .strip_prefix(" - ")
        .or_else(|| after.strip_prefix(": "))
        .or_else(|| rest[..number_len].ends_with('.').then_some(after))?;
    if title.trim().is_empty() {
        return None;
    }
    let trimmed = number.trim_start_matches('0');
    let sequence = match trimmed {
        "" => "0".to_owned(),
        t if t.starts_with('.') => format!("0{t}"),
        t => t.to_owned(),
    };
    Some((sequence, title))
}

/// `CD 1`, `Disc 02`, `Disk1`, `Part 3`: folders that split one book.
pub fn is_disc_folder(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    ["cd", "disc", "disk", "part"].into_iter().any(|prefix| {
        lower.strip_prefix(prefix).is_some_and(|rest| {
            let rest = rest.trim_matches([' ', '-', '_', '.']);
            !rest.is_empty() && rest.len() <= 3 && rest.chars().all(|c| c.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_series_title() {
        let tags = from_path("Terry Pratchett/Discworld/Book 05 - Sourcery (1988) {Nigel Planer}");
        assert_eq!(tags.title.as_deref(), Some("Sourcery"));
        assert_eq!(tags.authors, ["Terry Pratchett"]);
        assert_eq!(tags.narrators, ["Nigel Planer"]);
        assert_eq!(tags.published_year, Some(1988));
        let series = tags.series.unwrap();
        assert_eq!(series.name, "Discworld");
        assert_eq!(series.sequence.as_deref(), Some("5"));
    }

    #[test]
    fn numbers_in_titles_survive_without_a_series() {
        assert_eq!(from_path("Orwell/1984").title.as_deref(), Some("1984"));
        assert_eq!(from_path("Heller/22 - Catch").title.as_deref(), Some("22 - Catch"));
        assert_eq!(from_path("2001 - A Space Odyssey").published_year, Some(2001));
        assert_eq!(from_path("A/S/2.5 - Between").series.unwrap().sequence.as_deref(), Some("2.5"));
        assert_eq!(from_path("A/Emma (42)").title.as_deref(), Some("Emma"));
        assert_eq!(from_path("A/S/1984").title.as_deref(), Some("1984"));
    }

    #[test]
    fn odd_input_does_not_panic() {
        for path in ["", "/", "{", "}{", ")(", "A/{}", "é - ü", "Book ", "A/B/....", "A/B/Vol 1 - "] {
            from_path(path);
        }
    }

    #[test]
    fn disc_folders() {
        for yes in ["CD 1", "Disc 02", "disk1", "Part 3", "CD-12"] {
            assert!(is_disc_folder(yes), "{yes}");
        }
        for no in ["Part of Me", "CD", "Discworld", "Disc 1 - Intro"] {
            assert!(!is_disc_folder(no), "{no}");
        }
    }
}
