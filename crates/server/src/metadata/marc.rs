//! The MARC 21 records that library catalogues answer with, as XML. Each record is one
//! edition, so records with the same title and authors are read as one match.
//!
//! An age is taken only where a record states one for the reader: the publisher's age group in
//! the German National Library (field 653 "(Zielgruppe)ab N Jahre", and the Thema age
//! qualifier in 926), and the target audience note of the Library of Congress (field 521).
//! Genres, school grades and subject headings are never turned into an age.

use quick_xml::Reader;
use quick_xml::events::Event;
use shelfphonic_media::text::{clean, composed};

use super::{Match, Source};
use crate::matching::{same_person, title_key};

const MAX_RECORDS: usize = 100;
const MAX_FIELDS: usize = 2_000;
const MAX_TEXT: usize = 64 * 1024;
const MAX_STATEMENT: usize = 200;
const RESULTS: usize = 8;

/// Why an answer can't be used.
#[derive(Debug, PartialEq)]
pub(super) enum Unread {
    /// A web page rather than records.
    Page,
    Answer,
}

#[derive(Default)]
struct Field {
    tag: String,
    ind1: String,
    subfields: Vec<(String, String)>,
}

impl Field {
    fn all<'a>(&'a self, code: &'a str) -> impl Iterator<Item = &'a str> {
        self.subfields.iter().filter(move |(c, _)| c == code).map(|(_, value)| value.as_str())
    }

    fn first(&self, code: &str) -> Option<&str> {
        self.subfields.iter().find(|(c, _)| c == code).map(|(_, value)| value.as_str())
    }
}

#[derive(Default)]
struct Record {
    leader: String,
    id: String,
    fixed: String,
    fields: Vec<Field>,
}

/// What surrounds the text being read.
enum Inside {
    Leader,
    Control(String),
    Subfield(String),
    Count,
    Other,
}

fn attribute(tag: &quick_xml::events::BytesStart, name: &str) -> String {
    tag.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| a.value.into_owned())
        .unwrap_or_default()
}

