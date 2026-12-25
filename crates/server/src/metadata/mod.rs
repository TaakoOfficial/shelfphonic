//! Asks outside services about books. Nothing is sent until an administrator turns this on,
//! and then only what a person typed into a search, or the
//! titles and authors of books they asked to have looked up. See docs/decisions/0015-metadata.md.

use crate::db;
mod openlibrary;

pub use openlibrary::{Match, OpenLibrary, Pace, Turn, Waiting, is_work_key as is_match_id, take_turn};

use crate::db::Db;

pub async fn enabled(db: &Db) -> sqlx::Result<bool> {
    let enabled: Option<bool> = db::query_scalar("SELECT enabled FROM metadata_providers WHERE id = ?")
        .bind(openlibrary::ID)
        .fetch_optional(&db.read)
        .await?;
    Ok(enabled.unwrap_or(false))
}

pub async fn set_enabled(db: &Db, enabled: bool) -> sqlx::Result<()> {
    db::query(
        "INSERT INTO metadata_providers (id, enabled) VALUES (?, ?)
         ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled",
    )
    .bind(openlibrary::ID)
    .bind(enabled)
    .execute(&db.write)
    .await
    .map(drop)
}
