//! Stretches of listening: what an app is playing now, and what was played and reported
//! afterwards, by apps that were offline and by the web player.

use crate::db;
use crate::db::{Conn, QueryBuilder};
use serde_json::{Value, json};
use sqlx::FromRow;

use crate::auth::{Auth, Viewer};
use crate::catalog::{self, EditionKind, FileLocation};
use crate::db::{Db, now_ms};
use crate::error::{AppError, Result};
use crate::moves::{self, Since};
use crate::progress::{self, Moment};

/// An open session that nothing has been heard from for this long no longer streams.
const IDLE_MS: i64 = 24 * 60 * 60 * 1000;
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, FromRow)]
pub struct Session {
    pub id: String,
    pub edition_id: String,
    #[sqlx(try_from = "db::Json<Value>")]
    pub device: Value,
    pub player: String,
    pub day: String,
    pub start_ms: i64,
    pub position_ms: i64,
    pub listened_ms: i64,
    pub started_at: i64,
    pub updated_at: i64,
}

const COLUMNS: &str = "id, edition_id, device, player, day, start_ms, position_ms, listened_ms,
                       started_at, updated_at";

/// What a player says about itself, reduced to what is worth keeping.
pub fn device(raw: &Value) -> Value {
    let text = |key: &str| -> String { raw[key].as_str().unwrap_or_default().chars().take(200).collect() };
    let sdk = raw["sdkVersion"].as_i64().or_else(|| raw["sdkVersion"].as_str()?.parse().ok());
    json!({
        "id": text("deviceId"),
        "deviceId": text("deviceId"),
        "clientName": text("clientName"),
        "clientVersion": text("clientVersion"),
        "deviceName": text("deviceName"),
        "manufacturer": text("manufacturer"),
        "model": text("model"),
        // A number in text, which is what the original sends. The official Android app
        // rejects the answer without one.
        "sdkVersion": sdk.unwrap_or(0).to_string(),
    })
}

fn not_found() -> AppError {
    AppError::not_found("listening_session_not_found", "That playback session has ended.")
}

pub fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(AppError::internal)?;
    Ok(uuid::Builder::from_random_bytes(bytes).into_uuid().to_string())
}

/// `YYYY-MM-DD` in UTC.
pub fn utc_day(ms: i64) -> String {
    // Howard Hinnant's civil-from-days.
    let z = ms.div_euclid(DAY_MS) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Days since 1970-01-01 of a real date written `YYYY-MM-DD`.
pub fn day_number(text: &str) -> Option<i64> {
    if !is_day(text) {
        return None;
    }
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    // Howard Hinnant's days-from-civil.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let number = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    // Turning it back catches the 30th of February and the 13th month.
    (utc_day(number * DAY_MS) == text).then_some(number)
}

/// Starts playing from the saved position, or from the beginning of a finished book.
pub async fn start(
    db: &Db,
    viewer: &Viewer,
    edition_id: &str,
    device: &Value,
    player: &str,
) -> Result<Session> {
    let (kind, _) = catalog::edition_length(&db.read, viewer, edition_id).await?;
    if kind != EditionKind::Audiobook {
        return Err(AppError::not_found("not_an_audiobook", "This book has no audio."));
    }
    let position =
        progress::get(db, viewer, edition_id).await?.filter(|p| !p.finished).map_or(0, |p| p.position_ms);
    let now = now_ms();
    Ok(db::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO listening_sessions (id, user_id, edition_id, auth_session_id, device, player,
            day, start_ms, position_ms, listened_ms, started_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, 0, ?9, ?9) RETURNING {COLUMNS}"
    )))
    .bind(random_id()?)
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(&viewer.session_id)
    .bind(device.to_string())
    .bind(player)
    .bind(utc_day(now))
    .bind(position)
    .bind(now)
    .fetch_one(&db.write)
    .await?)
}

/// When the sign-in's newest open session for a book began: the order of tracks its app has.
pub async fn playing_since(db: &Db, viewer: &Viewer, edition_id: &str) -> Result<Option<i64>> {
    Ok(db::query_scalar(
        "SELECT MAX(started_at) FROM listening_sessions
         WHERE user_id = ? AND edition_id = ? AND auth_session_id = ? AND closed_at IS NULL",
    )
    .bind(&viewer.user_id)
    .bind(edition_id)
    .bind(&viewer.session_id)
    .fetch_one(&db.read)
    .await?)
}