/// The records of an SRU answer. Entities the document defines are never expanded.
fn records(xml: &str) -> Result<Vec<Record>, Unread> {
    let xml = xml.trim_start_matches('\u{feff}').trim_start();
    let head = xml.get(..200).unwrap_or(xml).to_ascii_lowercase();
    if head.starts_with("<!doctype html") || head.starts_with("<html") {
        return Err(Unread::Page);
    }
    let mut reader = Reader::from_str(xml);
    let mut records: Vec<Record> = Vec::new();
    let mut inside = Inside::Other;
    let mut text = String::new();
    let (mut answered, mut counted, mut complaint) = (false, None::<u64>, false);
    loop {
        match reader.read_event().map_err(|_| Unread::Answer)? {
            Event::Start(tag) => {
                text.clear();
                inside = match tag.local_name().as_ref() {
                    "searchRetrieveResponse" => {
                        answered = true;
                        Inside::Other
                    }
                    "numberOfRecords" => Inside::Count,
                    "diagnostics" => {
                        complaint = true;
                        Inside::Other
                    }
                    // Every MARC record begins with its leader.
                    "leader" => {
                        if records.len() == MAX_RECORDS {
                            break;
                        }
                        records.push(Record::default());
                        Inside::Leader
                    }
                    "controlfield" => Inside::Control(attribute(&tag, "tag")),
                    "datafield" => {
                        if let Some(record) = records.last_mut()
                            && record.fields.len() < MAX_FIELDS
                        {
                            record.fields.push(Field {
                                tag: attribute(&tag, "tag"),
                                ind1: attribute(&tag, "ind1"),
                                subfields: Vec::new(),
                            });
                        }
                        Inside::Other
                    }
                    "subfield" => Inside::Subfield(attribute(&tag, "code")),
                    _ => Inside::Other,
                };
            }
            Event::Text(part) if text.len() < MAX_TEXT => text.push_str(&part),
            Event::CData(part) if text.len() < MAX_TEXT => text.push_str(&part),
            Event::GeneralRef(part) if text.len() < MAX_TEXT => {
                if let Ok(Some(c)) = part.resolve_char_ref() {
                    text.push(c);
                } else if let Some(known) = quick_xml::escape::resolve_predefined_entity(&part) {
                    text.push_str(known);
                }
            }
            Event::End(_) => {
                match std::mem::replace(&mut inside, Inside::Other) {
                    Inside::Count => counted = text.trim().parse().ok(),
                    Inside::Leader => {
                        if let Some(record) = records.last_mut() {
                            record.leader.clone_from(&text);
                        }
                    }
                    Inside::Control(tag) => {
                        if let Some(record) = records.last_mut() {
                            match tag.as_str() {
                                "001" => record.id = text.trim().to_owned(),
                                "008" => record.fixed.clone_from(&text),
                                _ => {}
                            }
                        }
                    }
                    Inside::Subfield(code) => {
                        if let Some(field) = records.last_mut().and_then(|r| r.fields.last_mut()) {
                            // The marks around words that sorting skips are not part of them.
                            let value = text.replace(['\u{98}', '\u{9c}'], "");
                            if let Some(value) = clean(&value) {
                                field.subfields.push((code, composed(&value)));
                            }
                        }
                    }
                    Inside::Other => {}
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // A count of nothing is an answer; a complaint about the query is not.
    let whole = answered && counted.is_some() && !(complaint && records.is_empty());
    if whole { Ok(records) } else { Err(Unread::Answer) }
}

/// Without the punctuation that catalogues put between one field and the next. The full stop
/// after an initial stays.
fn trimmed(text: &str) -> &str {
    let text = text.trim_end_matches([' ', '/', ':', ';', ',', '=']);
    match text.strip_suffix('.') {
        Some(rest) if rest.rsplit([' ', '.']).next().is_some_and(|word| word.chars().count() > 1) => rest,
        _ => text,
    }
}

/// "Shelley, Mary" as people write it: "Mary Shelley".
fn name(text: &str) -> String {
    // Some records put the person's years in with the name.
    let years =
        text.match_indices(", ").find(|(at, _)| text[at + 2..].starts_with(|c: char| c.is_ascii_digit()));
    let text = trimmed(years.map_or(text, |(at, _)| &text[..at]));
    match text.split_once(", ") {
        Some((last, first)) if !first.contains(',') => format!("{first} {last}"),
        _ => text.to_owned(),
    }
}

fn number(text: &str) -> Option<(u32, &str)> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    Some((text.get(..digits)?.parse().ok()?, text.get(digits..)?.trim_start()))
}

/// An age from 0 to 18, counting whole years.
fn age(number: u32, months: bool) -> Option<i64> {
    let years = if months { number / 12 } else { number };
    (years <= 18).then_some(i64::from(years))
}

/// The German National Library's words for the publisher's age group: "ab 10 bis 99 Jahre",
/// "ab ca. 10 Jahre", "ab 18 Monaten".
fn german_age(said: &str) -> Option<i64> {
    let rest = said.strip_prefix("ab ")?;
    let (first, rest) = number(rest.strip_prefix("ca. ").unwrap_or(rest))?;
    let unit = rest.split_whitespace().find(|w| w.starts_with("Jahr") || w.starts_with("Monat"))?;
    age(first, unit.starts_with("Monat"))
}

/// A Library of Congress target audience note. `numbers` says that the field is marked as
/// holding an interest age, so that bare numbers are ages: "008-012". Otherwise the note has
/// to say so: "Ages 8-12". Film ratings and school grades are not ages.
fn english_age(said: &str, numbers: bool) -> Option<i64> {
    let lower = said.trim().trim_end_matches('.').to_ascii_lowercase();
    let worded = ["ages ", "age ", "ages: "].iter().find_map(|w| lower.strip_prefix(w));
    let rest = match worded {
        Some(rest) => rest,
        None if numbers => &lower,
        None => return None,
    };
    let (first, rest) = number(rest)?;
    let months = rest.starts_with("month") || rest.starts_with("mos");
    let known = rest.is_empty()
        || months
        || ['-', '+', '\u{2013}'].iter().any(|&c| rest.starts_with(c))
        || ["and up", "and older", "& up", "to ", "years", "yrs"].iter().any(|w| rest.starts_with(w));
    known.then(|| age(first, months)).flatten()
}

/// Every age a record states, with the words it stated it in.
fn ages(record: &Record, source: Source) -> Vec<(i64, String)> {
    let mut found = Vec::new();
    for field in &record.fields {
        for value in field.all(if field.tag == "926" { "x" } else { "a" }) {
            let read = match (source, field.tag.as_str()) {
                (Source::Dnb, "653") => value.strip_prefix("(Zielgruppe)").and_then(german_age),
                (Source::Dnb, "926") => value.strip_prefix("empfohlenes Alter: ").and_then(german_age),
                (Source::Loc, "521") => match field.ind1.as_str() {
                    "1" => english_age(value, true),
                    " " | "8" | "" => english_age(value, false),
                    // Reading and school grade levels, and special audiences.
                    _ => None,
                },
                _ => None,
            };
            if let Some(age) = read {
                found.push((age, value.chars().take(MAX_STATEMENT).collect()));
            }
        }
    }
    found
}

fn year(record: &Record) -> Option<i64> {
    // The date the edition was published, as the fixed field has it.
    let digits = record.fixed.get(7..11)?;
    digits.parse().ok().filter(|year| (1450..=2200).contains(year))
}

/// One record as a match. Only printed and electronic text: not films, recordings or maps.
fn read(record: &Record, source: Source) -> Option<Match> {
    if !matches!(record.leader.as_bytes().get(6), Some(b'a' | b't')) {
        return None;
    }
    let field = |tag: &str| record.fields.iter().find(|f| f.tag == tag);
    let titled = field("245")?;
    let short = |text: &str| Some(trimmed(text).to_owned()).filter(|v| !v.is_empty() && v.len() <= 500);
    let mut title = short(titled.first("a")?)?;
    // A part of a work with its own name.
    if let Some(part) = titled.first("p").and_then(short) {
        title = format!("{title}: {part}");
    }
    let mut authors: Vec<String> = Vec::new();
    for field in record.fields.iter().filter(|f| f.tag == "100" || f.tag == "700") {
        let writer = field.tag == "100"
            || field.all("4").any(|r| r == "aut")
            || field.all("e").any(|r| matches!(trimmed(r), "author" | "Verfasser"));
        if let Some(author) = field.first("a").map(name).filter(|a| writer && a.len() <= 500)
            && authors.len() < 20
            && !authors.iter().any(|a| same_person(a, &author))
        {
            authors.push(author);
        }
    }
    let mut genres: Vec<String> = Vec::new();
    for field in record.fields.iter().filter(|f| f.tag == "655") {
        // Carrier types, and headings in other languages.
        if field.all("2").any(|s| matches!(s, "gnd-carrier" | "rvmgf")) {
            continue;
        }
        let Some(genre) = field.first("a").map(trimmed) else { continue };
        let useful = !genre.is_empty()
            && genre.len() <= 40
            && !genre.contains([':', '=', ';'])
            // Booksellers' subject codes, such as "YAF001020".
            && genre.chars().any(char::is_lowercase)
            // Publishers' age shelves, and headings that say nothing.
            && !genre.contains("Jahre")
            && !matches!(genre, "Fiction" | "Juvenile works");
        if useful && genres.len() < 8 && !genres.iter().any(|g| g.eq_ignore_ascii_case(genre)) {
            genres.push(genre.to_owned());
        }
    }
    let description = record
        .fields
        .iter()
        .filter(|f| f.tag == "520" && matches!(f.ind1.as_str(), " " | "" | "3"))
        .find_map(|f| f.first("a"))
        .filter(|d| d.len() <= 50_000)
        .map(str::to_owned);
    let said = ages(record, source).into_iter().max_by_key(|(age, _)| *age);
    let id = Some(record.id.clone()).filter(|id| !id.is_empty() && id.len() <= 40)?;
    Some(Match {
        source,
        id,
        title,
        subtitle: titled.first("b").and_then(short),
        authors,
        published_year: year(record),
        genres,
        cover_id: None,
        description,
        age_rating: said.as_ref().map(|(age, _)| *age),
        age_statement: said.map(|(_, words)| words),
    })
}

/// The same title by the same people.
fn same_work(a: &Match, b: &Match) -> bool {
    title_key(&a.title) == title_key(&b.title)
        && a.authors.len() == b.authors.len()
        && a.authors.iter().all(|x| b.authors.iter().any(|y| same_person(x, y)))
}

/// Adds another edition of the same work to a match. The strictest age stands.
fn combine(into: &mut Match, edition: Match) {
    if into.subtitle != edition.subtitle {
        into.subtitle = None;
    }
    into.published_year = match (into.published_year, edition.published_year) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    for genre in edition.genres {
        if into.genres.len() < 8 && !into.genres.iter().any(|g| g.eq_ignore_ascii_case(&genre)) {
            into.genres.push(genre);
        }
    }
    into.description = into.description.take().or(edition.description);
    if edition.age_rating > into.age_rating {
        into.age_rating = edition.age_rating;
        into.age_statement = edition.age_statement;
    }
}

pub(super) fn matches(xml: &str, source: Source) -> Result<Vec<Match>, Unread> {
    let mut found: Vec<Match> = Vec::new();
    for edition in records(xml)?.iter().filter_map(|record| read(record, source)) {
        match found.iter_mut().find(|m| same_work(m, &edition)) {
            Some(known) => combine(known, edition),
            None => found.push(edition),
        }
    }
    found.truncate(RESULTS);
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(records: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><zs:searchRetrieveResponse xmlns:zs="http://www.loc.gov/zing/srw/">
            <zs:version>1.1</zs:version><zs:numberOfRecords>2</zs:numberOfRecords><zs:records>{records}</zs:records>
            </zs:searchRetrieveResponse>"#
        )
    }

    fn record(id: &str, kind: char, year: &str, fields: &str) -> String {
        format!(
            r#"<zs:record><zs:recordData><record xmlns="http://www.loc.gov/MARC21/slim">
            <leader>00000n{kind}m a2200000 a 4500</leader><controlfield tag="001">{id}</controlfield>
            <controlfield tag="008">000000s{year}    xxu           000 1 eng  </controlfield>
            {fields}</record></zs:recordData></zs:record>"#
        )
    }

    fn field(tag: &str, ind1: &str, subfields: &[(&str, &str)]) -> String {
        let subfields: String =
            subfields.iter().map(|(c, v)| format!(r#"<subfield code="{c}">{v}</subfield>"#)).collect();
        format!(r#"<datafield tag="{tag}" ind1="{ind1}" ind2=" ">{subfields}</datafield>"#)
    }

    #[test]
    fn editions_of_one_work_are_one_match_with_the_strictest_age() {
        let shared = field("100", "1", &[("a", "White, E. B."), ("d", "1899-1985.")])
            + &field("245", "1", &[("a", "Charlotte's web /"), ("c", "E.B. White.")]);
        let first = shared.clone()
            + &field("700", "1", &[("a", "Williams, Garth,"), ("e", "ill.")])
            + &field("655", " ", &[("a", "Fiction."), ("2", "lcgft")])
            + &field("655", " ", &[("a", "Fantasy fiction.")]);
        let second = shared
            + &field("520", " ", &[("a", "A pig &amp; a spider.")])
            + &field("521", "1", &[("a", "008-012.")])
            + &field("521", "2", &[("a", "11 and up")]);
        let film = field("245", "1", &[("a", "Charlotte's web")]) + &field("521", "8", &[("a", "Ages 18")]);
        let xml = answer(
            &(record("1", 'a', "2006", &first)
                + &record("2", 'a', "1952", &second)
                + &record("3", 'g', "1973", &film)),
        );

        let found = matches(&xml, Source::Loc).unwrap();
        let [web] = found.as_slice() else { panic!("{found:?}") };
        assert_eq!((web.id.as_str(), web.title.as_str()), ("1", "Charlotte's web"));
        assert_eq!(web.authors, ["E. B. White"]);
        assert_eq!(web.genres, ["Fantasy fiction"]);
        assert_eq!(web.published_year, Some(1952));
        assert_eq!(web.description.as_deref(), Some("A pig & a spider."));
        assert_eq!((web.age_rating, web.age_statement.as_deref()), (Some(8), Some("008-012.")));
        assert_eq!(name("Ende, Michael,, 1929-1995"), "Michael Ende");
    }

    #[test]
    fn german_records_give_the_publishers_age() {
        let fields = field("100", "1", &[("a", "Ende, Michael")])
            + &field("245", "1", &[("a", "&#152;Die&#156; unendliche Geschichte")])
            + &field("653", " ", &[("a", "(Zielgruppe)ab 10 bis 99 Jahre")])
            + &field("655", " ", &[("a", "Jugendbücher ab 12 Jahre"), ("2", "gatbeg")])
            + &field("926", "2", &[("a", "5AN"), ("x", "empfohlenes Alter: ab 12 Jahre")]);
        let found = matches(&answer(&record("9", 'a', "2019", &fields)), Source::Dnb).unwrap();
        assert_eq!(found[0].title, "Die unendliche Geschichte");
        assert_eq!(found[0].age_rating, Some(12));
        assert_eq!(found[0].age_statement.as_deref(), Some("empfohlenes Alter: ab 12 Jahre"));
        assert!(found[0].genres.is_empty(), "an age shelf is not a genre");
    }

    #[test]
    fn an_age_is_read_only_where_one_is_stated() {
        for (said, age) in [
            ("ab 6 Jahren", Some(6)),
            ("ab ca. 10 Jahre", Some(10)),
            ("ab 18 Monaten", Some(1)),
            ("ab 1 bis 99 Jahre", Some(1)),
        ] {
            assert_eq!(german_age(said), age, "{said}");
        }
        for said in ["Allgemein", "bis 99 Jahre", "5. Schuljahr", "ab 5. Schuljahr", "ab 99 Jahre", "ab 7"] {
            assert_eq!(german_age(said), None, "{said}");
        }
        for (said, numbers, age) in [
            ("Ages 8-12.", true, Some(8)),
            ("Age 7 and up.", false, Some(7)),
            ("00-04.", true, Some(0)),
            ("18 months+", true, Some(1)),
            ("12+", true, Some(12)),
        ] {
            assert_eq!(english_age(said, numbers), age, "{said}");
        }
        for (said, numbers) in [
            ("8-12.", false),
            ("MPAA rating: PG-13.", false),
            ("PG-13.", true),
            ("Grades 3-7.", true),
            ("P-P.", true),
            ("3rd grade", true),
            ("21 and up", true),
        ] {
            assert_eq!(english_age(said, numbers), None, "{said}");
        }
    }

    #[test]
    fn only_records_are_an_answer() {
        assert_eq!(matches("<!DOCTYPE html><html></html>", Source::Loc).unwrap_err(), Unread::Page);
        for bad in ["", "<rss></rss>", "<searchRetrieveResponse>", "not xml <"] {
            assert_eq!(matches(bad, Source::Loc).unwrap_err(), Unread::Answer, "{bad}");
        }
        let none = "<searchRetrieveResponse><numberOfRecords>0</numberOfRecords></searchRetrieveResponse>";
        assert!(matches(none, Source::Dnb).unwrap().is_empty());
        let complaint = "<searchRetrieveResponse><numberOfRecords>0</numberOfRecords>\
                         <diagnostics><diagnostic/></diagnostics></searchRetrieveResponse>";
        assert_eq!(matches(complaint, Source::Dnb).unwrap_err(), Unread::Answer);
    }
}
