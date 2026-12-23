//! Places people marked in a recording. One per second of audio.

use serde::Serialize;
use sqlx::{FromRow, QueryBuilder, SqliteConnection};
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog;
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};

#[derive(Debug, FromRow, Serialize, ToSchema)]
pub struct Bookmark {
    pub edition_id: String,
    /// From the start of the recording.
    pub seconds: i64,
    pub title: String,
    pub created_at: i64,
}

/// The viewer's bookmarks in recordings they may still see, or in just one.
pub async fn list(db: &Db, viewer: &Viewer, edition_id: Option<&str>) -> Result<Vec<Bookmark>> {
    let mut query = QueryBuilder::new(
        "SELECT b.edition_id, b.seconds, b.title, b.created_at
         FROM bookmarks b JOIN editions e ON e.id = b.edition_id JOIN works w ON w.id = e.work_id
         WHERE b.user_id = ",
    );
    query.push_bind(viewer.user_id.clone());
    if let Some(id) = edition_id {
        query.push(" AND b.edition_id = ").push_bind(id.to_owned());
    }
    catalog::push_scope(&mut query, viewer, "w.library_id");
    query.push(" ORDER BY b.edition_id, b.seconds");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

fn tidy(title: &str) -> String {
    title.trim().chars().take(500).collect()
}

/// Adds a bookmark, or renames the one already at that second.
pub async fn save(db: &Db, viewer: &Viewer, edition_id: &str, seconds: i64, title: &str) -> Result<Bookmark> {
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    if seconds < 0 {
        return Err(AppError::invalid("invalid_bookmark", "A bookmark can't be before the start."));
    }
    Ok(sqlx::query_as(
        "INSERT INTO bookmarks (user_id, edition_id, seconds, title, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (user_id, edition_id, seconds) DO UPDATE SET title = excluded.title
         RETURNING edition_id, seconds, title, created_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(seconds)
    .bind(tidy(title))
    .bind(now_ms())
    .fetch_one(&db.write)
    .await?)
}

pub async fn remove(db: &Db, viewer: &Viewer, edition_id: &str, seconds: i64) -> Result<()> {
    let done = sqlx::query("DELETE FROM bookmarks WHERE user_id = ? AND edition_id = ? AND seconds = ?")
        .bind(&viewer.user_id)
        .bind(edition_id)
        .bind(seconds)
        .execute(&db.write)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("bookmark_not_found", "There is no bookmark there."));
    }
    Ok(())
}

/// Adds a bookmark from another server, unless there is one at that second. Returns
/// whether it was added.
pub async fn bring(
    conn: &mut SqliteConnection,
    user_id: &str,
    edition_id: &str,
    seconds: i64,
    title: &str,
    created_at: i64,
) -> Result<bool> {
    let done = sqlx::query(
        "INSERT INTO bookmarks (user_id, edition_id, seconds, title, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(edition_id)
    .bind(seconds)
    .bind(tidy(title))
    .bind(created_at)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
