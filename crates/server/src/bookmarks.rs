//! Places people marked in a recording. One per second of audio.

use crate::db;
use crate::db::{Conn, QueryBuilder};
use serde::Serialize;
use sqlx::FromRow;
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
    catalog::push_scope(&mut query, viewer);
    query.push(" ORDER BY b.edition_id, b.seconds");
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

fn tidy(title: &str) -> String {
    title.trim().chars().take(500).collect()
}

/// A change made a while ago, perhaps without a connection, and now arriving.
pub struct Late<'a> {
    /// The name that was changed, or nothing if the bookmark was new.
    pub base: Option<&'a str>,
    pub age_ms: i64,
}

/// When something happened that the client says is this old.
fn made(age_ms: i64) -> i64 {
    now_ms().saturating_sub(age_ms.max(0))
}

/// Between two names, where both are kept.
const JOIN: &str = " / ";

/// Adds a bookmark, or renames the one already at that second.
///
/// A late one doesn't undo a removal made after it, and keeps both names if the bookmark was
/// named differently on another device meanwhile.
pub async fn save(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    seconds: i64,
    title: &str,
    late: Option<Late<'_>>,
) -> Result<Bookmark> {
    catalog::edition_length(&db.read, viewer, edition_id).await?;
    if seconds < 0 {
        return Err(AppError::invalid("invalid_bookmark", "A bookmark can't be before the start."));
    }
    let mut title = tidy(title);
    if let Some(Late { base, age_ms }) = late {
        let there: Option<String> = db::query_scalar(
            "SELECT title FROM bookmarks WHERE user_id = ? AND edition_id = ? AND seconds = ?",
        )
        .bind(&viewer.user_id)
        .bind(edition_id)
        .bind(seconds)
        .fetch_optional(&db.read)
        .await?;
        if there.is_none() {
            let removed: Option<i64> = db::query_scalar(
                "SELECT removed_at FROM bookmark_removals
                 WHERE user_id = ? AND edition_id = ? AND seconds = ?",
            )
            .bind(&viewer.user_id)
            .bind(edition_id)
            .bind(seconds)
            .fetch_optional(&db.read)
            .await?;
            // A rename of one that is gone, or a new one made before it was removed.
            if removed.is_some_and(|at| base.is_some() || at >= made(age_ms)) {
                return Err(AppError::conflict("bookmark_removed", "This bookmark was removed meanwhile."));
            }
        }
        if let Some(there) = there
            && base.map(tidy).as_deref() != Some(there.as_str())
        {
            title = if title.is_empty() || there.split(JOIN).any(|part| part == title) {
                there
            } else if there.is_empty() {
                title
            } else {
                tidy(&format!("{there}{JOIN}{title}"))
            };
        }
    }
    Ok(db::query_as(
        "INSERT INTO bookmarks (user_id, edition_id, seconds, title, created_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (user_id, edition_id, seconds) DO UPDATE SET title = excluded.title
         RETURNING edition_id, seconds, title, created_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(seconds)
    .bind(title)
    .bind(now_ms())
    .fetch_one(&db.write)
    .await?)
}

/// Removes a bookmark, and remembers that it did. With `seen`, only if it still has that name.
pub async fn remove(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    seconds: i64,
    seen: Option<&str>,
    age_ms: i64,
) -> Result<()> {
    let mut tx = db.write.begin().await?;
    let there: Option<String> =
        db::query_scalar("SELECT title FROM bookmarks WHERE user_id = ? AND edition_id = ? AND seconds = ?")
            .bind(&viewer.user_id)
            .bind(edition_id)
            .bind(seconds)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(there) = there else {
        return Err(AppError::not_found("bookmark_not_found", "There is no bookmark there."));
    };
    if seen.is_some_and(|seen| tidy(seen) != there) {
        return Err(AppError::conflict(
            "bookmark_changed",
            "It was renamed on another device, so it was not removed.",
        ));
    }
    db::query(
        "INSERT INTO bookmark_removals (user_id, edition_id, seconds, removed_at) VALUES (?, ?, ?, ?)
         ON CONFLICT (user_id, edition_id, seconds) DO UPDATE SET removed_at = excluded.removed_at",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(seconds)
    .bind(made(age_ms))
    .execute(&mut *tx)
    .await?;
    let done =
        db::query("DELETE FROM bookmarks WHERE user_id = ? AND edition_id = ? AND seconds = ? AND title = ?")
            .bind(&viewer.user_id)
            .bind(edition_id)
            .bind(seconds)
            .bind(there)
            .execute(&mut *tx)
            .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::conflict("bookmark_changed", "It changed as it was being removed."));
    }
    tx.commit().await?;
    Ok(())
}

/// Adds a bookmark from another server, unless there is one at that second. Returns
/// whether it was added.
pub async fn bring(
    conn: &mut Conn,
    user_id: &str,
    edition_id: &str,
    seconds: i64,
    title: &str,
    created_at: i64,
) -> Result<bool> {
    let done = db::query(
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
