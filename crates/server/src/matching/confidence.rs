//! When a match is sure enough to use without anybody looking. Strict on purpose: a book
//! left for review costs a click, and a wrong one costs the person's trust in the library.

use shelfphonic_media::text::fold;

use crate::metadata::Match;

/// What the library already says about a book.
#[derive(Debug, Default)]
pub struct Known<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub authors: &'a [String],
    pub published_year: Option<i64>,
}

/// Lower case without accents, punctuation or extra space.
pub fn title_key(text: &str) -> String {
    fold(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// "Shelley, Mary" is Mary Shelley. No other reordering, and no initials filled in.
fn person(name: &str) -> String {
    match name.split_once(',') {
        Some((last, first)) => title_key(&format!("{first} {last}")),
        None => title_key(name),
    }
}

/// Whether two names are the same person's, however each is ordered.
pub fn same_person(a: &str, b: &str) -> bool {
    person(a) == person(b)
}

fn joined(title: &str, subtitle: Option<&str>) -> String {
    title_key(&format!("{title} {}", subtitle.unwrap_or_default()))
}

fn same_book(known: &Known, found: &Match) -> bool {
    let title = title_key(known.title);
    if title.is_empty() {
        return false;
    }
    let subtitles_agree = match (known.subtitle, found.subtitle.as_deref()) {
        (Some(a), Some(b)) => title_key(a) == title_key(b),
        _ => true,
    };
    let titles_agree = (title == title_key(&found.title) && subtitles_agree)
        || joined(known.title, known.subtitle) == joined(&found.title, found.subtitle.as_deref());
    let found_people: Vec<String> = found.authors.iter().map(|a| person(a)).collect();
    titles_agree && !known.authors.is_empty() && {
        let ours: Vec<String> = known.authors.iter().map(|a| person(a)).collect();
        // Exactly the same people: one more may mean an adaptation or an illustrated edition.
        ours.iter().all(|a| found_people.contains(a)) && found_people.iter().all(|a| ours.contains(a))
    }
}

/// The one match that is certainly this book, if there is exactly one. The title and every
/// author must be the same, no other result may also fit, and a book can't have been first
/// published after the year the library already gives it.
pub fn certain(known: &Known, found: &[Match]) -> Option<usize> {
    let mut fitting = found.iter().enumerate().filter(|(_, m)| same_book(known, m));
    let (index, only) = fitting.next()?;
    let later = matches!((known.published_year, only.published_year), (Some(a), Some(b)) if b > a);
    (fitting.next().is_none() && !later).then_some(index)
}

/// The result to show for review: the certain one, else one with the same title, else the
/// first, which is what Open Library ranks highest.
pub fn best(known: &Known, found: &[Match]) -> Option<usize> {
    certain(known, found)
        .or_else(|| found.iter().position(|m| same_book(known, m)))
        .or_else(|| found.iter().position(|m| title_key(&m.title) == title_key(known.title)))
        .or_else(|| (!found.is_empty()).then_some(0))
}

/// The strictest age among the results that are this book, with the words it came from.
pub fn suggested_age<'a>(known: &Known, found: &'a [Match]) -> Option<(i64, &'a str)> {
    found
        .iter()
        .filter(|m| same_book(known, m))
        .filter_map(|m| Some((m.age_rating?, m.age_statement.as_deref().unwrap_or_default())))
        .max_by_key(|(age, _)| *age)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(title: &str, subtitle: Option<&str>, authors: &[&str], year: Option<i64>) -> Match {
        Match {
            source: Default::default(),
            id: "OL1W".into(),
            title: title.into(),
            subtitle: subtitle.map(Into::into),
            authors: authors.iter().map(|a| (*a).into()).collect(),
            published_year: year,
            genres: vec![],
            cover_id: None,
            description: None,
            age_rating: None,
            age_statement: None,
        }
    }

    #[test]
    fn only_the_same_title_and_authors_are_certain() {
        let authors = vec!["Shelley, Mary".to_owned()];
        let known = Known { title: "Frankenstein!", authors: &authors, ..Known::default() };
        let exact = found("frankenstein", Some("The Modern Prometheus"), &["Mary Shelley"], Some(1818));
        assert_eq!(certain(&known, std::slice::from_ref(&exact)), Some(0));
        for wrong in [
            found("Frankenstein Unbound", None, &["Mary Shelley"], None),
            found("Frankenstein", None, &["Mary Wollstonecraft Shelley"], None),
            found("Frankenstein", None, &["M. Shelley"], None),
            found("Frankenstein", None, &["Shelley Mary"], None),
            found("Frankenstein", None, &[], None),
            found("Frankenstein", None, &["Mary Shelley", "An Illustrator"], None),
        ] {
            assert_eq!(certain(&known, std::slice::from_ref(&wrong)), None, "{wrong:?}");
        }
        // Two that fit leave nothing to choose between them.
        let twins = [exact, found("Frankenstein", None, &["Mary Shelley"], None)];
        assert_eq!(certain(&known, &twins), None);
        assert_eq!(best(&known, &twins), Some(0));
    }

    #[test]
    fn an_age_is_suggested_only_from_the_same_book() {
        let authors = vec!["Jane Austen".to_owned()];
        let known = Known { title: "Emma", authors: &authors, ..Known::default() };
        let aged = |title: &str, age| Match { age_rating: age, ..found(title, None, &["Jane Austen"], None) };
        let results = [aged("Emma", Some(10)), aged("Emma", Some(12)), aged("Emma and I", Some(18))];
        assert_eq!(suggested_age(&known, &results), Some((12, "")));
        assert_eq!(suggested_age(&known, &[aged("Emma", None), aged("Other", Some(3))]), None);
    }

    #[test]
    fn needs_an_author_matching_subtitles_and_a_possible_year() {
        let nobody = Known { title: "Emma", ..Known::default() };
        let emma = found("Emma", None, &["Jane Austen"], Some(1815));
        assert_eq!(certain(&nobody, std::slice::from_ref(&emma)), None);

        let authors = vec!["Jane Austen".to_owned()];
        let earlier =
            Known { title: "Emma", authors: &authors, published_year: Some(1800), ..Known::default() };
        assert_eq!(certain(&earlier, std::slice::from_ref(&emma)), None);
        let reprint = Known { published_year: Some(2003), ..earlier };
        assert_eq!(certain(&reprint, std::slice::from_ref(&emma)), Some(0));

        let volume =
            Known { title: "Letters", subtitle: Some("Volume One"), authors: &authors, published_year: None };
        let two = found("Letters", Some("Volume Two"), &["Jane Austen"], None);
        assert_eq!(certain(&volume, &[two]), None);
        let whole = found("Letters: Volume One", None, &["Jane Austen"], None);
        assert_eq!(certain(&volume, &[whole]), Some(0));
    }
}
