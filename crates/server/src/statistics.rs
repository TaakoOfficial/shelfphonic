//! A person's own numbers, worked out from what was recorded: listening sessions, time spent
//! reading and finished books. Nothing is estimated, and nobody can ask for someone else's.

use std::collections::{BTreeSet, HashMap};

use crate::db::QueryBuilder;
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;

use crate::auth::Viewer;
use crate::catalog::{self, WorkSummary};
use crate::db::{Db, now_ms};
use crate::error::Result;
use crate::listening::{self, day_number, utc_day};
use crate::reading_time;

/// Less than this on a day doesn't keep a streak going.
const STREAK_MS: i64 = 60_000;
const TOP: i64 = 10;
const RECENT: usize = 12;

#[derive(Serialize, ToSchema)]
pub struct ListenedDay {
    /// `YYYY-MM-DD`, where the listener was.
    pub day: String,
    pub listened_ms: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ReadDay {
    /// `YYYY-MM-DD`, where the reader was.
    pub day: String,
    pub read_ms: i64,
}

#[derive(Serialize, ToSchema)]
pub struct Streaks {
    /// Days in a row up to today. Today not having any yet doesn't end it.
    pub current: i64,
    pub longest: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Listened {
    pub id: String,
    pub name: String,
    /// Time spent on their books. A book by two people counts for both.
    pub listened_ms: i64,
    pub books: i64,
}

#[derive(Serialize, ToSchema)]
pub struct FinishedBook {
    pub finished_at: i64,
    pub work: WorkSummary,
}

#[derive(Serialize, ToSchema)]
pub struct Statistics {
    /// Every day with listening, oldest first.
    pub days: Vec<ListenedDay>,
    pub streaks: Streaks,
    /// Every day with reading in the web reader, oldest first.
    pub read_days: Vec<ReadDay>,
    /// When each finished book was first finished, newest first.
    pub finished_at: Vec<i64>,
    /// The books finished most recently.
    pub finished: Vec<FinishedBook>,
    /// Most listened to first.
    pub authors: Vec<Listened>,
    pub narrators: Vec<Listened>,
}

/// `days` is every day with enough listening, as day numbers.
fn streaks(days: &BTreeSet<i64>, today: i64) -> Streaks {
    let mut longest = 0;
    let mut run = 0;
    let mut last = None;
    for &day in days {
        run = if last == Some(day - 1) { run + 1 } else { 1 };
        longest = longest.max(run);
        last = Some(day);
    }
    let end = if days.contains(&today) { today } else { today - 1 };
    let current = (0..).take_while(|back| days.contains(&(end - back))).count() as i64;
    Streaks { current, longest }
}

async fn top(db: &Db, viewer: &Viewer, join: &'static str) -> Result<Vec<Listened>> {
    let mut query = QueryBuilder::new(
        "SELECT p.id, p.name, CAST(SUM(s.listened_ms) AS BIGINT) AS listened_ms, COUNT(DISTINCT w.id) AS books
         FROM listening_sessions s JOIN editions e ON e.id = s.edition_id JOIN works w ON w.id = e.work_id ",
    );
    query.push(join).push(" JOIN people p ON p.id = c.person_id WHERE s.listened_ms > 0 AND s.user_id = ");
    query.push_bind(viewer.user_id.clone());
    catalog::push_scope(&mut query, viewer);
    query.push(" GROUP BY p.id ORDER BY listened_ms DESC, p.sort_name, p.id LIMIT ").push_bind(TOP);
    Ok(query.build_query_as().fetch_all(&db.read).await?)
}

/// `today` is the listener's calendar day; without a good one, the UTC day.
pub async fn of(db: &Db, viewer: &Viewer, today: Option<&str>) -> Result<Statistics> {
    let today = today.and_then(day_number).or_else(|| day_number(&utc_day(now_ms()))).unwrap_or_default();
    let days = listening::days(db, viewer).await?;
    let enough: BTreeSet<i64> =
        days.iter().filter(|d| d.1 >= STREAK_MS).filter_map(|d| day_number(&d.0)).collect();

    // A book counts once, when it was first finished, however it was finished.
    let mut query = QueryBuilder::default();
    // The edition finished first stands for its book. SQLite takes it from the row that
    // has the minimum.
    query.push_either("SELECT e.id, MIN(f.at)", "SELECT (ARRAY_AGG(e.id ORDER BY f.at, e.id))[1], MIN(f.at)");
    query.push(
        " FROM (
           SELECT edition_id, COALESCE(finished_at, updated_at) AS at FROM progress WHERE finished AND user_id = ",
    );
    query.push_bind(viewer.user_id.clone()).push(
        " UNION ALL SELECT edition_id, COALESCE(finished_at, updated_at) FROM reading WHERE finished AND user_id = ",
    );
    query
        .push_bind(viewer.user_id.clone())
        .push(") f JOIN editions e ON e.id = f.edition_id JOIN works w ON w.id = e.work_id WHERE 1 = 1");
    catalog::push_scope(&mut query, viewer);
    query.push(" GROUP BY w.id ORDER BY 2 DESC, w.id");
    let finished: Vec<(String, i64)> = query.build_query_as().fetch_all(&db.read).await?;
    let recent: Vec<String> = finished.iter().take(RECENT).map(|f| f.0.clone()).collect();
    let mut works: HashMap<String, WorkSummary> =
        catalog::works_of_editions(&db.read, viewer, &recent).await?.into_iter().collect();

    Ok(Statistics {
        streaks: streaks(&enough, today),
        days: days.into_iter().map(|(day, listened_ms)| ListenedDay { day, listened_ms }).collect(),
        read_days: reading_time::days(db, viewer)
            .await?
            .into_iter()
            .map(|(day, read_ms)| ReadDay { day, read_ms })
            .collect(),
        finished_at: finished.iter().map(|f| f.1).collect(),
        finished: finished
            .iter()
            .take(RECENT)
            .filter_map(|(edition, at)| Some(FinishedBook { finished_at: *at, work: works.remove(edition)? }))
            .collect(),
        authors: top(db, viewer, "JOIN work_authors c ON c.work_id = w.id").await?,
        narrators: top(db, viewer, "JOIN edition_narrators c ON c.edition_id = e.id").await?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaks_count_days_in_a_row() {
        let days = BTreeSet::from([1, 2, 3, 4, 10, 11]);
        let of = |today| {
            let s = streaks(&days, today);
            (s.current, s.longest)
        };
        assert_eq!(of(11), (2, 4));
        assert_eq!(of(12), (2, 4), "today has not happened yet");
        assert_eq!(of(13), (0, 4));
        assert_eq!(streaks(&BTreeSet::new(), 5).longest, 0);
    }
}
