use std::path::PathBuf;

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::catalog::edit;
use crate::db::{new_id, now_ms};
use crate::error::{AppError, ErrorBody, Result};
use crate::jobs::Job;

#[derive(Serialize, ToSchema)]
pub struct Library {
    id: String,
    name: String,
    work_count: i64,
    /// Books whose files are gone.
    missing_count: i64,
    scan_interval_minutes: Option<i64>,
    last_scan_at: Option<i64>,
    /// Empty unless the caller is an administrator.
    locations: Vec<Location>,
}

#[derive(FromRow)]
struct LibraryRow {
    id: String,
    name: String,
    work_count: i64,
    missing_count: i64,
    scan_interval_minutes: Option<i64>,
    last_scan_at: Option<i64>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Location {
    id: String,
    #[serde(skip)]
    library_id: String,
    path: String,
    /// `unknown`, `online` or `offline`, as of the last scan.
    status: String,
    last_error: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLibrary {
    name: String,
    /// Folders on the server.
    paths: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryPatch {
    name: Option<String>,
    /// How often to scan. 0 turns scheduled scans off; otherwise at least 5.
    scan_interval_minutes: Option<i64>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLocation {
    path: String,
}

#[derive(Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ScanOptions {
    /// Read every file again, not only changed ones.
    full: bool,
    /// Accept that a folder which used to hold files is now empty.
    allow_empty: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Purged {
    removed_editions: u64,
}

fn not_found() -> AppError {
    AppError::not_found("library_not_found", "That library does not exist.")
}

fn check_name(raw: &str) -> Result<&str> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(AppError::invalid("invalid_name", "Give the library a name of up to 80 characters."));
    }
    Ok(name)
}

fn name_taken(error: sqlx::Error) -> AppError {
    match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            AppError::conflict("name_taken", "Another library already has that name.")
        }
        _ => error.into(),
    }
}

/// Confirms a folder exists, is allowed, and does not contain our own data.
async fn check_path(app: &Shared, raw: &str) -> Result<String> {
    let raw = raw.trim().to_owned();
    let given = PathBuf::from(&raw);
    if !given.is_absolute() {
        return Err(AppError::invalid("relative_path", "Enter the folder's full path."));
    }
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let unreadable =
            |_| AppError::invalid("folder_unreadable", format!("The server can't open the folder {raw}."));
        let path = dunce::canonicalize(&given).map_err(unreadable)?;
        std::fs::read_dir(&path).map_err(unreadable)?;
        let roots = &app.config.media_roots;
        if !roots.is_empty() && !roots.iter().any(|r| path.starts_with(r)) {
            return Err(AppError::invalid(
                "folder_not_allowed",
                "That folder is outside the ones this server allows (SHELFPHONIC_MEDIA_ROOTS).",
            ));
        }
        if let Ok(data) = dunce::canonicalize(&app.config.data_dir)
            && (data.starts_with(&path) || path.starts_with(&data))
        {
            return Err(AppError::invalid(
                "folder_holds_data",
                "Choose a folder separate from Shelfphonic's data folder.",
            ));
        }
        path.to_str()
            .map(str::to_owned)
            .ok_or_else(|| AppError::invalid("folder_unreadable", "That folder's name isn't valid UTF-8."))
    })
    .await
    .map_err(AppError::internal)?
}

async fn load(app: &Shared, viewer: &Viewer, id: Option<&str>) -> Result<Vec<Library>> {
    let rows: Vec<LibraryRow> = sqlx::query_as(
        "SELECT l.id, l.name, l.scan_interval_minutes, l.last_scan_at,
                (SELECT COUNT(*) FROM works w WHERE w.library_id = l.id) AS work_count,
                (SELECT COUNT(DISTINCT e.work_id) FROM storage_locations s
                 JOIN editions e ON e.location_id = s.id
                 WHERE s.library_id = l.id AND e.status = 'missing') AS missing_count
         FROM libraries l
         WHERE (?1 IS NULL OR l.id = ?1)
           AND (?2 OR l.id IN (SELECT library_id FROM user_libraries WHERE user_id = ?3))
         ORDER BY l.name",
    )
    .bind(id)
    .bind(viewer.sees_all_libraries())
    .bind(&viewer.user_id)
    .fetch_all(&app.db.write)
    .await?;
    let mut locations: Vec<Location> = if viewer.is_admin() {
        sqlx::query_as("SELECT id, library_id, path, status, last_error FROM storage_locations ORDER BY id")
            .fetch_all(&app.db.write)
            .await?
    } else {
        Vec::new()
    };
    Ok(rows
        .into_iter()
        .map(|row| Library {
            locations: locations.extract_if(.., |l| l.library_id == row.id).collect(),
            id: row.id,
            name: row.name,
            work_count: row.work_count,
            missing_count: row.missing_count,
            scan_interval_minutes: row.scan_interval_minutes,
            last_scan_at: row.last_scan_at,
        })
        .collect())
}

async fn load_one(app: &Shared, viewer: &Viewer, id: &str) -> Result<Private<Library>> {
    load(app, viewer, Some(id)).await?.pop().map(Private).ok_or_else(not_found)
}

async fn require_idle(app: &Shared, id: &str) -> Result<()> {
    if app.jobs.is_scanning(id).await? {
        return Err(AppError::conflict(
            "library_scanning",
            "This library is being scanned. Cancel the scan first.",
        ));
    }
    Ok(())
}

/// Libraries you can see
#[utoipa::path(get, path = "/libraries", tag = "libraries", responses((status = 200, body = [Library])))]
pub async fn list(State(app): State<Shared>, viewer: Viewer) -> Result<Private<Vec<Library>>> {
    load(&app, &viewer, None).await.map(Private)
}

