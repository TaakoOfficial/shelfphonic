//! The OPDS 1.2 catalogue that reading apps browse, search and download from. It holds no
//! rules of its own: who may see what is decided by `catalog`, and who is asking by `auth`.
//! Only app passwords are accepted here, sent with HTTP Basic. See ADR 0011.

mod atom;

use std::fmt::Write;
use std::sync::Arc;

use axum::Router;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use shelfphonic_media::cover::CoverSize;

use crate::App;
use crate::auth::Viewer;
use crate::auth::extract::ClientInfo;
use crate::catalog::feed::{self, Group};
use crate::catalog::{self, Order, WorkPage, WorkQuery, WorkSort, WorkSummary};
use crate::db::now_ms;
use crate::delivery::{content_type, cover_image, serve};
use crate::error::AppError;
use atom::{ACQUISITION, Feed, NAVIGATION, element, escape, link, timestamp};

type Shared = Arc<App>;

const PAGE_SIZE: i64 = 50;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/opds", get(root))
        .route("/opds/", get(root))
        .route("/opds/libraries", get(libraries))
        .route("/opds/libraries/{id}", get(library))
        .route("/opds/books", get(books))
        .route("/opds/recent", get(recent))
        .route("/opds/authors", get(authors))
        .route("/opds/series", get(series))
        .route("/opds/search.xml", get(search_description))
        .route("/opds/covers/{id}", get(cover))
        .route("/opds/files/{id}", get(download))
        // Without this the web app's page would answer, which no reading app understands.
        .route("/opds/{*rest}", get(unknown))
}

/// A refusal as reading apps can take it: a status, a sentence, and on 401 the challenge
/// that makes them ask for a password.
struct Refusal(AppError);

impl<E: Into<AppError>> From<E> for Refusal {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let status = self.0.status();
        let message = self.0.to_string();
        if status == StatusCode::UNAUTHORIZED {
            let challenge = [(header::WWW_AUTHENTICATE, r#"Basic realm="Shelfphonic", charset="UTF-8""#)];
            return (status, challenge, message).into_response();
        }
        (status, message).into_response()
    }
}

type Reply = Result<Response, Refusal>;

/// Someone signed in with an app password, who may download. Every route takes one.
struct Reader(Viewer);

fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, encoded) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") || encoded.len() > 1024 {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (username, password) = decoded.split_once(':')?;
    Some((username.to_owned(), password.to_owned()))
}

impl FromRequestParts<Shared> for Reader {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, app: &Shared) -> Result<Self, Refusal> {
        // A request without credentials is how apps learn that they are needed, so it does
        // not count as a failed attempt.
        let (username, password) = basic_credentials(&parts.headers).ok_or_else(AppError::unauthorized)?;
        let Ok(client) = ClientInfo::from_request_parts(parts, app).await;
        let viewer = app.auth.authenticate_app(&username, &password, &client).await?;
        // Every entry of a catalogue offers a download, so without the right to download
        // there is nothing to show.
        if !viewer.can_download() {
            return Err(AppError::forbidden().into());
        }
        Ok(Self(viewer))
    }
}

fn xml(kind: &str, body: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, format!("{kind};charset=utf-8")),
        (header::CACHE_CONTROL, "private, no-store".into()),
    ];
    (headers, body).into_response()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Selection {
    q: Option<String>,
    library: Option<String>,
    author: Option<String>,
    series: Option<String>,
    page: Option<i64>,
}

impl Selection {
    fn page(&self) -> i64 {
        self.page.unwrap_or(1).clamp(1, 1_000_000)
    }

    /// The address of a page of this selection.
    fn href(&self, path: &str, page: i64) -> String {
        let mut out = path.to_owned();
        let mut separator = '?';
        let page = (page > 1).then(|| page.to_string());
        for (name, value) in [
            ("q", &self.q),
            ("library", &self.library),
            ("author", &self.author),
            ("series", &self.series),
            ("page", &page),
        ] {
            if let Some(value) = value {
                let _ = write!(out, "{separator}{name}={}", encode(value));
                separator = '&';
            }
        }
        out
    }
}

