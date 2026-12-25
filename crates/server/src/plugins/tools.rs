//! Plugins that turn the catalogue into a file, or a file into a list of books. Neither
//! writes anything here: an export is downloaded, and what an import finds is shown to the
//! person, who makes a list of it in the ordinary way.

use crate::db;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

use super::{Permission, tidy};
use crate::App;
use crate::auth::Viewer;
use crate::catalog::{self, WorkQuery, WorkSummary};
use crate::error::{AppError, Result};
use crate::matching::{same_person, title_key};

const EXPORT_WITHIN: Duration = Duration::from_secs(120);
const MAX_EXPORT: usize = 32 * 1024 * 1024;
/// Books sent to an export. A catalogue larger than this is refused, not cut short.
const MAX_BOOKS: i64 = 50_000;
const PAGE: i64 = 200;
/// Books one imported file may name.
const MAX_WANTED: usize = 500;

fn exported(work: &WorkSummary) -> Value {
    json!({
        "title": work.title,
        "subtitle": work.subtitle,
        "authors": work.authors.iter().map(|a| &a.name).collect::<Vec<_>>(),
        "series": work.series.iter()
            .map(|s| json!({ "name": s.name, "sequence": s.sequence })).collect::<Vec<_>>(),
        "published_year": work.published_year,
        "formats": work.kinds,
    })
}

/// The file a plugin makes of the catalogue, and the name to save it under. Titles, people,
/// series, years and formats are sent: no paths, and nothing about anyone's use.
pub async fn export(app: &App, viewer: &Viewer, id: &str) -> Result<(String, Vec<u8>)> {
    let plugin = app.plugins.get(id).await?;
    let file_name = plugin
        .export_file_name
        .ok_or_else(|| AppError::invalid("not_export", "That plugin does not export."))?;
    let mut books = Vec::new();
    for page in 1.. {
        let query = WorkQuery { page: Some(page), page_size: Some(PAGE), ..WorkQuery::default() };
        let found = catalog::list_works(&app.db.read, viewer, &query).await?;
        if found.total > MAX_BOOKS {
            return Err(AppError::conflict(
                "catalog_too_large",
                "A catalogue of more than 50,000 books can't be exported this way.",
            ));
        }
        books.extend(found.items.iter().map(exported));
        if found.items.len() < PAGE as usize {
            break;
        }
    }
    let input = json!({ "books": books });
    let bytes = app
        .plugins
        .call_for_file(id, "export.run", Permission::CatalogRead, input, MAX_EXPORT, EXPORT_WITHIN)
        .await?;
    Ok((file_name, bytes))
}

#[derive(Deserialize)]
struct Parsed {
    #[serde(default)]
    name: String,
    #[serde(default)]
    books: Vec<Wanted>,
}

#[derive(Deserialize)]
struct Wanted {
    title: String,
    #[serde(default)]
    authors: Vec<String>,
}

/// A book of this library that answers to one the file named.
#[derive(Debug, Serialize, ToSchema)]
pub struct ImportedBook {
    pub work_id: String,
    /// What to put in a list.
    pub edition_id: String,
    pub library_id: String,
    pub title: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WantedBook {
    /// As the file named it.
    pub title: String,
    pub authors: Vec<String>,
    pub found: Option<ImportedBook>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ImportPreview {
    /// What the list might be called.
    pub name: String,
    pub books: Vec<WantedBook>,
}

/// The one book here with this title and, where the file names authors, one of them.
async fn find(app: &App, viewer: &Viewer, title: &str, authors: &[String]) -> Result<Option<ImportedBook>> {
    let wanted = title_key(title);
    if wanted.is_empty() {
        return Ok(None);
    }
    let query = WorkQuery { q: Some(title.to_owned()), page_size: Some(50), ..WorkQuery::default() };
    let found = catalog::list_works(&app.db.read, viewer, &query).await?;
    let fits = |work: &&WorkSummary| {
        let full = format!("{} {}", work.title, work.subtitle.as_deref().unwrap_or_default());
        (title_key(&work.title) == wanted || title_key(&full) == wanted)
            && (authors.is_empty()
                || authors.iter().any(|a| work.authors.iter().any(|b| same_person(a, &b.name))))
    };
    let Some(work) = found.items.iter().find(fits) else { return Ok(None) };
    let edition: Option<String> = db::query_scalar(
        "SELECT id FROM editions WHERE work_id = ? ORDER BY kind = 'audiobook' DESC, id LIMIT 1",
    )
    .bind(&work.id)
    .fetch_optional(&app.db.read)
    .await?;
    Ok(edition.map(|edition_id| ImportedBook {
        work_id: work.id.clone(),
        edition_id,
        library_id: work.library_id.clone(),
        title: work.title.clone(),
    }))
}

/// Has a plugin read a file a person chose, and finds the books it names.
pub async fn import(
    app: &App,
    viewer: &Viewer,
    id: &str,
    file_name: &str,
    content: &[u8],
) -> Result<ImportPreview> {
    let file_name = tidy(file_name, 200).unwrap_or_default();
    let input = json!({ "file_name": file_name, "content_base64": STANDARD.encode(content) });
    let parsed: Parsed =
        app.plugins.call_for_admin(id, "import.parse", Permission::FilesImport, input).await?;
    if parsed.books.len() > MAX_WANTED {
        return Err(AppError::invalid("too_many_books", "A file can name at most 500 books at a time."));
    }
    let mut books = Vec::new();
    for book in parsed.books {
        let Some(title) = tidy(&book.title, 300) else { continue };
        let authors: Vec<String> = book.authors.iter().filter_map(|a| tidy(a, 200)).take(20).collect();
        let found = find(app, viewer, &title, &authors).await?;
        books.push(WantedBook { title, authors, found });
    }
    let name = tidy(&parsed.name, 100).unwrap_or_else(|| "Imported books".into());
    Ok(ImportPreview { name, books })
}
