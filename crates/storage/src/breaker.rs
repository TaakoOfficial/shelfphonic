//! Leaves storage alone for a while once it keeps failing.
//!
//! Only failures that say nothing about a particular file count. While storage is left alone
//! it is answered for with [`StorageError::Resting`], which, like any other outage, never
//! means that a file is gone. After the wait one request is let through to see.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, BoxStream, StreamExt};
use tokio::time::Instant;

use crate::{
    ByteRange, ByteStream, Capabilities, ListEntry, ObjectKey, ObjectMeta, StorageError, StorageProvider,
};

/// Failures in a row before storage is left alone.
const FAILURES: u32 = 5;
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(10 * 60);

/// Finding out about files and fetching them are counted apart: a server that lists well and
/// fails every download keeps failing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Look = 0,
    Read = 1,
}

#[derive(Default)]
struct State {
    failures: [u32; 2],
    /// Files already counted, so that asking again for one bad file counts once.
    seen: [HashSet<String>; 2],
    /// Set while storage is left alone, and until a trial has succeeded.
    until: Option<Instant>,
    /// Someone is trying it again.
    trying: bool,
    /// Trials that failed, which make the wait longer.
    again: u32,
    tripped: Option<Kind>,
    /// Why, as last heard.
    reason: String,
}

/// What a source that is left alone is waiting for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resting {
    pub retry_in: Duration,
    pub reason: String,
}

#[derive(Default)]
pub struct Breaker(Mutex<State>);

