//! Fonts a person has added for reading. Each account sees only its own, and nothing is kept
//! that isn't a font. See docs/decisions/0036-reading-comfort-and-goals.md.

use crate::db;
use serde::Serialize;
use shelfphonic_media::font;
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::db::{Db, new_id, now_ms};
use crate::error::{AppError, Result};

/// The largest a font file may be.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
/// For one account.
const MAX_EACH: i64 = 10;
const MAX_NAME: usize = 80;

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Font {
    pub id: String,
    /// What its owner calls it.
    pub name: String,
    /// `ttf`, `otf`, `woff` or `woff2`.
    pub format: String,
    /// Bytes.
    pub size: i64,
    pub created_at: i64,
}

const COLUMNS: &str = "id, name, format, size, created_at";

pub fn too_large() -> AppError {
    AppError::invalid("font_too_large", "A font file can be 5 MB at most.")
}

fn not_found() -> AppError {
    AppError::not_found("font_not_found", "There is no such font.")
}

pub async fn list(db: &Db, viewer: &Viewer) -> Result<Vec<Font>> {
    Ok(db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM fonts WHERE user_id = ? ORDER BY name COLLATE NOCASE, id"
    )))
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?)
}

/// Keeps a font, once it has been seen to be one.
pub async fn add(db: &Db, viewer: &Viewer, name: &str, data: Vec<u8>) -> Result<Font> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(AppError::invalid("invalid_font_name", "Give the font a name of up to 80 characters."));
    }
    if data.len() > MAX_BYTES {
        return Err(too_large());
    }
    let size = i64::try_from(data.len()).map_err(AppError::internal)?;
    // Unpacking a compressed font is work for a thread of its own.
    let (format, data) =
        tokio::task::spawn_blocking(move || (font::check(&data), data)).await.map_err(AppError::internal)?;
    let format = format.ok_or_else(|| {
        AppError::invalid(
            "not_a_font",
            "That file isn't a font that can be used. Add a TrueType (.ttf), OpenType (.otf), WOFF or WOFF2 file.",
        )
    })?;
    // Counted in the same statement as the insert, so that uploads at once can't pass the limit.
    let added: Option<Font> = db::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO fonts (id, user_id, name, format, size, data, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE (SELECT COUNT(*) FROM fonts WHERE user_id = ?2) < ?8
         RETURNING {COLUMNS}"
    )))
    .bind(new_id())
    .bind(&viewer.user_id)
    .bind(name)
    .bind(format.name())
    .bind(size)
    .bind(data)
    .bind(now_ms())
    .bind(MAX_EACH)
    .fetch_optional(&db.write)
    .await?;
    added.ok_or_else(|| {
        AppError::conflict("too_many_fonts", "You can keep 10 fonts. Remove one to add another.")
    })
}

/// The format and bytes of one of the viewer's fonts.
pub async fn file(db: &Db, viewer: &Viewer, id: &str) -> Result<(String, Vec<u8>)> {
    db::query_as("SELECT format, data FROM fonts WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&viewer.user_id)
        .fetch_optional(&db.read)
        .await?
        .ok_or_else(not_found)
}

pub async fn remove(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    let removed = db::query("DELETE FROM fonts WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&viewer.user_id)
        .execute(&db.write)
        .await?;
    if removed.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(())
}