/// Percent-encodes a value for a query string.
fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Links between the pages of a feed (RFC 5005) and how big the whole is.
fn paginate(out: &mut String, selection: &Selection, path: &str, kind: &str, total: i64, page_size: i64) {
    let page = selection.page();
    let last = ((total + page_size - 1) / page_size).max(1);
    if last > 1 {
        link(out, "first", &selection.href(path, 1), kind);
        if page > 1 {
            link(out, "previous", &selection.href(path, (page - 1).min(last)), kind);
        }
        if page < last {
            link(out, "next", &selection.href(path, page + 1), kind);
        }
        link(out, "last", &selection.href(path, last), kind);
    }
    element(out, "opensearch:totalResults", &total.to_string());
    element(out, "opensearch:itemsPerPage", &page_size.to_string());
    element(out, "opensearch:startIndex", &((page - 1) * page_size + 1).to_string());
}

/// The entries that lead into the catalogue, or into one library of it.
fn shelves(out: &mut Feed, library: Option<&str>) {
    let selection = Selection { library: library.map(str::to_owned), ..Selection::default() };
    let scope = library.unwrap_or("all");
    for (key, title, summary, rel, path, kind) in [
        (
            "recent",
            "Recently added",
            "Newest first",
            "http://opds-spec.org/sort/new",
            "/opds/recent",
            ACQUISITION,
        ),
        ("books", "All books", "By title", "subsection", "/opds/books", ACQUISITION),
        ("authors", "Authors", "Books by who wrote them", "subsection", "/opds/authors", NAVIGATION),
        ("series", "Series", "Books in their reading order", "subsection", "/opds/series", NAVIGATION),
    ] {
        let id = format!("urn:shelfphonic:{key}:{scope}");
        out.navigation(&id, title, summary, rel, &selection.href(path, 1), kind);
    }
}

async fn root(Reader(_): Reader) -> Response {
    let mut out = Feed::new("urn:shelfphonic:root", "Shelfphonic", "/opds", NAVIGATION, now_ms());
    shelves(&mut out, None);
    out.navigation(
        "urn:shelfphonic:libraries",
        "Libraries",
        "One library at a time",
        "subsection",
        "/opds/libraries",
        NAVIGATION,
    );
    xml(NAVIGATION, out.finish())
}

async fn libraries(State(app): State<Shared>, Reader(viewer): Reader) -> Reply {
    let mut out =
        Feed::new("urn:shelfphonic:libraries", "Libraries", "/opds/libraries", NAVIGATION, now_ms());
    link(out.body(), "up", "/opds", NAVIGATION);
    for (id, name) in feed::libraries(&app.db.read, &viewer).await? {
        out.navigation(
            &format!("urn:shelfphonic:library:{id}"),
            &name,
            "Library",
            "subsection",
            &format!("/opds/libraries/{id}"),
            NAVIGATION,
        );
    }
    Ok(xml(NAVIGATION, out.finish()))
}

async fn library_name(app: &App, viewer: &Viewer, id: &str) -> Result<String, AppError> {
    feed::libraries(&app.db.read, viewer)
        .await?
        .into_iter()
        .find(|(found, _)| found == id)
        .map(|(_, name)| name)
        .ok_or_else(|| AppError::not_found("library_not_found", "That library does not exist."))
}

async fn library(State(app): State<Shared>, Reader(viewer): Reader, Path(id): Path<String>) -> Reply {
    let name = library_name(&app, &viewer, &id).await?;
    let own = format!("/opds/libraries/{id}");
    let mut out = Feed::new(&format!("urn:shelfphonic:library:{id}"), &name, &own, NAVIGATION, now_ms());
    link(out.body(), "up", "/opds/libraries", NAVIGATION);
    shelves(&mut out, Some(&id));
    Ok(xml(NAVIGATION, out.finish()))
}

async fn books(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Query(mut selection): Query<Selection>,
) -> Reply {
    selection.q =
        selection.q.map(|q| q.trim().chars().take(200).collect()).filter(|q: &String| !q.is_empty());
    let (title, sort) = if let Some(id) = &selection.series {
        (feed::group_name(&app.db.read, &viewer, Group::Series, id).await?, Some(WorkSort::Sequence))
    } else if let Some(id) = &selection.author {
        (feed::group_name(&app.db.read, &viewer, Group::Author, id).await?, None)
    } else if let Some(q) = &selection.q {
        (format!("Search: {q}"), None)
    } else if let Some(id) = &selection.library {
        (format!("All books in {}", library_name(&app, &viewer, id).await?), None)
    } else {
        ("All books".to_owned(), None)
    };
    let filter = WorkQuery {
        q: selection.q.clone(),
        library: selection.library.clone(),
        author: selection.author.clone(),
        series: selection.series.clone(),
        sort,
        ..WorkQuery::default()
    };
    acquisition(&app, &viewer, &selection, "/opds/books", &title, filter).await
}