/// Create a library and scan it
#[utoipa::path(post, path = "/libraries", tag = "libraries", request_body = NewLibrary,
    responses((status = 200, body = Library), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn create(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Body(body): Body<NewLibrary>,
) -> Result<Private<Library>> {
    let name = check_name(&body.name)?;
    if body.paths.is_empty() || body.paths.len() > 50 {
        return Err(AppError::invalid("folders_required", "Choose between 1 and 50 folders."));
    }
    let mut paths = Vec::new();
    for raw in &body.paths {
        let path = check_path(&app, raw).await?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    let (id, now) = (new_id(), now_ms());
    let mut tx = app.db.write.begin().await?;
    sqlx::query("INSERT INTO libraries (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)")
        .bind(&id)
        .bind(name)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(name_taken)?;
    for path in paths {
        sqlx::query(
            "INSERT INTO storage_locations (id, library_id, provider, path, created_at) VALUES (?, ?, 'local', ?, ?)",
        )
        .bind(new_id())
        .bind(&id)
        .bind(path)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "library.created",
        Some(&id),
        Some(&client),
    )
    .await;
    load_one(&app, &admin, &id).await
}

/// Rename a library or change its schedule
#[utoipa::path(patch, path = "/libraries/{id}", tag = "libraries", params(("id" = String, Path)),
    request_body = LibraryPatch,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn update(
    State(app): State<Shared>,
    Admin(admin): Admin,
    Path(id): Path<String>,
    Body(body): Body<LibraryPatch>,
) -> Result<Private<Library>> {
    let name = body.name.as_deref().map(check_name).transpose()?;
    if body.scan_interval_minutes.is_some_and(|m| m != 0 && !(5..=525_600).contains(&m)) {
        return Err(AppError::invalid("invalid_interval", "Scan at most every 5 minutes, or 0 for never."));
    }
    let done = sqlx::query(
        "UPDATE libraries SET name = COALESCE(?2, name), updated_at = ?4,
           scan_interval_minutes = CASE WHEN ?3 IS NULL THEN scan_interval_minutes ELSE NULLIF(?3, 0) END
         WHERE id = ?1",
    )
    .bind(&id)
    .bind(name)
    .bind(body.scan_interval_minutes)
    .bind(now_ms())
    .execute(&app.db.write)
    .await
    .map_err(name_taken)?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    load_one(&app, &admin, &id).await
}

/// Delete a library. Its media files are not touched.
#[utoipa::path(delete, path = "/libraries/{id}", tag = "libraries", params(("id" = String, Path)),
    responses((status = 204), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn delete(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    require_idle(&app, &id).await?;
    let mut tx = app.db.write.begin().await?;
    let done = sqlx::query("DELETE FROM libraries WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    crate::catalog::write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "library.deleted",
        Some(&id),
        Some(&client),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Add a folder to a library and scan it
#[utoipa::path(post, path = "/libraries/{id}/locations", tag = "libraries", params(("id" = String, Path)),
    request_body = NewLocation,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn add_location(
    State(app): State<Shared>,
    Admin(admin): Admin,
    Path(id): Path<String>,
    Body(body): Body<NewLocation>,
) -> Result<Private<Library>> {
    load_one(&app, &admin, &id).await?;
    let path = check_path(&app, &body.path).await?;
    sqlx::query(
        "INSERT INTO storage_locations (id, library_id, provider, path, created_at) VALUES (?, ?, 'local', ?, ?)
         ON CONFLICT (library_id, path) DO NOTHING",
    )
    .bind(new_id())
    .bind(&id)
    .bind(path)
    .bind(now_ms())
    .execute(&app.db.write)
    .await?;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    load_one(&app, &admin, &id).await
}

/// Remove a folder and its books from a library. Its media files are not touched.
#[utoipa::path(delete, path = "/libraries/{id}/locations/{location_id}", tag = "libraries",
    params(("id" = String, Path), ("location_id" = String, Path)),
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn remove_location(
    State(app): State<Shared>,
    Admin(admin): Admin,
    Path((id, location_id)): Path<(String, String)>,
) -> Result<Private<Library>> {
    require_idle(&app, &id).await?;
    let mut tx = app.db.write.begin().await?;
    let done = sqlx::query("DELETE FROM storage_locations WHERE id = ? AND library_id = ?")
        .bind(&location_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("location_not_found", "That folder isn't part of this library."));
    }
    sqlx::query(
        "DELETE FROM works WHERE library_id = ? AND NOT EXISTS (SELECT 1 FROM editions WHERE work_id = works.id)",
    )
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    crate::catalog::write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    load_one(&app, &admin, &id).await
}

/// Look for new, changed and missing books. Returns the current scan if one is unfinished.
#[utoipa::path(post, path = "/libraries/{id}/scan", tag = "libraries", params(("id" = String, Path)),
    request_body = ScanOptions, responses((status = 200, body = Job), (status = 404, body = ErrorBody)))]
pub async fn scan(
    State(app): State<Shared>,
    Admin(admin): Admin,
    Path(id): Path<String>,
    Body(body): Body<ScanOptions>,
) -> Result<Private<Job>> {
    load_one(&app, &admin, &id).await?;
    app.jobs.enqueue_scan(&id, body.full, body.allow_empty, Some(&admin.user_id)).await.map(Private)
}

/// Forget books whose files are gone
#[utoipa::path(delete, path = "/libraries/{id}/missing", tag = "libraries", params(("id" = String, Path)),
    responses((status = 200, body = Purged), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn purge_missing(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
) -> Result<Private<Purged>> {
    load_one(&app, &admin, &id).await?;
    require_idle(&app, &id).await?;
    let removed_editions = edit::purge_missing(&app.db, &id).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "library.purged",
        Some(&id),
        Some(&client),
    )
    .await;
    Ok(Private(Purged { removed_editions }))
}