/// One of the viewer's open sessions.
pub async fn get(db: &Db, viewer: &Viewer, id: &str) -> Result<Session> {
    let session: Session = db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM listening_sessions
         WHERE id = ? AND user_id = ? AND closed_at IS NULL AND auth_session_id IS NOT NULL"
    )))
    .bind(id)
    .bind(&viewer.user_id)
    .fetch_optional(&db.read)
    .await?
    .ok_or_else(not_found)?;
    // Access to the library may have been withdrawn since.
    catalog::edition_length(&db.read, viewer, &session.edition_id).await?;
    Ok(session)
}

/// Adds listening time to an open session and saves the position. Returns its edition.
pub async fn sync(db: &Db, viewer: &Viewer, id: &str, position_ms: i64, listened_ms: i64) -> Result<String> {
    let session = get(db, viewer, id).await?;
    // The app still has the tracks as they were when the session began.
    let known = Since::Time(session.started_at);
    let position_ms = moves::current(&db.read, &session.edition_id, known, position_ms).await?;
    let now = now_ms();
    db::query(
        "UPDATE listening_sessions
         SET position_ms = ?2, listened_ms = listened_ms + ?3, updated_at = ?4 WHERE id = ?1",
    )
    .bind(id)
    .bind(position_ms.max(0))
    .bind(listened_ms.clamp(0, DAY_MS))
    .bind(now)
    .execute(&db.write)
    .await?;
    let moment = Moment { position_ms: Some(position_ms), finished: None, at: now };
    progress::record(db, viewer, &session.edition_id, moment).await?;
    Ok(session.edition_id)
}

/// Ends a session. Its address stops working.
pub async fn close(db: &Db, viewer: &Viewer, id: &str) -> Result<()> {
    db::query(
        "UPDATE listening_sessions SET closed_at = ? WHERE id = ? AND user_id = ? AND closed_at IS NULL",
    )
    .bind(now_ms())
    .bind(id)
    .bind(&viewer.user_id)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// Listening reported after it happened.
pub struct Offline<'a> {
    /// Chosen by the player, so that sending it twice changes nothing.
    pub id: &'a str,
    pub edition_id: &'a str,
    pub device: &'a Value,
    pub player: &'a str,
    pub day: Option<&'a str>,
    pub start_ms: i64,
    pub position_ms: i64,
    /// The whole session so far, not the time since the last report.
    pub listened_ms: i64,
    pub started_at: i64,
    pub updated_at: i64,
    /// The edition's `layout` the player measured in, if it said. Otherwise the order it had
    /// when this stretch began is assumed.
    pub layout: Option<i64>,
}

fn is_day(text: &str) -> bool {
    text.len() == 10
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| if matches!(i, 4 | 7) { b == b'-' } else { b.is_ascii_digit() })
}