async fn recent(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Query(selection): Query<Selection>,
) -> Reply {
    let selection = Selection { library: selection.library, page: selection.page, ..Selection::default() };
    let title = match &selection.library {
        Some(id) => format!("Recently added to {}", library_name(&app, &viewer, id).await?),
        None => "Recently added".to_owned(),
    };
    let filter = WorkQuery {
        library: selection.library.clone(),
        sort: Some(WorkSort::Added),
        order: Some(Order::Desc),
        ..WorkQuery::default()
    };
    acquisition(&app, &viewer, &selection, "/opds/recent", &title, filter).await
}

/// A page of books with everything a reading app shows and downloads.
async fn acquisition(
    app: &App,
    viewer: &Viewer,
    selection: &Selection,
    path: &str,
    title: &str,
    filter: WorkQuery,
) -> Reply {
    let filter =
        WorkQuery { readable: true, page: Some(selection.page()), page_size: Some(PAGE_SIZE), ..filter };
    let WorkPage { items, total, .. } = catalog::list_works(&app.db.read, viewer, &filter).await?;
    let own = selection.href(path, selection.page());
    let mut out = Feed::new(&format!("urn:shelfphonic:feed:{own}"), title, &own, ACQUISITION, now_ms());
    let body = out.body();
    link(body, "up", "/opds", NAVIGATION);
    paginate(body, selection, path, ACQUISITION, total, PAGE_SIZE);

    let (works, downloads, genres) = feed::details(&app.db.read, &items).await?;
    for item in &items {
        let Some(work) = works.iter().find(|w| w.id == item.id) else { continue };
        entry(body, item, work, &downloads, &genres);
    }
    Ok(xml(ACQUISITION, out.finish()))
}

