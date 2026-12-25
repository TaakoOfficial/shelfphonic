//! Counts what is sent in each month, and spaces it out under a bandwidth limit.

use crate::db;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::db::Db;

#[derive(Default)]
pub struct Transfer {
    /// This month's bytes as written down.
    recorded: AtomicU64,
    /// Sent since, and not yet written.
    pending: AtomicU64,
    writing: Mutex<()>,
}

impl Transfer {
    pub fn add(&self, bytes: u64) {
        self.pending.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn used(&self) -> u64 {
        self.recorded.load(Ordering::Relaxed).saturating_add(self.pending.load(Ordering::Relaxed))
    }

    pub async fn flush(&self, db: &Db) -> sqlx::Result<String> {
        let _one = self.writing.lock().await;
        let pending = self.pending.load(Ordering::Relaxed);
        let month: String = db::query_scalar(db::either(
            "SELECT strftime('%Y-%m', 'now')",
            "SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM')",
        ))
        .fetch_one(&db.read)
        .await?;
        let recorded: i64 = if pending > 0 {
            db::query_scalar(
                "INSERT INTO instance_transfer (month, bytes) VALUES (?1, ?2)
                 ON CONFLICT (month) DO UPDATE SET bytes = instance_transfer.bytes + ?2 RETURNING bytes",
            )
            .bind(&month)
            .bind(i64::try_from(pending).unwrap_or(i64::MAX))
            .fetch_one(&db.write)
            .await?
        } else {
            db::query_scalar("SELECT bytes FROM instance_transfer WHERE month = ?")
                .bind(&month)
                .fetch_optional(&db.read)
                .await?
                .unwrap_or(0)
        };
        // In this order, so that in between too much is counted rather than too little.
        self.recorded.store(u64::try_from(recorded).unwrap_or(0), Ordering::Relaxed);
        self.pending.fetch_sub(pending, Ordering::Relaxed);
        Ok(month)
    }
}

/// One queue for everything sent: each piece waits for the time the pieces before it take.
#[derive(Default)]
pub struct Pace {
    next: std::sync::Mutex<Option<Instant>>,
}

impl Pace {
    pub async fn wait(&self, bytes: usize, rate: u64) {
        let turn = {
            let mut next = self.next.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = Instant::now();
            let turn = next.map_or(now, |next| next.max(now));
            *next = Some(turn + Duration::from_secs_f64(bytes as f64 / rate.max(1) as f64));
            turn
        };
        tokio::time::sleep_until(turn).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pieces_are_spaced_by_their_size() {
        let pace = Pace::default();
        let started = Instant::now();
        for _ in 0..5 {
            pace.wait(1000, 1000).await;
        }
        // The first goes at once, and each of the others after a second.
        assert_eq!(started.elapsed(), Duration::from_secs(4));
    }
}
