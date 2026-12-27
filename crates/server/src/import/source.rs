//! Reads an Audiobookshelf backup. Everything in it is untrusted, and columns are cast
//! because SQLite lets any of them hold anything.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

use futures::stream::BoxStream;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, FromRow};

use crate::auth::Role;
use crate::error::{AppError, Result};

const DATABASE: &str = "absdatabase.sqlite";

fn not_a_backup() -> AppError {
    AppError::invalid(
        "not_a_backup",
        "That isn't a backup from Audiobookshelf 2.3 or newer. Its name ends in .audiobookshelf.",
    )
}

pub fn unreadable(error: sqlx::Error) -> AppError {
    tracing::warn!(%error, "could not read an Audiobookshelf backup");
    AppError::invalid(
        "unreadable_backup",
        "The database in that backup can't be read. It may be damaged, or from a version Shelfphonic doesn't know.",
    )
}

/// Copies the database out of a backup, which is a ZIP file. `room` is what the server's
/// storage limit leaves, if it has one.
pub fn extract(archive: &File, database: &mut File, room: Option<u64>) -> Result<()> {
    let mut archive = archive;
    archive.rewind()?;
    let mut zip = zip::ZipArchive::new(archive).map_err(|_| not_a_backup())?;
    let entry = zip.by_name(DATABASE).map_err(|_| not_a_backup())?;
    // The size a ZIP file declares proves nothing.
    let most = room.map_or(u64::MAX, |room| room.saturating_add(1));
    let copied = std::io::copy(&mut entry.take(most), database).map_err(|_| not_a_backup())?;
    if room.is_some_and(|room| copied > room) {
        return Err(AppError::storage_limit());
    }
    database.flush()?;
    let mut magic = [0u8; 16];
    database.rewind()?;
    match database.read_exact(&mut magic) {
        Ok(()) if magic == *b"SQLite format 3\0" => Ok(()),
        _ => Err(not_a_backup()),
    }
}

pub fn millis(seconds: f64) -> i64 {
    // Casting saturates, and turns NaN into 0.
    (seconds * 1000.0).round().max(0.0) as i64
}

pub struct Person {
    pub id: String,
    pub username: String,
    pub password_hash: Option<String>,
    pub role: Role,
    pub is_active: bool,
    pub can_download: bool,
    pub can_edit: bool,
    /// None means all of them.
    pub libraries: Option<Vec<String>>,
    /// Kept from some books by tag, or from explicit ones.
    pub limited: bool,
}