impl Breaker {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` while requests go through.
    pub fn resting(&self) -> Option<Resting> {
        let state = self.state();
        state.until.map(|until| Resting {
            retry_in: until.saturating_duration_since(Instant::now()),
            reason: state.reason.clone(),
        })
    }

    /// Forgets all failures, as when someone asks to try again now.
    pub fn wake(&self) {
        *self.state() = State::default();
    }

    fn admit(self: &Arc<Self>, key: Option<&str>) -> Result<Admission, StorageError> {
        let mut state = self.state();
        let mut trial = false;
        if let Some(until) = state.until {
            let now = Instant::now();
            if now < until || state.trying {
                let retry_in = until.saturating_duration_since(now).max(Duration::from_secs(1));
                return Err(StorageError::Resting { retry_in, reason: state.reason.clone() });
            }
            state.trying = true;
            trial = true;
        }
        Ok(Admission { breaker: self.clone(), trial, key: key.map(str::to_owned) })
    }
}

/// Leave to make one request. Dropped without a verdict, it counts for nothing.
struct Admission {
    breaker: Arc<Breaker>,
    trial: bool,
    /// The file asked for, or none where the question was about the source itself.
    key: Option<String>,
}

impl Admission {
    fn succeeded(mut self, kind: Kind) {
        let mut state = self.breaker.state();
        if self.trial {
            state.trying = false;
            state.until = None;
            self.trial = false;
            if state.tripped == Some(kind) {
                state.again = 0;
                state.tripped = None;
            } else if let Some(tripped) = state.tripped {
                // What broke has not been shown to work yet.
                state.failures[tripped as usize] = FAILURES - 1;
                state.seen[tripped as usize].clear();
            }
        }
        if state.until.is_none() {
            state.failures[kind as usize] = 0;
            state.seen[kind as usize].clear();
        }
    }

    fn failed(mut self, kind: Kind, reason: String) {
        let mut state = self.breaker.state();
        if self.trial {
            state.trying = false;
            state.again = state.again.saturating_add(1);
            self.trial = false;
        } else if state.until.is_some() {
            // Asked before the wait began; it says nothing new.
            return;
        } else {
            if let Some(key) = self.key.take()
                && !state.seen[kind as usize].insert(key)
            {
                return;
            }
            state.failures[kind as usize] += 1;
            if state.failures[kind as usize] < FAILURES {
                return;
            }
        }
        let wait = FIRST_WAIT.saturating_mul(1 << state.again.min(10)).min(LONGEST_WAIT);
        state.until = Some(Instant::now() + wait);
        state.tripped = Some(kind);
        state.reason = reason;
    }

    /// Judges an answer. Only storage that could not be had has failed.
    fn judge<T>(self, kind: Kind, result: &Result<T, StorageError>) {
        match result {
            Err(StorageError::Unavailable(reason)) => self.failed(kind, reason.clone()),
            _ => self.succeeded(kind),
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if self.trial {
            self.breaker.state().trying = false;
        }
    }
}

/// A provider behind a [`Breaker`].
pub struct Guarded {
    inner: Arc<dyn StorageProvider>,
    breaker: Arc<Breaker>,
}

impl Guarded {
    pub fn new(inner: Arc<dyn StorageProvider>, breaker: Arc<Breaker>) -> Self {
        Self { inner, breaker }
    }
}

/// Watches a body arrive: a broken one is a failure, and one that was read in part and then
/// dropped, as players do, is not.
fn watched(body: ByteStream, admission: Admission) -> ByteStream {
    struct Watched {
        body: ByteStream,
        breaker: Arc<Breaker>,
        admission: Option<Admission>,
        arrived: bool,
        key: Option<String>,
    }
    impl Drop for Watched {
        fn drop(&mut self) {
            if self.arrived
                && let Some(admission) = self.admission.take()
            {
                admission.succeeded(Kind::Read);
            }
        }
    }
    let breaker = admission.breaker.clone();
    let key = admission.key.clone();
    let watched = Watched { body, breaker, admission: Some(admission), arrived: false, key };
    stream::unfold(watched, |mut watched| async move {
        match watched.body.next().await {
            Some(Ok(piece)) => {
                watched.arrived = true;
                // A trial must not stay open for as long as a whole book plays.
                if watched.admission.as_ref().is_some_and(|a| a.trial)
                    && let Some(admission) = watched.admission.take()
                {
                    admission.succeeded(Kind::Read);
                }
                Some((Ok(piece), watched))
            }
            Some(Err(error)) => {
                // Also counts when a trial was already judged a success on its first piece.
                let admission = watched.admission.take().unwrap_or_else(|| Admission {
                    breaker: watched.breaker.clone(),
                    trial: false,
                    key: watched.key.clone(),
                });
                // Not the error's own words, which may be the server's.
                admission.failed(Kind::Read, "downloads from the storage server break off".into());
                watched.arrived = false;
                Some((Err(error), watched))
            }
            None => {
                if let Some(admission) = watched.admission.take() {
                    admission.succeeded(Kind::Read);
                }
                None
            }
        }
    })
    .fuse()
    .boxed()
}

#[async_trait]
impl StorageProvider for Guarded {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    async fn health(&self) -> Result<(), StorageError> {
        let admission = self.breaker.admit(None)?;
        let result = self.inner.health().await;
        admission.judge(Kind::Look, &result);
        result
    }

    async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
        let mut admission = Some(self.breaker.admit(None)?);
        let entries = match self.inner.list().await {
            Ok(entries) => entries,
            Err(error) => {
                let result = Err(error);
                if let Some(admission) = admission.take() {
                    admission.judge(Kind::Look, &result);
                }
                return result;
            }
        };
        // It answered. A trial must not stay open for as long as a large listing takes.
        if admission.as_ref().is_some_and(|a| a.trial)
            && let Some(admission) = admission.take()
        {
            admission.succeeded(Kind::Look);
        }
        // A listing that breaks off part way says so in an entry about no folder in particular.
        let listing = (entries, admission, self.breaker.clone(), None::<String>);
        Ok(stream::unfold(listing, |(mut entries, mut admission, breaker, mut broken)| async move {
            match entries.next().await {
                Some(entry) => {
                    if let ListEntry::Unreadable { prefix: None, reason } = &entry {
                        broken = Some(reason.clone());
                    }
                    Some((entry, (entries, admission, breaker, broken)))
                }
                None => {
                    match (admission.take(), broken) {
                        (admission, Some(reason)) => admission
                            .unwrap_or_else(|| Admission { breaker, trial: false, key: None })
                            .failed(Kind::Look, reason),
                        (Some(admission), None) => admission.succeeded(Kind::Look),
                        (None, None) => {}
                    }
                    None
                }
            }
        })
        .fuse()
        .boxed())
    }

    async fn stat(&self, key: &ObjectKey) -> Result<ObjectMeta, StorageError> {
        let admission = self.breaker.admit(Some(key.as_str()))?;
        let result = self.inner.stat(key).await;
        admission.judge(Kind::Look, &result);
        result
    }

    async fn read(&self, key: &ObjectKey, range: Option<ByteRange>) -> Result<ByteStream, StorageError> {
        let admission = self.breaker.admit(Some(key.as_str()))?;
        match self.inner.read(key, range).await {
            Ok(body) => Ok(watched(body, admission)),
            Err(error) => {
                let result = Err(error);
                admission.judge(Kind::Read, &result);
                result
            }
        }
    }

    async fn local_path(&self, key: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
        self.inner.local_path(key).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    #[derive(Default)]
    struct Flaky {
        down: AtomicBool,
        reads_fail: AtomicBool,
        asked: AtomicUsize,
    }

    impl Flaky {
        fn answer(&self, broken: bool) -> Result<(), StorageError> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            if broken || self.down.load(Ordering::Relaxed) {
                Err(StorageError::Unavailable("it is down".into()))
            } else {
                Ok(())
            }
        }
    }

    #[async_trait]
    impl StorageProvider for Flaky {
        fn capabilities(&self) -> Capabilities {
            Capabilities { range_reads: true, local_paths: false, change_events: false, copies: false }
        }
        async fn health(&self) -> Result<(), StorageError> {
            self.answer(false)
        }
        async fn list(&self) -> Result<BoxStream<'static, ListEntry>, StorageError> {
            self.answer(false)?;
            Ok(stream::empty().boxed())
        }
        async fn stat(&self, _: &ObjectKey) -> Result<ObjectMeta, StorageError> {
            self.answer(false)?;
            Err(StorageError::NotFound)
        }
        async fn read(&self, _: &ObjectKey, _: Option<ByteRange>) -> Result<ByteStream, StorageError> {
            self.answer(self.reads_fail.load(Ordering::Relaxed))?;
            Ok(stream::iter([Ok("x".into())]).boxed())
        }
        async fn local_path(&self, _: &ObjectKey) -> Result<Option<PathBuf>, StorageError> {
            Ok(None)
        }
    }

    fn set_up() -> (Arc<Flaky>, Arc<Breaker>, Guarded) {
        let flaky = Arc::new(Flaky::default());
        let breaker = Arc::new(Breaker::default());
        (flaky.clone(), breaker.clone(), Guarded::new(flaky, breaker))
    }

    fn resting<T>(result: Result<T, StorageError>) -> bool {
        matches!(result, Err(StorageError::Resting { .. }))
    }

    #[tokio::test(start_paused = true)]
    async fn leaves_a_failing_source_alone_longer_each_time() {
        let (flaky, breaker, guarded) = set_up();
        let key = ObjectKey::new("a").unwrap();
        // A missing file is an answer.
        for _ in 0..20 {
            assert!(matches!(guarded.stat(&key).await, Err(StorageError::NotFound)));
        }
        flaky.down.store(true, Ordering::Relaxed);
        for _ in 0..FAILURES {
            assert!(!resting(guarded.health().await));
        }
        let asked = flaky.asked.load(Ordering::Relaxed);
        let error = guarded.health().await.unwrap_err().to_string();
        assert!(error.contains("it is down") && error.contains("about a minute"), "{error}");
        assert!(resting(guarded.list().await) && resting(guarded.read(&key, None).await));
        assert_eq!(flaky.asked.load(Ordering::Relaxed), asked);

        let mut wait = FIRST_WAIT;
        for _ in 0..8 {
            tokio::time::advance(wait - Duration::from_millis(1)).await;
            assert!(resting(guarded.health().await));
            tokio::time::advance(Duration::from_millis(1)).await;
            // One request is let through, and fails.
            assert!(matches!(guarded.health().await, Err(StorageError::Unavailable(_))));
            assert!(resting(guarded.health().await));
            wait = (wait * 2).min(LONGEST_WAIT);
            assert_eq!(breaker.resting().unwrap().retry_in, wait);
        }
        flaky.down.store(false, Ordering::Relaxed);
        tokio::time::advance(wait).await;
        guarded.health().await.unwrap();
        assert_eq!(breaker.resting(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_lists_well_and_cannot_be_read_is_found_out() {
        let (flaky, breaker, guarded) = set_up();
        let key = ObjectKey::new("a").unwrap();
        flaky.reads_fail.store(true, Ordering::Relaxed);
        for _ in 0..20 {
            assert!(guarded.read(&key, None).await.is_err());
        }
        guarded.health().await.expect("one bad file leaves the rest alone");
        for n in 1..FAILURES {
            let other = ObjectKey::new(format!("{n}")).unwrap();
            guarded.health().await.unwrap();
            assert!(guarded.read(&other, None).await.is_err());
        }
        assert!(resting(guarded.health().await));
        // A look that works ends the wait, but one more failed read starts it again.
        tokio::time::advance(FIRST_WAIT).await;
        guarded.health().await.unwrap();
        assert!(guarded.read(&key, None).await.is_err());
        assert!(breaker.resting().is_some());
        breaker.wake();
        flaky.reads_fail.store(false, Ordering::Relaxed);
        assert!(guarded.read(&key, None).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn an_abandoned_trial_lets_another_be_made() {
        let (flaky, breaker, guarded) = set_up();
        flaky.down.store(true, Ordering::Relaxed);
        for _ in 0..FAILURES {
            let _ = guarded.health().await;
        }
        tokio::time::advance(FIRST_WAIT).await;
        let trial = breaker.admit(None).unwrap();
        assert!(resting(guarded.health().await));
        drop(trial);
        flaky.down.store(false, Ordering::Relaxed);
        guarded.health().await.unwrap();
    }
}
