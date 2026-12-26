//! What a person wants to read or hear. Only the targets live here: how far they have got
//! comes from their statistics, which hold nothing but what was recorded.

use crate::db;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::db::Db;
use crate::error::{AppError, Result};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize, FromRow, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Goals {
    /// Books to finish in a calendar year, or null for no goal.
    #[schema(minimum = 1, maximum = 1000)]
    pub books_per_year: Option<i64>,
    /// Minutes of listening in a day, or null for no goal.
    #[schema(minimum = 1, maximum = 1440)]
    pub minutes_per_day: Option<i64>,
    /// Minutes of reading in a day, or null for no goal.
    #[schema(minimum = 1, maximum = 1440)]
    pub reading_minutes_per_day: Option<i64>,
}

pub async fn get(db: &Db, viewer: &Viewer) -> Result<Goals> {
    Ok(db::query_as(
        "SELECT books_per_year, minutes_per_day, reading_minutes_per_day FROM goals WHERE user_id = ?",
    )
    .bind(&viewer.user_id)
    .fetch_optional(&db.read)
    .await?
    .unwrap_or_default())
}

/// Replaces all the goals.
pub async fn set(db: &Db, viewer: &Viewer, goals: Goals) -> Result<Goals> {
    let within = |goal: Option<i64>, most| goal.is_none_or(|g| (1..=most).contains(&g));
    if !within(goals.books_per_year, 1000)
        || !within(goals.minutes_per_day, 1440)
        || !within(goals.reading_minutes_per_day, 1440)
    {
        return Err(AppError::invalid(
            "invalid_goal",
            "A goal is 1 to 1,000 books a year, or 1 to 1,440 minutes a day.",
        ));
    }
    db::query(
        "INSERT INTO goals (user_id, books_per_year, minutes_per_day, reading_minutes_per_day)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (user_id) DO UPDATE SET books_per_year = ?2, minutes_per_day = ?3,
            reading_minutes_per_day = ?4",
    )
    .bind(&viewer.user_id)
    .bind(goals.books_per_year)
    .bind(goals.minutes_per_day)
    .bind(goals.reading_minutes_per_day)
    .execute(&db.write)
    .await?;
    Ok(goals)
}
