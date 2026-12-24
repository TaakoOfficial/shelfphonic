//! OPDS 2.0 uses the same selections and permissions as the Atom catalogue.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Reader, Reply, Shared, timestamp};
use crate::catalog::{self, WorkSummary, feed};
use crate::delivery::content_type;
use crate::error::AppError;

const CATALOGUE: &str = "application/opds+json";
const PUBLICATION: &str = "application/opds-publication+json";

fn response(mime: &'static str, value: Value) -> Response {
    ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, no-store")], Json(value))
        .into_response()
}

/// Only internal feed URLs reach here. The shared selection puts the keyword first.
fn link(rel: &str, path: &str) -> Value {
    let href = path.replacen("/opds", "/opds/v2", 1).replacen("?q=", "?query=", 1);
    json!({"rel": rel, "href": href, "type": CATALOGUE})
}

pub(super) struct Feed {
    metadata: Value,
    links: Vec<Value>,
    navigation: Vec<Value>,
    publications: Vec<Value>,
}

impl Feed {
    pub fn new(title: &str, own: &str) -> Self {
        Self {
            metadata: json!({"title":title}),
            links: vec![
                link("self", own),
                link("start", "/opds"),
                json!({"rel":"search", "href":"/opds/v2/books{?query}", "templated":true, "type":CATALOGUE}),
            ],
            navigation: Vec::new(),
            publications: Vec::new(),
        }
    }

    pub fn link(&mut self, rel: &str, path: &str) {
        self.links.push(link(rel, path));
    }

    pub fn navigation(&mut self, title: &str, rel: &str, path: &str) {
        let mut entry = link(rel, path);
        entry["title"] = json!(title);
        self.navigation.push(entry);
    }

    pub fn add(&mut self, publication: Value) {
        self.publications.push(publication);
    }

    pub fn paginate(&mut self, page: i64, size: i64, total: i64) {
        self.metadata["currentPage"] = json!(page);
        self.metadata["itemsPerPage"] = json!(size);
        self.metadata["numberOfItems"] = json!(total);
    }

    pub fn finish(mut self) -> Response {
        // The feed schema requires a nonempty collection, even for an empty search.
        if self.navigation.is_empty() && self.publications.is_empty() {
            self.navigation("Back to the catalogue", "start", "/opds");
        }
        let mut doc = json!({"metadata":self.metadata, "links":self.links});
        if !self.navigation.is_empty() {
            doc["navigation"] = Value::Array(self.navigation);
        }
        if !self.publications.is_empty() {
            doc["publications"] = Value::Array(self.publications);
        }
        response(CATALOGUE, doc)
    }
}

/// Languages are free text from files and people, and one that is not a tag like `en` or
/// `pt-BR` would make strict readers reject the whole document.
fn language_tag(text: &str) -> Option<String> {
    let tag = text.trim().replace('_', "-");
    let mut parts = tag.split('-');
    let primary = parts.next()?;
    let valid = matches!(primary.len(), 2 | 3)
        && primary.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| matches!(p.len(), 2..=8) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    valid.then_some(tag)
}

pub(super) fn publication(
    item: &WorkSummary,
    work: &feed::Work,
    files: &[&feed::Download],
    genres: &[(String, String)],
) -> Value {
    let identifier = files
        .iter()
        .find_map(|f| f.isbn.as_deref())
        .filter(|isbn| {
            !isbn.is_empty() && isbn.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'X' | b'-'))
        })
        .map_or_else(|| format!("urn:uuid:{}", item.id), |isbn| format!("urn:isbn:{isbn}"));
    let mut metadata = json!({
        "@type":"http://schema.org/Book", "identifier":identifier, "title":item.title,
        "modified":timestamp(work.updated_at)
    });
    for (key, value) in [
        ("subtitle", item.subtitle.as_deref()),
        ("description", work.description.as_deref()),
        ("publisher", files.iter().find_map(|f| f.publisher.as_deref())),
    ] {
        if let Some(text) = value.filter(|s| !s.trim().is_empty()) {
            metadata[key] = json!(text);
        }
    }
    if let Some(tag) = files.iter().find_map(|f| f.language.as_deref().and_then(language_tag)) {
        metadata["language"] = json!(tag);
    }
    if !item.authors.is_empty() {
        metadata["author"] = Value::Array(item.authors.iter().map(|a| json!({"name":a.name})).collect());
    }
    let subjects: Vec<_> = genres.iter().filter(|g| g.0 == item.id).map(|g| json!(g.1)).collect();
    if !subjects.is_empty() {
        metadata["subject"] = Value::Array(subjects);
    }
    if !item.series.is_empty() {
        let series: Vec<_> = item
            .series
            .iter()
            .map(|s| {
                let mut entry = json!({"name":s.name});
                // Ranges like "1-3" have no numeric position.
                if let Some(n) =
                    s.sequence.as_deref().and_then(|s| s.parse::<f64>().ok()).filter(|n| n.is_finite())
                {
                    entry["position"] = json!(n);
                }
                entry
            })
            .collect();
        metadata["belongsTo"] = json!({"series":series});
    }
    let mut links = vec![json!({
        "rel":"self", "href":format!("/opds/v2/publications/{}", item.id), "type":PUBLICATION
    })];
    for file in files {
        links.push(json!({
            "rel":"http://opds-spec.org/acquisition", "href":format!("/opds/v2/files/{}",file.file_id),
            "type":content_type(&file.format), "title":file.format.to_uppercase(),
        }));
    }
    let mut book = json!({"metadata":metadata, "links":links});
    if let Some(cover) = &item.cover {
        let base = format!("/opds/v2/covers/{}?v={}", item.id, cover.version);
        book["images"] = json!([
            {"href":format!("{base}&size=large"), "type":"image/jpeg"},
            {"href":base, "type":"image/jpeg"}
        ]);
    }
    book
}

pub(super) async fn single(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Path(id): Path<String>,
) -> Reply {
    let pool = &app.db.read;
    let item = catalog::get_work(pool, &viewer, &id).await?.summary;
    let (works, downloads, genres) = feed::details(pool, std::slice::from_ref(&item)).await?;
    let Some(work) = works.first().filter(|_| !downloads.is_empty()) else {
        return Err(AppError::not_found("not_found", "There is nothing to read there.").into());
    };
    let files: Vec<_> = downloads.iter().collect();
    Ok(response(PUBLICATION, publication(&item, work, &files, &genres)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_language_tags_are_passed_on() {
        for (text, tag) in [("en", "en"), (" pt_BR ", "pt-BR"), ("zh-Hant-TW", "zh-Hant-TW")] {
            assert_eq!(language_tag(text).as_deref(), Some(tag));
        }
        for text in ["", "English", "French (France)", "en-", "e1"] {
            assert_eq!(language_tag(text), None, "{text}");
        }
    }
}
