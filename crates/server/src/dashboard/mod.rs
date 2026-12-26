//! What an administrator can see of the running server. Every number here was counted or
//! read from the system; what could not be is `None`, never a guess.
//!
//! See docs/decisions/0040-administrator-dashboard.md.

mod cgroup;
mod history;
mod host;
mod report;

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use utoipa::ToSchema;

use crate::App;
use crate::db::now_ms;

pub use report::{Report, report};

/// How often the rate and the machine are measured.
pub const INTERVAL: Duration = Duration::from_secs(5);
/// Failures kept in memory, and shown.
const RECENT: usize = 50;
/// Failures waiting to be written. More than this between two measurements are dropped, so
/// that a flood of bad requests can't grow without end.
const PENDING: usize = 200;

/// A request that failed. It names no account, book or address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema, sqlx::FromRow)]
pub struct Failure {
    pub at: i64,
    pub method: String,
    /// The pattern of the address, such as `/api/v1/files/{id}/stream`.
    pub route: String,
    pub status: i64,
    /// The API's error code, or `interrupted` for an answer that broke off.
    pub code: Option<String>,
    /// Whether this was about playing something.
    pub stream: bool,
}

/// Whether an address is one that audio is asked for at.
fn plays(route: &str) -> bool {
    route.ends_with("/stream")
        || route.ends_with("/converted")
        || route.starts_with("/public/session/")
        || route.starts_with("/api/v1/streams/")
        || route == "/api/items/{id}/file/{file}"
        || route == "/api/items/{id}/play"
}

#[derive(Default)]
struct Failures {
    recent: VecDeque<Failure>,
    streams: VecDeque<Failure>,
    pending: Vec<Failure>,
}

#[derive(Default)]
struct Meter {
    /// The total and the time at the last measurement.
    last: Option<(u64, Instant)>,
    /// Bytes a second over the last interval, and the length of that interval.
    now: Option<(u64, Duration)>,
    /// The fastest interval since startup.
    peak: Option<u64>,
    /// What has not been written yet: since when, bytes, and the fastest interval.
    minute: Option<(Instant, u64, u64)>,
}

impl Meter {
    /// Takes the running total of bytes sent.
    fn measure(&mut self, total: u64, at: Instant) -> Option<Duration> {
        let Some((before, then)) = self.last else {
            self.last = Some((total, at));
            return None;
        };
        let over = at.saturating_duration_since(then);
        // Too short to say anything about a rate.
        if over < Duration::from_secs(1) {
            return None;
        }
        let sent = total.saturating_sub(before);
        let millis = u64::try_from(over.as_millis()).unwrap_or(u64::MAX);
        let rate = sent.saturating_mul(1000) / millis;
        self.last = Some((total, at));
        self.now = Some((rate, over));
        self.peak = self.peak.max(Some(rate));
        let minute = self.minute.get_or_insert((then, 0, 0));
        minute.1 += sent;
        minute.2 = minute.2.max(rate);
        Some(over)
    }

    /// What was sent in a minute that is over, to be written down.
    fn finished(&mut self, at: Instant) -> Option<(u64, u64)> {
        let (since, sent, peak) = self.minute?;
        if at.saturating_duration_since(since) < Duration::from_secs(60) {
            return None;
        }
        self.minute = None;
        (sent > 0).then_some((sent, peak))
    }
}

#[derive(Default)]
pub struct Dashboard {
    meter: Mutex<Meter>,
    failures: Mutex<Failures>,
    host: host::Host,
    probes: report::Probes,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn keep(list: &mut VecDeque<Failure>, failure: Failure) {
    list.push_front(failure);
    list.truncate(RECENT);
}

impl Dashboard {
    /// Notes a request that failed. Nothing is written until the next measurement.
    pub fn failed(&self, method: &str, route: &str, status: u16, code: Option<&str>) {
        let failure = Failure {
            at: now_ms(),
            method: method.chars().take(10).collect(),
            route: route.to_owned(),
            status: status.into(),
            code: code.map(str::to_owned),
            stream: plays(route),
        };
        let mut failures = lock(&self.failures);
        if failure.stream {
            keep(&mut failures.streams, failure.clone());
        }
        keep(&mut failures.recent, failure.clone());
        if failures.pending.len() < PENDING {
            failures.pending.push(failure);
        }
    }
}

/// Measures until the server goes.
pub async fn work(app: Weak<App>) {
    let mut ticks = tokio::time::interval(INTERVAL);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let Some(app) = app.upgrade() else { return };
        app.dashboard.host.refresh().await;
        let total = app.metrics.sent.load(std::sync::atomic::Ordering::Relaxed);
        let now = Instant::now();
        let (over, minute) = {
            let mut meter = lock(&app.dashboard.meter);
            (meter.measure(total, now), meter.finished(now))
        };
        if let Some(over) = over {
            app.streams.measure(over);
            app.nodes.measure(over);
        }
        if let Err(error) = history::write(&app, minute).await {
            tracing::warn!(%error, "cannot keep the dashboard's history");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_what_was_sent_over_the_time_it_took() {
        let mut meter = Meter::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(meter.measure(1000, start).is_none());
        assert_eq!(meter.now, None, "nothing is known from one reading");
        meter.measure(51_000, at(5));
        assert_eq!(meter.now.map(|n| n.0), Some(10_000));
        meter.measure(51_000, at(10));
        assert_eq!((meter.now.map(|n| n.0), meter.peak), (Some(0), Some(10_000)));
        assert_eq!(meter.finished(at(30)), None);
        assert_eq!(meter.finished(at(60)), Some((50_000, 10_000)));
        assert_eq!(meter.finished(at(120)), None);
    }

    #[test]
    fn failures_are_bounded_and_the_streaming_ones_kept_apart() {
        let dashboard = Dashboard::default();
        for _ in 0..PENDING + 10 {
            dashboard.failed("GET", "/api/v1/works/{id}", 404, Some("work_not_found"));
        }
        dashboard.failed("GET", "/api/v1/files/{id}/stream", 503, Some("storage_unavailable"));
        let failures = lock(&dashboard.failures);
        assert_eq!(failures.pending.len(), PENDING);
        assert_eq!(failures.recent.len(), RECENT);
        assert!(failures.recent[0].stream);
        assert_eq!(failures.streams.len(), 1);
        for route in ["/public/session/{id}/track/{index}", "/api/items/{id}/file/{file}"] {
            assert!(plays(route), "{route}");
        }
        assert!(!plays("/api/items/{id}/file/{file}/download"));
    }
}