#[derive(FromRow)]
struct UserRow {
    id: String,
    username: Option<String>,
    pash: Option<String>,
    kind: Option<String>,
    is_active: bool,
    is_locked: bool,
    permissions: Option<String>,
    bookmarks: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Permissions {
    download: bool,
    update: bool,
    access_all_libraries: bool,
    access_all_tags: bool,
    access_explicit_content: bool,
    libraries_accessible: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BookmarkJson {
    library_item_id: String,
    time: f64,
    #[serde(default)]
    title: String,
    created_at: Option<f64>,
}

pub struct Bookmark {
    pub user_id: String,
    pub item_id: String,
    pub seconds: i64,
    pub title: String,
    pub created_at: Option<i64>,
}

/// A book.
#[derive(FromRow)]
pub struct Item {
    pub id: String,
    pub media_id: String,
    pub library_id: String,
    pub folder_id: String,
    /// Relative to its folder.
    pub path: String,
    pub title: String,
    pub duration_s: f64,
    pub asin: Option<String>,
    pub isbn: Option<String>,
    pub has_audio: bool,
    #[sqlx(skip)]
    pub authors: Vec<String>,
}

#[derive(FromRow)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub library: String,
}

/// A collection, or a playlist if someone owns it.
pub struct SourceList {
    pub id: String,
    pub owner_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub created_at: Option<i64>,
    /// Media ids, in order.
    pub media_ids: Vec<String>,
}

#[derive(FromRow)]
struct ListRow {
    id: String,
    owner_id: Option<String>,
    name: String,
    description: Option<String>,
    created_at: Option<i64>,
}

#[derive(FromRow)]
pub struct Progress {
    pub user_id: String,
    pub media_id: String,
    pub podcast: bool,
    pub position_s: f64,
    pub finished: bool,
    /// Has a place in an ebook.
    pub reading: bool,
    pub finished_at: Option<i64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

#[derive(FromRow)]
pub struct SessionRow {
    id: String,
    pub user_id: String,
    pub media_id: String,
    player: Option<String>,
    start_s: f64,
    position_s: f64,
    listened_s: f64,
    day: Option<String>,
    started_at: Option<i64>,
    updated_at: Option<i64>,
    device_id: Option<String>,
    client_name: Option<String>,
    client_version: Option<String>,
    device_name: Option<String>,
    device_version: Option<String>,
    manufacturer: Option<String>,
    model: Option<String>,
}

pub struct Session {
    pub id: String,
    pub user_id: String,
    pub media_id: String,
    pub player: Option<String>,
    pub start_s: f64,
    pub position_s: f64,
    pub listened_s: f64,
    pub day: Option<String>,
    pub started_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub device: Value,
}

impl SessionRow {
    pub fn into_session(self) -> Session {
        let short = |text: &str| text.chars().take(200).collect::<String>();
        let text = |text: &Option<String>| text.as_deref().map(short).unwrap_or_default();
        let sdk: i64 = self.device_version.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
        Session {
            device: json!({
                // The same shape as for apps that connect here.
                "id": text(&self.device_id),
                "deviceId": text(&self.device_id),
                "clientName": text(&self.client_name),
                "clientVersion": text(&self.client_version),
                "deviceName": text(&self.device_name),
                "manufacturer": text(&self.manufacturer),
                "model": text(&self.model),
                "sdkVersion": sdk.to_string(),
            }),
            id: self.id,
            user_id: self.user_id,
            media_id: self.media_id,
            player: self.player.as_deref().map(short),
            start_s: self.start_s,
            position_s: self.position_s,
            listened_s: self.listened_s,
            day: self.day,
            started_at: self.started_at,
            updated_at: self.updated_at,
        }
    }
}

/// Everything except the listening history, which can be long.
pub struct Backup {
    pool: SqlitePool,
    pub version: Option<String>,
    pub people: Vec<Person>,
    pub bookmarks: Vec<Bookmark>,
    pub folders: Vec<Folder>,
    pub items: Vec<Item>,
    pub progress: Vec<Progress>,
    pub lists: Vec<SourceList>,
}

/// Dates are text such as `2026-12-23 16:32:10.168 +00:00`, always in UTC.
fn ms(column: &str) -> String {
    format!("CAST(ROUND(unixepoch(substr({column}, 1, 23), 'subsec') * 1000) AS INTEGER)")
}

fn seconds(column: &str) -> String {
    format!("CAST(COALESCE({column}, 0) AS REAL)")
}

fn flag(column: &str) -> String {
    format!("COALESCE(CAST({column} AS INTEGER), 0) <> 0")
}

impl Backup {
    pub async fn open(path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .immutable(true)
            .pragma("trusted_schema", "OFF");
        let pool =
            SqlitePoolOptions::new().max_connections(1).connect_with(options).await.map_err(unreadable)?;
        match Self::load(&pool).await {
            Ok(load) => Ok(load),
            Err(error) => {
                pool.close().await;
                Err(unreadable(error))
            }
        }
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    async fn load(pool: &SqlitePool) -> sqlx::Result<Self> {
        let version =
            sqlx::query_scalar("SELECT CAST(value AS TEXT) FROM migrationsMeta WHERE key = 'version'")
                .fetch_optional(pool)
                .await
                // Added in a later version than the oldest one that can be read.
                .unwrap_or_default();
        let users: Vec<UserRow> = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT CAST(id AS TEXT) AS id, CAST(username AS TEXT) AS username, CAST(pash AS TEXT) AS pash,
                    CAST(type AS TEXT) AS kind, {} AS is_active, {} AS is_locked,
                    CAST(permissions AS TEXT) AS permissions, CAST(bookmarks AS TEXT) AS bookmarks
             FROM users WHERE id IS NOT NULL ORDER BY createdAt, id",
            flag("isActive"),
            flag("isLocked"),
        )))
        .fetch_all(pool)
        .await?;
        // Early versions didn't store a book's length, only that of each of its files.
        let stored: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('books') WHERE name = 'duration')",
        )
        .fetch_one(pool)
        .await?;
        let duration = if stored {
            "b.duration"
        } else {
            "(SELECT SUM(CAST(f.value ->> '$.duration' AS REAL))
              FROM json_each(CASE WHEN json_valid(b.audioFiles) THEN b.audioFiles ELSE '[]' END) f
              WHERE CASE WHEN f.type = 'object' THEN COALESCE(f.value ->> '$.exclude', 0) = 0 ELSE 0 END)"
        };
        let mut items: Vec<Item> = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT CAST(i.id AS TEXT) AS id, CAST(b.id AS TEXT) AS media_id,
                    COALESCE(CAST(i.libraryId AS TEXT), '') AS library_id,
                    COALESCE(CAST(i.libraryFolderId AS TEXT), '') AS folder_id,
                    COALESCE(CAST(i.relPath AS TEXT), '') AS path, COALESCE(CAST(b.title AS TEXT), '') AS title,
                    {} AS duration_s, CAST(b.asin AS TEXT) AS asin, CAST(b.isbn AS TEXT) AS isbn,
                    CASE WHEN json_valid(b.audioFiles) THEN COALESCE(json_array_length(b.audioFiles), 0) > 0
                         ELSE 0 END AS has_audio
             FROM libraryItems i JOIN books b ON b.id = i.mediaId WHERE i.mediaType = 'book'",
            seconds(duration),
        )))
        .fetch_all(pool)
        .await?;
        let mut authors: HashMap<String, Vec<String>> = HashMap::new();
        for (book, name) in sqlx::query_as::<_, (String, String)>(
            "SELECT CAST(l.bookId AS TEXT), CAST(a.name AS TEXT) FROM bookAuthors l
             JOIN authors a ON a.id = l.authorId WHERE l.bookId IS NOT NULL AND a.name IS NOT NULL",
        )
        .fetch_all(pool)
        .await?
        {
            authors.entry(book).or_default().push(name);
        }
        for item in &mut items {
            item.path = item.path.replace('\\', "/").trim_matches('/').to_owned();
            item.authors = authors.remove(&item.media_id).unwrap_or_default();
        }
        let folders = sqlx::query_as(
            "SELECT CAST(f.id AS TEXT) AS id, COALESCE(CAST(f.path AS TEXT), '') AS path,
                    COALESCE(CAST(l.name AS TEXT), '') AS library
             FROM libraryFolders f JOIN libraries l ON l.id = f.libraryId WHERE l.mediaType = 'book'
             ORDER BY l.displayOrder, f.path",
        )
        .fetch_all(pool)
        .await?;
        let progress = sqlx::query_as(AssertSqlSafe(format!(
            "SELECT CAST(userId AS TEXT) AS user_id, CAST(mediaItemId AS TEXT) AS media_id,
                    COALESCE(mediaItemType, '') <> 'book' AS podcast, {} AS position_s, {} AS finished,
                    {} > 0 AS reading, {} AS finished_at, {} AS created_at, {} AS updated_at
             FROM mediaProgresses WHERE userId IS NOT NULL AND mediaItemId IS NOT NULL",
            seconds("currentTime"),
            flag("isFinished"),
            seconds("ebookProgress"),
            ms("finishedAt"),
            ms("createdAt"),
            ms("updatedAt"),
        )))
        .fetch_all(pool)
        .await?;
        let explicit_books: bool = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT EXISTS (SELECT 1 FROM books WHERE {})",
            flag("explicit")
        )))
        .fetch_one(pool)
        .await?;
        let mut lists = source_lists(
            pool,
            "SELECT CAST(id AS TEXT) AS id, NULL AS owner_id, COALESCE(CAST(name AS TEXT), '') AS name,
                    CAST(description AS TEXT) AS description, {created} AS created_at
             FROM collections WHERE id IS NOT NULL ORDER BY name, id",
            "SELECT CAST(collectionId AS TEXT), CAST(bookId AS TEXT) FROM collectionBooks
             WHERE collectionId IS NOT NULL AND bookId IS NOT NULL ORDER BY collectionId, \"order\"",
        )
        .await?;
        lists.extend(
            source_lists(
                pool,
                "SELECT CAST(id AS TEXT) AS id, CAST(userId AS TEXT) AS owner_id,
                        COALESCE(CAST(name AS TEXT), '') AS name, CAST(description AS TEXT) AS description,
                        {created} AS created_at
                 FROM playlists WHERE id IS NOT NULL AND userId IS NOT NULL ORDER BY name, id",
                "SELECT CAST(playlistId AS TEXT), CAST(mediaItemId AS TEXT) FROM playlistMediaItems
                 WHERE playlistId IS NOT NULL AND mediaItemId IS NOT NULL AND mediaItemType = 'book'
                 ORDER BY playlistId, \"order\"",
            )
            .await?,
        );
        let bookmarks = users.iter().flat_map(bookmarks_of).collect();
        let people = users.into_iter().filter_map(|u| person(u, explicit_books)).collect();
        Ok(Self { pool: pool.clone(), version, people, bookmarks, folders, items, progress, lists })
    }

    /// Everything anyone listened to, one person after another.
    pub fn sessions(&self) -> BoxStream<'_, sqlx::Result<SessionRow>> {
        sqlx::query_as(AssertSqlSafe(format!(
            "SELECT CAST(s.id AS TEXT) AS id, CAST(s.userId AS TEXT) AS user_id,
                    CAST(s.mediaItemId AS TEXT) AS media_id, CAST(s.mediaPlayer AS TEXT) AS player,
                    {} AS start_s, {} AS position_s, {} AS listened_s, CAST(s.date AS TEXT) AS day,
                    {} AS started_at, {} AS updated_at, CAST(d.deviceId AS TEXT) AS device_id,
                    CAST(d.clientName AS TEXT) AS client_name, CAST(d.clientVersion AS TEXT) AS client_version,
                    CAST(d.deviceName AS TEXT) AS device_name, CAST(d.deviceVersion AS TEXT) AS device_version,
                    CASE WHEN json_valid(d.extraData)
                         THEN CAST(d.extraData ->> '$.manufacturer' AS TEXT) END AS manufacturer,
                    CASE WHEN json_valid(d.extraData) THEN CAST(d.extraData ->> '$.model' AS TEXT) END AS model
             FROM playbackSessions s LEFT JOIN devices d ON d.id = s.deviceId
             WHERE s.mediaItemType = 'book' AND s.timeListening > 0
               AND s.id IS NOT NULL AND s.userId IS NOT NULL AND s.mediaItemId IS NOT NULL
             ORDER BY s.userId",
            seconds("s.startTime"),
            seconds("s.currentTime"),
            seconds("s.timeListening"),
            ms("s.createdAt"),
            ms("s.updatedAt"),
        )))
        .fetch(&self.pool)
    }
}

