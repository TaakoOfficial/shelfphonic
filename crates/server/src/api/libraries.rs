use crate::db;
use crate::db::{Conn, QueryBuilder};
use std::path::PathBuf;

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use shelfphonic_storage::{S3Config, StorageProvider};
use sqlx::FromRow;
use utoipa::ToSchema;

use super::plugin_folders::{self, NewPluginFolder};
use super::webdav::{self, NewWebDav};
use super::{Body, Path, Private, Shared};
use crate::audit;
use crate::auth::Viewer;
use crate::auth::extract::{Admin, ClientInfo};
use crate::catalog::{self, edit};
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
    /// `local` for a folder on the server, `s3` for one in a bucket, `webdav` for one on
    /// a WebDAV server, `plugin` for one a storage plugin offers.
    kind: String,
    path: String,
    /// `unknown`, `online` or `offline`, as of the last scan.
    status: String,
    last_error: Option<String>,
    /// Set while the folder is left alone because it kept failing.
    #[sqlx(skip)]
    left_alone: Option<LeftAlone>,
}

#[derive(Serialize, ToSchema)]
pub struct LeftAlone {
    /// Until it is tried again. A scan someone asks for tries at once.
    retry_in_seconds: u64,
    reason: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLibrary {
    name: String,
    /// Folders on the server.
    #[serde(default)]
    paths: Vec<String>,
    /// A folder in a bucket, in place of or besides those.
    s3: Option<NewS3>,
    /// A folder on a WebDAV server, likewise.
    webdav: Option<NewWebDav>,
    /// A folder a storage plugin offers, likewise.
    plugin: Option<NewPluginFolder>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewS3 {
    /// Such as `https://s3.eu-central-1.amazonaws.com` or a server of your own.
    endpoint: String,
    /// `us-east-1` if left empty, which most servers other than Amazon's accept.
    #[serde(default)]
    region: String,
    bucket: String,
    /// The folder in the bucket. All of it if left empty.
    #[serde(default)]
    prefix: String,
    access_key: String,
    secret_key: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct S3Keys {
    access_key: String,
    secret_key: String,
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
pub(super) async fn check_path(app: &Shared, raw: &str) -> Result<String> {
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

/// A bucket whose settings were shown to work.
struct CheckedBucket {
    config: S3Config,
    /// How it is shown, and what makes it the same folder as another.
    path: String,
}

fn bucket_error(reason: impl std::fmt::Display) -> AppError {
    AppError::invalid("bucket_unreachable", format!("The bucket can't be used: {reason}."))
}

async fn check_bucket(app: &Shared, new: &NewS3) -> Result<CheckedBucket> {
    let or = |value: &str, other: &str| {
        let value = value.trim();
        if value.is_empty() { other.to_owned() } else { value.to_owned() }
    };
    let config = S3Config {
        endpoint: new.endpoint.trim().to_owned(),
        region: or(&new.region, "us-east-1"),
        bucket: new.bucket.trim().to_owned(),
        prefix: new.prefix.trim().trim_matches('/').to_owned(),
        access_key: new.access_key.trim().to_owned(),
        secret_key: new.secret_key.trim().to_owned(),
    };
    app.storage.try_out(&config).map_err(bucket_error)?.health().await.map_err(bucket_error)?;
    let server = config.endpoint.split_once("://").map_or("", |(_, rest)| rest.trim_end_matches('/'));
    let path = format!("s3://{server}/{}/{}", config.bucket, config.prefix);
    Ok(CheckedBucket { path: path.trim_end_matches('/').to_owned(), config })
}

async fn insert_bucket(app: &Shared, tx: &mut Conn, library_id: &str, bucket: &CheckedBucket) -> Result<()> {
    let id = new_id();
    let config = &bucket.config;
    let credentials = app.storage.seal(&id, config).map_err(AppError::internal)?;
    db::query(
        "INSERT INTO storage_locations (id, library_id, provider, path, created_at) VALUES (?, ?, 's3', ?, ?)",
    )
    .bind(&id)
    .bind(library_id)
    .bind(&bucket.path)
    .bind(now_ms())
    .execute(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::conflict("bucket_added", "That bucket folder is already part of this library.")
        }
        _ => e.into(),
    })?;
    db::query(
        "INSERT INTO s3_locations (location_id, endpoint, region, bucket, prefix, credentials)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&config.endpoint)
    .bind(&config.region)
    .bind(&config.bucket)
    .bind(&config.prefix)
    .bind(credentials)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

async fn load(app: &Shared, viewer: &Viewer, id: Option<&str>) -> Result<Vec<Library>> {
    // The counts are of the books this person may see.
    let mut query = QueryBuilder::new(
        "SELECT l.id, l.name, l.scan_interval_minutes, l.last_scan_at,
                (SELECT COUNT(*) FROM works w WHERE w.library_id = l.id",
    );
    catalog::push_scope(&mut query, viewer);
    query.push(
        ") AS work_count,
                (SELECT COUNT(DISTINCT e.work_id) FROM storage_locations s
                 JOIN editions e ON e.location_id = s.id JOIN works w ON w.id = e.work_id
                 WHERE s.library_id = l.id AND e.status = 'missing'",
    );
    catalog::push_scope(&mut query, viewer);
    query.push(") AS missing_count FROM libraries l WHERE 1 = 1");
    if let Some(id) = id {
        query.push(" AND l.id = ").push_bind(id.to_owned());
    }
    catalog::push_library_scope(&mut query, viewer, "l.id");
    query.push(" ORDER BY l.name");
    let rows: Vec<LibraryRow> = query.build_query_as().fetch_all(&app.db.write).await?;
    let mut locations: Vec<Location> = if viewer.is_admin() {
        db::query_as(
            "SELECT id, library_id, provider AS kind, path, status, last_error FROM storage_locations
             ORDER BY id",
        )
        .fetch_all(&app.db.write)
        .await?
    } else {
        Vec::new()
    };
    for location in &mut locations {
        location.left_alone = app.storage.resting(&location.id).await.map(|resting| LeftAlone {
            retry_in_seconds: resting.retry_in.as_secs(),
            reason: resting.reason,
        });
    }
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

pub(super) async fn load_one(app: &Shared, viewer: &Viewer, id: &str) -> Result<Private<Library>> {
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
    let folders = body.paths.len()
        + usize::from(body.s3.is_some())
        + usize::from(body.webdav.is_some())
        + usize::from(body.plugin.is_some());
    if folders == 0 || folders > 50 {
        return Err(AppError::invalid("folders_required", "Choose between 1 and 50 folders."));
    }
    let mut paths = Vec::new();
    for raw in &body.paths {
        let path = check_path(&app, raw).await?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    // Before anything is written: it asks the storage server.
    let bucket = match &body.s3 {
        Some(new) => Some(check_bucket(&app, new).await?),
        None => None,
    };
    let remote_folder = match &body.webdav {
        Some(new) => Some(webdav::check(&app, new).await?),
        None => None,
    };
    let plugin_folder = match &body.plugin {
        Some(new) => Some(plugin_folders::check(&app, new).await?),
        None => None,
    };
    let (id, now) = (new_id(), now_ms());
    let mut tx = app.db.write.begin().await?;
    db::query("INSERT INTO libraries (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)")
        .bind(&id)
        .bind(name)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(name_taken)?;
    crate::instance::check_libraries(&mut tx).await?;
    for path in paths {
        db::query(
            "INSERT INTO storage_locations (id, library_id, provider, path, created_at) VALUES (?, ?, 'local', ?, ?)",
        )
        .bind(new_id())
        .bind(&id)
        .bind(path)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(bucket) = &bucket {
        insert_bucket(&app, &mut tx, &id, bucket).await?;
    }
    if let Some(folder) = &remote_folder {
        webdav::insert(&app, &mut tx, &id, folder).await?;
    }
    if let Some(folder) = &plugin_folder {
        plugin_folders::insert(&mut tx, &id, folder).await?;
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
    let done = db::query(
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
    let locations: Vec<String> = db::query_scalar("SELECT id FROM storage_locations WHERE library_id = ?")
        .bind(&id)
        .fetch_all(&app.db.read)
        .await?;
    let mut tx = app.db.write.begin().await?;
    let done = db::query("DELETE FROM libraries WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(not_found());
    }
    crate::catalog::write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    for location in locations {
        app.storage.forget(&location).await;
    }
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
    db::query(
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

/// Add a folder in an S3 bucket to a library and scan it
#[utoipa::path(post, path = "/libraries/{id}/s3", tag = "libraries", params(("id" = String, Path)),
    request_body = NewS3,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody),
              (status = 422, body = ErrorBody)))]
pub async fn add_bucket(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path(id): Path<String>,
    Body(body): Body<NewS3>,
) -> Result<Private<Library>> {
    load_one(&app, &admin, &id).await?;
    let bucket = check_bucket(&app, &body).await?;
    let mut tx = app.db.write.begin().await?;
    insert_bucket(&app, &mut tx, &id, &bucket).await?;
    tx.commit().await?;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "storage.added",
        Some(&id),
        Some(&client),
    )
    .await;
    load_one(&app, &admin, &id).await
}

/// Replace the keys for a bucket, after checking that the new ones work
#[utoipa::path(put, path = "/libraries/{id}/locations/{location_id}/keys", tag = "libraries",
    params(("id" = String, Path), ("location_id" = String, Path)), request_body = S3Keys,
    responses((status = 200, body = Library), (status = 404, body = ErrorBody), (status = 422, body = ErrorBody)))]
pub async fn set_keys(
    State(app): State<Shared>,
    Admin(admin): Admin,
    client: ClientInfo,
    Path((id, location_id)): Path<(String, String)>,
    Body(body): Body<S3Keys>,
) -> Result<Private<Library>> {
    let missing = || AppError::not_found("location_not_found", "That bucket isn't part of this library.");
    let ours: bool =
        db::query_scalar("SELECT EXISTS (SELECT 1 FROM storage_locations WHERE id = ? AND library_id = ?)")
            .bind(&location_id)
            .bind(&id)
            .fetch_one(&app.db.read)
            .await?;
    let saved =
        app.storage.settings(&app.db.read, &location_id).await?.filter(|_| ours).ok_or_else(missing)?;
    let config = S3Config {
        access_key: body.access_key.trim().to_owned(),
        secret_key: body.secret_key.trim().to_owned(),
        ..saved
    };
    app.storage.try_out(&config).map_err(bucket_error)?.health().await.map_err(bucket_error)?;
    let credentials = app.storage.seal(&location_id, &config).map_err(AppError::internal)?;
    db::query("UPDATE s3_locations SET credentials = ? WHERE location_id = ?")
        .bind(credentials)
        .bind(&location_id)
        .execute(&app.db.write)
        .await?;
    app.storage.reload(&location_id).await;
    app.jobs.enqueue_scan(&id, false, false, Some(&admin.user_id)).await?;
    audit::record(
        &app.db,
        Some((&admin.user_id, &admin.username)),
        "storage.keys_changed",
        Some(&location_id),
        Some(&client),
    )
    .await;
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
    let done = db::query("DELETE FROM storage_locations WHERE id = ? AND library_id = ?")
        .bind(&location_id)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("location_not_found", "That folder isn't part of this library."));
    }
    db::query(
        "DELETE FROM works WHERE library_id = ? AND NOT EXISTS (SELECT 1 FROM editions WHERE work_id = works.id)",
    )
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    crate::catalog::write::delete_orphans(&mut tx).await?;
    tx.commit().await?;
    app.storage.forget(&location_id).await;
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
    // Someone who asks for a scan wants the storage tried now, not when its wait is over.
    let locations: Vec<String> = db::query_scalar("SELECT id FROM storage_locations WHERE library_id = ?")
        .bind(&id)
        .fetch_all(&app.db.read)
        .await?;
    for location in locations {
        app.storage.wake(&location).await;
    }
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