/// Adds a reported session to the history, or brings the copy there up to date.
pub async fn keep(db: &Db, viewer: &Viewer, offline: &Offline<'_>) -> Result<()> {
    if uuid::Uuid::try_parse(offline.id).is_err() {
        return Err(AppError::invalid("invalid_session", "A session needs a UUID."));
    }
    let (kind, _) = catalog::edition_length(&db.read, viewer, offline.edition_id).await?;
    if kind != EditionKind::Audiobook {
        return Err(AppError::invalid("not_an_audiobook", "This book has no audio."));
    }
    let updated_at = offline.updated_at.clamp(0, now_ms());
    let day = offline.day.filter(|d| is_day(d)).map_or_else(|| utc_day(updated_at), str::to_owned);
    let known = offline.layout.map_or(Since::Time(offline.started_at), Since::Layout);
    let start_ms = moves::current(&db.read, offline.edition_id, known, offline.start_ms.max(0)).await?;
    let position_ms = moves::current(&db.read, offline.edition_id, known, offline.position_ms.max(0)).await?;
    // The WHERE keeps one person's id from touching another's row, and an old copy of a
    // session from replacing a newer one.
    db::query(
        "INSERT INTO listening_sessions (id, user_id, edition_id, device, player, day, start_ms,
            position_ms, listened_ms, started_at, updated_at, closed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
         ON CONFLICT (id) DO UPDATE SET position_ms = excluded.position_ms,
            listened_ms = excluded.listened_ms,
            updated_at = MAX(listening_sessions.updated_at, excluded.updated_at),
            closed_at = MAX(listening_sessions.updated_at, excluded.updated_at)
         WHERE listening_sessions.user_id = excluded.user_id
           AND listening_sessions.edition_id = excluded.edition_id
           AND listening_sessions.auth_session_id IS NULL
           -- Times worked out from an age waver by the time a request takes, so a copy with
           -- more listening in it is newer whatever its time says.
           AND (listening_sessions.updated_at <= excluded.updated_at
                OR listening_sessions.listened_ms < excluded.listened_ms)",
    )
    .bind(offline.id)
    .bind(&viewer.user_id)
    .bind(offline.edition_id)
    .bind(offline.device.to_string())
    .bind(offline.player)
    .bind(day)
    .bind(start_ms)
    .bind(position_ms)
    .bind(offline.listened_ms.clamp(0, 7 * DAY_MS))
    .bind(offline.started_at.clamp(0, updated_at))
    .bind(updated_at)
    .execute(&db.write)
    .await?;
    Ok(())
}

/// Records a session an app played offline, and where it got to. Returns whether that
/// position is now the saved one.
pub async fn import(db: &Db, viewer: &Viewer, offline: Offline<'_>) -> Result<bool> {
    keep(db, viewer, &offline).await?;
    let at = offline.updated_at.clamp(0, now_ms());
    let known = Since::Time(offline.started_at);
    let position = moves::current(&db.read, offline.edition_id, known, offline.position_ms).await?;
    let moment = Moment { position_ms: Some(position), finished: None, at };
    Ok(progress::record(db, viewer, offline.edition_id, moment).await?.1)
}

/// Adds finished sessions from another server; at most 1,000. Ones already here are left
/// alone. Returns how many were added.
pub async fn bring(conn: &mut Conn, user_id: &str, sessions: &[Offline<'_>]) -> Result<u64> {
    if sessions.is_empty() {
        return Ok(0);
    }
    let mut query = QueryBuilder::new(
        "INSERT INTO listening_sessions (id, user_id, edition_id, device, player, day, start_ms,
            position_ms, listened_ms, started_at, updated_at, closed_at) ",
    );
    query.push_values(sessions, |mut row, s| {
        row.push_bind(s.id)
            .push_bind(user_id)
            .push_bind(s.edition_id)
            .push_bind(s.device.to_string())
            .push_bind(s.player)
            .push_bind(s.day.filter(|d| is_day(d)).map_or_else(|| utc_day(s.updated_at), str::to_owned))
            .push_bind(s.start_ms.max(0))
            .push_bind(s.position_ms.max(0))
            .push_bind(s.listened_ms.clamp(0, 7 * DAY_MS))
            .push_bind(s.started_at.clamp(0, s.updated_at))
            .push_bind(s.updated_at)
            .push_bind(s.updated_at);
    });
    query.push(" ON CONFLICT DO NOTHING");
    Ok(query.build().execute(conn).await?.rows_affected())
}

/// Who is behind an open session that may stream, and what it plays.
async fn streaming(db: &Db, auth: &Auth, id: &str) -> Result<(Viewer, String, i64)> {
    let row: Option<(String, String, i64)> = db::query_as(
        "SELECT auth_session_id, edition_id, started_at FROM listening_sessions
         WHERE id = ? AND auth_session_id IS NOT NULL AND closed_at IS NULL AND updated_at > ?",
    )
    .bind(id)
    .bind(now_ms() - IDLE_MS)
    .fetch_optional(&db.read)
    .await?;
    let (sign_in, edition_id, started_at) = row.ok_or_else(not_found)?;
    Ok((auth.viewer_of(&sign_in).await?.ok_or_else(not_found)?, edition_id, started_at))
}