async fn source_lists(pool: &SqlitePool, lists: &str, entries: &str) -> sqlx::Result<Vec<SourceList>> {
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    for (list, media) in
        sqlx::query_as::<_, (String, String)>(AssertSqlSafe(entries.to_owned())).fetch_all(pool).await?
    {
        members.entry(list).or_default().push(media);
    }
    let rows: Vec<ListRow> =
        sqlx::query_as(AssertSqlSafe(lists.replace("{created}", &ms("createdAt")))).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| SourceList {
            media_ids: members.remove(&row.id).unwrap_or_default(),
            id: row.id,
            owner_id: row.owner_id,
            name: row.name,
            description: row.description,
            created_at: row.created_at,
        })
        .collect())
}

fn person(row: UserRow, explicit_books: bool) -> Option<Person> {
    let admin = matches!(row.kind.as_deref(), Some("root" | "admin"));
    // Permissions that can't be read count as none, so that nobody gains any.
    let allowed: Permissions =
        row.permissions.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
    Some(Person {
        id: row.id,
        username: row.username?,
        password_hash: row.pash,
        role: if admin { Role::Admin } else { Role::User },
        is_active: row.is_active && !row.is_locked,
        can_download: allowed.download,
        can_edit: allowed.update,
        libraries: (!admin && !allowed.access_all_libraries).then_some(allowed.libraries_accessible),
        limited: !admin && (!allowed.access_all_tags || (explicit_books && !allowed.access_explicit_content)),
    })
}

