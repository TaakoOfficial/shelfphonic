//! Smart collections, shown to apps as collections they can't change. Each costs a search
//! and every book in it is sent in full, so how many, and how many books of each, are
//! limited. One that matches nothing is left out.

use serde_json::{Value, json};

use super::{Shared, shape};
use crate::auth::Viewer;
use crate::catalog::items::{self, ItemQuery, ItemSort};
use crate::error::{AppError, Result};
use crate::smart::{self, SmartCollection};

const MOST_COLLECTIONS: usize = 10;
const MOST_BOOKS: i64 = 50;

async fn shaped(app: &Shared, viewer: &Viewer, one: &SmartCollection) -> Result<Value> {
    let query = ItemQuery {
        library: Some(&one.library_id),
        rules: Some(&one.rules),
        sort: ItemSort::Title,
        limit: Some(MOST_BOOKS),
        ..Default::default()
    };
    let mut books = Vec::new();
    for (item, _) in items::list(&app.db.read, viewer, &query).await?.items {
        books.push(shape::full(&item, &items::contents(&app.db.read, &item).await?));
    }
    Ok(json!({
        "id": one.id,
        "libraryId": one.library_id,
        "name": one.name,
        "description": one.description,
        "lastUpdate": one.updated_at,
        "createdAt": one.created_at,
        "books": books,
    }))
}

/// Those of one library, or of all.
pub async fn collections(app: &Shared, viewer: &Viewer, library: Option<&str>) -> Result<Vec<Value>> {
    let mut all = smart::all(&app.db, viewer, None).await?;
    all.retain(|one| library.is_none_or(|library| one.library_id == library));
    all.truncate(MOST_COLLECTIONS);
    let mut out = Vec::new();
    for one in &all {
        let value = shaped(app, viewer, one).await?;
        if value["books"].as_array().is_some_and(|books| !books.is_empty()) {
            out.push(value);
        }
    }
    Ok(out)
}

pub async fn collection(app: &Shared, viewer: &Viewer, id: &str) -> Result<Option<Value>> {
    match smart::all(&app.db, viewer, Some(id)).await?.pop() {
        Some(one) => Ok(Some(shaped(app, viewer, &one).await?)),
        None => Ok(None),
    }
}

/// Refuses a change to a smart collection with a reason, rather than saying it is not there.
pub async fn refuse_change(app: &Shared, viewer: &Viewer, id: &str) -> Result<()> {
    if smart::all(&app.db, viewer, Some(id)).await?.is_empty() {
        return Ok(());
    }
    Err(AppError::invalid("smart_collection", "Smart collections are changed in the browser."))
}