/// The audio files of what an open session plays, in order, with their lengths.
pub async fn recording(db: &Db, auth: &Auth, id: &str) -> Result<(Viewer, String, Vec<(String, i64)>)> {
    let (viewer, edition_id, started_at) = streaming(db, auth, id).await?;
    catalog::edition_length(&db.read, &viewer, &edition_id).await?;
    let files = match moves::order_at(&db.read, &edition_id, started_at).await? {
        Some(old) => old.into_iter().map(|(id, ms)| (id, ms.unwrap_or(0))).collect(),
        None => {
            db::query_as(
                "SELECT id, COALESCE(duration_ms, 0) FROM media_files WHERE edition_id = ?
                 ORDER BY position",
            )
            .bind(&edition_id)
            .fetch_all(&db.read)
            .await?
        }
    };
    Ok((viewer, edition_id, files))
}

/// Sessions of the viewer's, open or not.
pub async fn by_ids(db: &Db, viewer: &Viewer, ids: &[&str]) -> Result<Vec<Session>> {
    Ok(db::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM listening_sessions
         WHERE user_id = ? AND id IN (SELECT value FROM json_each(?))"
    )))
    .bind(&viewer.user_id)
    .bind(serde_json::to_string(ids).map_err(AppError::internal)?)
    .fetch_all(&db.read)
    .await?)
}

/// The nth audio file (from 1) of what an open session plays. The id is the only
/// credential, because players cannot send headers; so this checks that the sign-in behind
/// it is still good and may still see the book.
pub async fn track(
    db: &Db,
    auth: &Auth,
    id: &str,
    index: i64,
) -> Result<(Viewer, String, String, FileLocation)> {
    let (viewer, edition_id, started_at) = streaming(db, auth, id).await?;
    let file_id = file_id(db, &edition_id, started_at, index).await?;
    let file = catalog::file_location(&db.read, &viewer, &file_id).await?;
    Ok((viewer, edition_id, file_id, file))
}

/// The id of the nth audio file, from 1, as they were ordered when a session began.
async fn file_id(db: &Db, edition_id: &str, started_at: i64, index: i64) -> Result<String> {
    if let Some(old) = moves::order_at(&db.read, edition_id, started_at).await? {
        let index = usize::try_from(index.max(1) - 1).unwrap_or(usize::MAX);
        return old.into_iter().nth(index).map(|(id, _)| id).ok_or_else(not_found);
    }
    let file: Option<String> = db::query_scalar(
        "SELECT id FROM media_files WHERE edition_id = ? ORDER BY position LIMIT 1 OFFSET ?",
    )
    .bind(edition_id)
    .bind(index.max(1) - 1)
    .fetch_optional(&db.read)
    .await?;
    file.ok_or_else(not_found)
}

pub struct Totals {
    /// Milliseconds listened to each edition, most first.
    pub editions: Vec<(String, i64)>,
}

/// Milliseconds listened on each calendar day, oldest first.
pub async fn days(db: &Db, viewer: &Viewer) -> Result<Vec<(String, i64)>> {
    Ok(db::query_as(
        "SELECT day, CAST(SUM(listened_ms) AS BIGINT) FROM listening_sessions
         WHERE user_id = ? AND listened_ms > 0 GROUP BY day ORDER BY day",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?)
}

/// What the viewer has listened to.
pub async fn totals(db: &Db, viewer: &Viewer) -> Result<Totals> {
    let editions = db::query_as(
        "SELECT edition_id, CAST(SUM(listened_ms) AS BIGINT) AS total FROM listening_sessions
         WHERE user_id = ? AND listened_ms > 0 GROUP BY edition_id ORDER BY total DESC",
    )
    .bind(&viewer.user_id)
    .fetch_all(&db.read)
    .await?;
    Ok(Totals { editions })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert_eq!(utc_day(0), "1970-01-01");
        assert_eq!(utc_day(951_782_400_000), "2000-02-29");
        assert_eq!(utc_day(1_798_006_178_661), "2026-12-23");
        assert_eq!(utc_day(1_767_225_599_999), "2025-12-31");
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2000-02-29"), Some(11_016));
        assert_eq!(day_number("2026-02-29"), None);
        assert_eq!(day_number("2026-13-01"), None);
        assert!(is_day("2026-12-23"));
        assert!(!is_day("2026-12-2x") && !is_day("23/12/2026") && !is_day(""));
    }
}