fn bookmarks_of(row: &UserRow) -> Vec<Bookmark> {
    // One bookmark that can't be read must not cost the others.
    let list: Vec<Value> =
        row.bookmarks.as_deref().and_then(|b| serde_json::from_str(b).ok()).unwrap_or_default();
    list.into_iter()
        .filter_map(|value| serde_json::from_value::<BookmarkJson>(value).ok())
        .filter(|b| b.time >= 0.0)
        .map(|b| Bookmark {
            user_id: row.id.clone(),
            item_id: b.library_item_id,
            seconds: b.time as i64,
            title: b.title,
            created_at: b.created_at.map(|ms| ms as i64),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_is_held_to_the_storage_limit() {
        let mut archive = tempfile::tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(&mut archive);
        zip.start_file(DATABASE, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"SQLite format 3\0").unwrap();
        zip.write_all(&vec![0; 100_000]).unwrap();
        zip.finish().unwrap();
        let mut out = tempfile::tempfile().unwrap();
        assert_eq!(
            extract(&archive, &mut out, Some(50_000)).unwrap_err().code(),
            AppError::storage_limit().code()
        );
        assert_eq!(out.metadata().unwrap().len(), 50_001);
        for room in [Some(100_016), None] {
            let mut out = tempfile::tempfile().unwrap();
            extract(&archive, &mut out, room).unwrap();
        }
    }

    #[test]
    fn odd_numbers_do_no_harm() {
        assert_eq!(millis(1.5), 1500);
        assert_eq!((millis(-5.0), millis(f64::NAN)), (0, 0));
        assert_eq!(millis(f64::INFINITY), i64::MAX);
    }
}
