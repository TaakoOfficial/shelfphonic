//! Smart collections: saved rules whose books are worked out each time they are asked
//! for, by the same query as every other list of books, so a viewer only ever sees what
//! their libraries allow. See docs/decisions/0014-statistics-and-smart-collections.md.

use crate::db;
use crate::db::QueryBuilder;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::rules::Rules;
use crate::catalog::{self, Order, WorkPage, WorkQuery, WorkSort};
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

/// To one owner, or shared, in one library.
const MAX_EACH: i64 = 100;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SmartCollection {
    pub id: String,
    pub library_id: String,
    pub name: String,
    pub description: Option<String>,
    /// Everyone with the library sees it. Otherwise only you.
    pub shared: bool,
    pub rules: Rules,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(FromRow)]
struct Row {
    id: String,
    library_id: String,
    owner_id: Option<String>,
    name: String,
    description: Option<String>,
    #[sqlx(try_from = "db::Json<Rules>")]
    rules: Rules,
    created_at: i64,
    updated_at: i64,
}

impl From<Row> for SmartCollection {
    fn from(row: Row) -> Self {
        Self {
            shared: row.owner_id.is_none(),
            id: row.id,
            library_id: row.library_id,
            name: row.name,
            description: row.description,
            rules: row.rules,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

pub struct New {
    pub library_id: String,
    pub name: String,
    pub description: Option<String>,
    pub shared: bool,
    pub rules: Rules,
}

/// Fields left out stay as they are.
pub struct Change {
    pub name: Option<String>,
    /// Empty text removes it.
    pub description: Option<String>,
    pub rules: Option<Rules>,
}

fn not_found() -> AppError {
    AppError::not_found("smart_collection_not_found", "That smart collection does not exist.")
}

fn tidy_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(AppError::invalid("invalid_name", "Give it a name of up to 200 characters."));
    }
    Ok(name.to_owned())
}

fn tidy_description(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|t| !t.is_empty()).map(|t| t.chars().take(2000).collect())
}

fn stored(rules: &Rules) -> Result<String> {
    rules.check()?;
    let mut rules = rules.clone();
    let grouped = rules.groups.iter_mut().flat_map(|g| g.conditions.iter_mut());
    // Checked with the ends trimmed, so kept that way: spaces would otherwise pad a rule
    // to any size.
    for condition in rules.conditions.iter_mut().chain(grouped) {
        condition.value = condition.value.trim().to_owned();
    }
    serde_json::to_string(&rules).map_err(AppError::internal)
}

/// Those the viewer may see, by name.
pub async fn all(db: &Db, viewer: &Viewer, id: Option<&str>) -> Result<Vec<SmartCollection>> {
    let mut query = QueryBuilder::new(
        "SELECT id, library_id, owner_id, name, description, rules, created_at, updated_at
         FROM smart_collections WHERE (owner_id IS NULL OR owner_id = ",
    );
    query.push_bind(viewer.user_id.clone()).push(")");
    if let Some(id) = id {
        query.push(" AND id = ").push_bind(id.to_owned());
    }
    catalog::push_library_scope(&mut query, viewer, "library_id");
    query.push(" ORDER BY name COLLATE NOCASE, id");
    let rows: Vec<Row> = query.build_query_as().fetch_all(&db.read).await?;
    Ok(rows.into_iter().map(SmartCollection::from).collect())
}

pub async fn get(db: &Db, viewer: &Viewer, id: &str) -> Result<SmartCollection> {
    all(db, viewer, Some(id)).await?.pop().ok_or_else(not_found)
}

/// A shared one takes the same permission as other collections.
fn may_change(viewer: &Viewer, shared: bool) -> Result<()> {
    if !shared || viewer.can_edit() { Ok(()) } else { Err(AppError::forbidden()) }
}

async fn check_library(db: &Db, viewer: &Viewer, library_id: &str) -> Result<()> {
    let mut visible = QueryBuilder::new("SELECT COUNT(*) FROM libraries WHERE id = ");
    visible.push_bind(library_id.to_owned());
    catalog::push_library_scope(&mut visible, viewer, "id");
    if visible.build_query_scalar::<i64>().fetch_one(&db.read).await? == 0 {
        return Err(AppError::not_found("library_not_found", "That library does not exist."));
    }
    Ok(())
}

pub async fn create(db: &Db, viewer: &Viewer, new: New) -> Result<SmartCollection> {
    may_change(viewer, new.shared)?;
    let name = tidy_name(&new.name)?;
    let rules = stored(&new.rules)?;
    check_library(db, viewer, &new.library_id).await?;
    let owner = (!new.shared).then_some(viewer.user_id.as_str());
    let mut tx = db.write.begin().await?;
    let count: i64 = db::query_scalar(
        "SELECT COUNT(*) FROM smart_collections WHERE library_id = ? AND owner_id IS NOT DISTINCT FROM ?",
    )
    .bind(&new.library_id)
    .bind(owner)
    .fetch_one(&mut *tx)
    .await?;
    if count >= MAX_EACH {
        return Err(AppError::invalid("too_many_lists", "There are already 100. Delete one first."));
    }
    let id = new_id();
    db::query(
        "INSERT INTO smart_collections (id, library_id, owner_id, name, description, rules, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
    )
    .bind(&id)
    .bind(&new.library_id)
    .bind(owner)
    .bind(name)
    .bind(tidy_description(new.description.as_deref()))
    .bind(rules)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    get(db, viewer, &id).await
}

pub async fn change(db: &Db, viewer: &Viewer, id: &str, change: Change) -> Result<SmartCollection> {
    let current = get(db, viewer, id).await?;
    may_change(viewer, current.shared)?;
    let name = change.name.as_deref().map(tidy_name).transpose()?.unwrap_or(current.name);
    let description = match change.description {
        Some(text) => tidy_description(Some(&text)),
        None => current.description,
    };
    let rules = stored(change.rules.as_ref().unwrap_or(&current.rules))?;
    db::query(
        "UPDATE smart_collections SET name = ?, description = ?, rules = ?, updated_at = ? WHERE id = ?",
    )
    .bind(name)
    .bind(description)
    .bind(rules)
    .bind(now_ms())
    .bind(id)
    .execute(&db.write)
    .await?;
    get(db, viewer, id).await
}

pub async fn delete(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    may_change(viewer, get(db, viewer, id).await?.shared)?;
    db::query("DELETE FROM smart_collections WHERE id = ?").bind(id).execute(&db.write).await?;
    Ok(())
}

/// Which page of the matching books, and in what order.
#[derive(Default)]
pub struct Page {
    pub sort: Option<WorkSort>,
    pub order: Option<Order>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

/// The books that match rules in a library now, as this viewer sees them.
pub async fn matching(
    db: &Db,
    viewer: &Viewer,
    library_id: String,
    rules: Rules,
    page: Page,
) -> Result<WorkPage> {
    rules.check()?;
    check_library(db, viewer, &library_id).await?;
    let filter = WorkQuery {
        library: Some(library_id),
        rules: Some(rules),
        sort: page.sort,
        order: page.order,
        page: page.page,
        page_size: page.page_size,
        ..WorkQuery::default()
    };
    catalog::list_works(&db.read, viewer, &filter).await
}