/// A complete entry, so apps have no reason to ask for more about a book.
fn entry(
    out: &mut String,
    item: &WorkSummary,
    work: &feed::Work,
    downloads: &[feed::Download],
    genres: &[(String, String)],
) {
    let files: Vec<_> = downloads.iter().filter(|d| d.work_id == item.id).collect();
    out.push_str("  <entry>\n");
    element(out, "id", &format!("urn:uuid:{}", item.id));
    element(out, "title", &item.title);
    element(out, "updated", &timestamp(work.updated_at));
    for author in &item.authors {
        let _ = writeln!(out, "  <author><name>{}</name></author>", escape(&author.name));
    }
    if let Some(year) = item.published_year {
        element(out, "dc:issued", &year.to_string());
    }
    if let Some(language) = files.iter().find_map(|f| f.language.as_deref()) {
        element(out, "dc:language", language);
    }
    if let Some(publisher) = files.iter().find_map(|f| f.publisher.as_deref()) {
        element(out, "dc:publisher", publisher);
    }
    if let Some(isbn) = files.iter().find_map(|f| f.isbn.as_deref()) {
        element(out, "dc:identifier", &format!("urn:isbn:{isbn}"));
    }
    for (_, genre) in genres.iter().filter(|g| g.0 == item.id) {
        let _ = writeln!(out, r#"  <category term="{0}" label="{0}"/>"#, escape(genre));
    }
    let series: Vec<String> = item
        .series
        .iter()
        .map(|s| match &s.sequence {
            Some(number) => format!("Book {number} of {}.", s.name),
            None => format!("Part of {}.", s.name),
        })
        .collect();
    let text = [
        item.subtitle.clone().unwrap_or_default(),
        series.join(" "),
        work.description.clone().unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    if !text.is_empty() {
        let _ = writeln!(out, r#"  <content type="text">{}</content>"#, escape(&text));
    }
    if let Some(cover) = &item.cover {
        let base = format!("/opds/covers/{}?v={}", item.id, cover.version);
        link(out, "http://opds-spec.org/image", &format!("{base}&size=large"), "image/jpeg");
        link(out, "http://opds-spec.org/image/thumbnail", &base, "image/jpeg");
    }
    for file in files {
        let _ = writeln!(
            out,
            r#"  <link rel="http://opds-spec.org/acquisition" href="/opds/files/{}" type="{}" length="{}" title="{}"/>"#,
            escape(&file.file_id),
            content_type(&file.format),
            file.size,
            escape(&file.format.to_uppercase()),
        );
    }
    out.push_str("  </entry>\n");
}

async fn authors(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Query(selection): Query<Selection>,
) -> Reply {
    grouped(&app, &viewer, selection, Group::Author).await
}

async fn series(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Query(selection): Query<Selection>,
) -> Reply {
    grouped(&app, &viewer, selection, Group::Series).await
}

/// A page of authors or series, each leading to its books.
async fn grouped(app: &App, viewer: &Viewer, selection: Selection, group: Group) -> Reply {
    let (path, title, parameter) = match group {
        Group::Author => ("/opds/authors", "Authors", "author"),
        Group::Series => ("/opds/series", "Series", "series"),
    };
    let selection = Selection { library: selection.library, page: selection.page, ..Selection::default() };
    let library = selection.library.as_deref();
    let (items, total) =
        feed::groups(&app.db.read, viewer, group, library, selection.page(), PAGE_SIZE).await?;
    let own = selection.href(path, selection.page());
    let mut out = Feed::new(&format!("urn:shelfphonic:feed:{own}"), title, &own, NAVIGATION, now_ms());
    link(out.body(), "up", "/opds", NAVIGATION);
    paginate(out.body(), &selection, path, NAVIGATION, total, PAGE_SIZE);
    for item in items {
        let mut href = format!("/opds/books?{parameter}={}", encode(&item.id));
        if let Some(library) = library {
            let _ = write!(href, "&library={}", encode(library));
        }
        let books = if item.work_count == 1 { "book" } else { "books" };
        out.navigation(
            &format!("urn:shelfphonic:{parameter}:{}", item.id),
            &item.name,
            &format!("{} {books}", item.work_count),
            "subsection",
            &href,
            ACQUISITION,
        );
    }
    Ok(xml(NAVIGATION, out.finish()))
}

async fn search_description(Reader(_): Reader) -> Response {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <OpenSearchDescription xmlns=\"http://a9.com/-/spec/opensearch/1.1/\">\n  \
         <ShortName>Shelfphonic</ShortName>\n  \
         <Description>Search your books by title, author, series or ISBN</Description>\n  \
         <InputEncoding>UTF-8</InputEncoding>\n  \
         <OutputEncoding>UTF-8</OutputEncoding>\n  \
         <Url type=\"{ACQUISITION}\" template=\"/opds/books?q={{searchTerms}}\"/>\n\
         </OpenSearchDescription>\n"
    );
    xml(atom::SEARCH_DESCRIPTION, body)
}

#[derive(Debug, Deserialize)]
struct CoverQuery {
    size: Option<String>,
}

async fn cover(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Path(id): Path<String>,
    Query(query): Query<CoverQuery>,
    request: HeaderMap,
) -> Reply {
    let hash = catalog::cover_hash(&app.db.read, &viewer, &id).await?;
    let size = if query.size.as_deref() == Some("large") { CoverSize::Large } else { CoverSize::Small };
    Ok(cover_image(&app, &hash, size, "private, no-cache", &request).await?)
}

async fn download(
    State(app): State<Shared>,
    Reader(viewer): Reader,
    Path(id): Path<String>,
    request: HeaderMap,
) -> Reply {
    let file = feed::ebook_location(&app.db.read, &viewer, &id).await?;
    Ok(serve(&app, file, "attachment", &request).await?)
}

async fn unknown(Reader(_): Reader) -> Refusal {
    AppError::not_found("unknown_feed", "There is no such page in the catalogue.").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_and_addresses() {
        let mut headers = HeaderMap::new();
        assert_eq!(basic_credentials(&headers), None);
        for bad in ["Bearer abc", "Basic !!!", "Basic YWJj"] {
            headers.insert(header::AUTHORIZATION, bad.parse().unwrap());
            assert_eq!(basic_credentials(&headers), None, "{bad}");
        }
        // "ann:a:b": only the first colon separates.
        headers.insert(header::AUTHORIZATION, "basic YW5uOmE6Yg==".parse().unwrap());
        assert_eq!(basic_credentials(&headers), Some(("ann".into(), "a:b".into())));

        let selection = Selection { q: Some("a&b c".into()), ..Selection::default() };
        assert_eq!(selection.href("/opds/books", 2), "/opds/books?q=a%26b%20c&page=2");
    }
}
