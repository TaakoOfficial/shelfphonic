//! What is kept in the database, for as long as the setting says.

use super::{Failure, RECENT, lock};
use crate::App;
use crate::db;
use crate::db::now_ms;

/// Failures kept however recent they are, so that a flood can't fill the disk.
const ROWS: i64 = 1000;
const DAY: i64 = 24 * 60 * 60 * 1000;

/// The moment before which nothing is kept.
fn since(app: &App) -> i64 {
    now_ms() - i64::from(app.config.history_days) * DAY
}

/// Writes what is waiting, and a finished minute of traffic, then drops what is too old.
pub async fn write(app: &App, minute: Option<(u64, u64)>) -> sqlx::Result<()> {
    let pending = std::mem::take(&mut lock(&app.dashboard.failures).pending);
    let keeping = app.config.history_days > 0;
    if keeping && (minute.is_some() || !pending.is_empty()) {
        let mut tx = app.db.write.begin().await?;
        if let Some((sent, peak)) = minute {
            db::query(
                "INSERT INTO server_traffic (at, sent_bytes, peak_bytes_per_second) VALUES (?, ?, ?)
                 ON CONFLICT (at) DO UPDATE SET sent_bytes = excluded.sent_bytes,
                     peak_bytes_per_second = excluded.peak_bytes_per_second",
            )
            .bind(now_ms())
            .bind(i64::try_from(sent).unwrap_or(i64::MAX))
            .bind(i64::try_from(peak).unwrap_or(i64::MAX))
            .execute(&mut *tx)
            .await?;
        }
        for failure in &pending {
            db::query(
                "INSERT INTO server_failures (at, method, route, status, code, stream) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(failure.at)
            .bind(&failure.method)
            .bind(&failure.route)
            .bind(failure.status)
            .bind(&failure.code)
            .bind(failure.stream)
            .execute(&mut *tx)
            .await?;
        }
        db::query("DELETE FROM server_failures WHERE id <= (SELECT MAX(id) FROM server_failures) - ?")
            .bind(ROWS)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    prune(app).await
}

/// Removes what is older than the setting. Asks first, so that there is no write when there
/// is nothing to remove.
async fn prune(app: &App) -> sqlx::Result<()> {
    let before = since(app);
    let old: bool = db::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM server_traffic WHERE at <= ?1)
             OR EXISTS (SELECT 1 FROM server_failures WHERE at <= ?1)",
    )
    .bind(before)
    .fetch_one(&app.db.read)
    .await?;
    if old {
        for statement in
            ["DELETE FROM server_traffic WHERE at <= ?", "DELETE FROM server_failures WHERE at <= ?"]
        {
            db::query(statement).bind(before).execute(&app.db.write).await?;
        }
    }
    Ok(())
}

/// Bytes sent and the fastest interval over what is kept, or neither if nothing is.
pub async fn traffic(app: &App) -> sqlx::Result<(Option<i64>, Option<i64>)> {
    db::query_as(
        "SELECT CAST(SUM(sent_bytes) AS BIGINT), MAX(peak_bytes_per_second) FROM server_traffic WHERE at > ?",
    )
    .bind(since(app))
    .fetch_one(&app.db.read)
    .await
}

/// The newest failures, and the newest of those about playing.
pub async fn failures(app: &App) -> sqlx::Result<(Vec<Failure>, Vec<Failure>)> {
    if app.config.history_days == 0 {
        let failures = lock(&app.dashboard.failures);
        return Ok((failures.recent.iter().cloned().collect(), failures.streams.iter().cloned().collect()));
    }
    write(app, None).await?;
    let select = |streams_only: bool| {
        db::query_as::<Failure>(
            "SELECT at, method, route, status, code, stream FROM server_failures
             WHERE at > ? AND (stream OR NOT ?) ORDER BY at DESC, id DESC LIMIT ?",
        )
        .bind(since(app))
        .bind(streams_only)
        .bind(RECENT as i64)
        .fetch_all(&app.db.read)
    };
    Ok((select(false).await?, select(true).await?))
}
