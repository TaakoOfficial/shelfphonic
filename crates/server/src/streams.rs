//! How many things an account plays at once.
//!
//! Each thing playing on a device holds one of the account's places. Audio is only sent to
//! whoever holds one, and a response is cut off when its place is taken away, so no account
//! ever receives more streams at once than it is allowed. A place that is paused, or that
//! nothing has been heard of for [`IDLE`], may be taken by something else. Nothing is kept
//! over a restart. What this can't do is in docs/security/threat-model.md.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::response::Response;
use futures::StreamExt;

use crate::auth::Viewer;
use crate::error::{AppError, Result};

/// A player says it is playing more often than this, and an app reports its position.
pub const IDLE: Duration = Duration::from_secs(120);

struct Slot {
    /// The sign-in that plays.
    device: String,
    /// The edition or episode.
    thing: String,
    seen: Instant,
    paused: bool,
    /// Set when the place is given up, which ends what is being sent for it.
    gone: Arc<AtomicBool>,
}

impl Slot {
    fn free(&self, now: Instant) -> bool {
        self.paused || now.duration_since(self.seen) >= IDLE
    }
}

#[derive(Default)]
struct Accounts(Mutex<HashMap<String, Vec<Slot>>>);

/// Cheap to clone: clones share the places.
#[derive(Default, Clone)]
pub struct Streams(Arc<Accounts>);

/// A place held, to send something under. Nothing for an account without a limit.
pub struct Held(Option<Holding>);

struct Holding {
    streams: Streams,
    user: String,
    gone: Arc<AtomicBool>,
}

fn full(most: i64) -> AppError {
    let things = if most == 1 { "one thing".to_owned() } else { format!("{most} things") };
    AppError::conflict(
        "stream_limit",
        format!("This account can play {things} at once. Stop playing somewhere else and try again."),
    )
}

impl Streams {
    fn accounts(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<Slot>>> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a place for `thing` on the viewer's device, or keeps the one it has.
    pub fn claim(&self, viewer: &Viewer, thing: &str) -> Result<Held> {
        match viewer.max_streams() {
            Some(most) => {
                let gone = self.claim_at(&viewer.user_id, &viewer.session_id, thing, most, Instant::now())?;
                Ok(Held(Some(Holding { streams: self.clone(), user: viewer.user_id.clone(), gone })))
            }
            None => Ok(Held(None)),
        }
    }

    fn claim_at(
        &self,
        user: &str,
        device: &str,
        thing: &str,
        most: i64,
        now: Instant,
    ) -> Result<Arc<AtomicBool>> {
        let most = usize::try_from(most).unwrap_or(0);
        let mut accounts = self.accounts();
        let slots = accounts.entry(user.to_owned()).or_default();
        if let Some(at) = slots.iter().position(|s| s.device == device && s.thing == thing) {
            // After the limit is lowered, those that came first keep their places.
            if at < most {
                let slot = &mut slots[at];
                (slot.seen, slot.paused) = (now, false);
                return Ok(slot.gone.clone());
            }
            drop_slot(slots, at);
        }
        while slots.len() >= most {
            // The one longest unheard of, among those that may be taken.
            let oldest = slots.iter().enumerate().filter(|(_, s)| s.free(now)).min_by_key(|(_, s)| s.seen);
            let Some((at, _)) = oldest else { return Err(full(most as i64)) };
            drop_slot(slots, at);
        }
        let gone = Arc::new(AtomicBool::new(false));
        slots.push(Slot {
            device: device.to_owned(),
            thing: thing.to_owned(),
            seen: now,
            paused: false,
            gone: gone.clone(),
        });
        Ok(gone)
    }

    /// For an app that starts playing something: whatever else the same sign-in was playing
    /// is over.
    pub fn start(&self, viewer: &Viewer, thing: &str) -> Result<()> {
        self.release_where(viewer, |slot| slot.device == viewer.session_id && slot.thing != thing);
        self.claim(viewer, thing).map(drop)
    }

    /// The player is paused: its place may be taken until it plays again.
    pub fn pause(&self, viewer: &Viewer, thing: &str) {
        let mut accounts = self.accounts();
        let slots = accounts.get_mut(&viewer.user_id).into_iter().flatten();
        for slot in slots.filter(|s| s.device == viewer.session_id && s.thing == thing) {
            slot.paused = true;
        }
    }

    /// The player has stopped, and what was being sent to it ends.
    pub fn release(&self, viewer: &Viewer, thing: &str) {
        self.release_where(viewer, |slot| slot.device == viewer.session_id && slot.thing == thing);
    }

    fn release_where(&self, viewer: &Viewer, over: impl Fn(&Slot) -> bool) {
        let mut accounts = self.accounts();
        if let Some(slots) = accounts.get_mut(&viewer.user_id) {
            slots.retain(|slot| {
                let over = over(slot);
                if over {
                    slot.gone.store(true, Ordering::Relaxed);
                }
                !over
            });
            if slots.is_empty() {
                accounts.remove(&viewer.user_id);
            }
        }
    }

    /// Something is still being sent for this place.
    fn heard(&self, user: &str, gone: &Arc<AtomicBool>) {
        let mut accounts = self.accounts();
        let slot = accounts.get_mut(user).into_iter().flatten().find(|s| Arc::ptr_eq(&s.gone, gone));
        if let Some(slot) = slot {
            slot.seen = Instant::now();
        }
    }
}

fn drop_slot(slots: &mut Vec<Slot>, at: usize) {
    slots.remove(at).gone.store(true, Ordering::Relaxed);
}

impl Held {
    /// The response, sent for as long as the place is held.
    pub fn over(self, response: Response) -> Response {
        let Some(holding) = self.0 else { return response };
        let (parts, body) = response.into_parts();
        let mut data = body.into_data_stream();
        let body = futures::stream::poll_fn(move |context| {
            if holding.gone.load(Ordering::Relaxed) {
                // An error, so that the player knows it was cut off and not finished.
                let cut = std::io::Error::other("this account is playing too many things at once");
                return std::task::Poll::Ready(Some(Err(axum::Error::new(cut))));
            }
            let next = data.poll_next_unpin(context);
            if matches!(next, std::task::Poll::Ready(Some(Ok(_)))) {
                holding.streams.heard(&holding.user, &holding.gone);
            }
            next
        });
        // Compression may ask again after an error.
        Response::from_parts(parts, Body::from_stream(body.fuse()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_counted_and_the_idle_ones_given_away() {
        let streams = Streams::default();
        let now = Instant::now();
        let claim = |device: &str, thing: &str, at: Instant| streams.claim_at("u", device, thing, 2, at);
        let first = claim("phone", "a", now).unwrap();
        let second = claim("laptop", "b", now).unwrap();
        assert!(claim("tablet", "c", now).is_err());
        // The same thing on the same device is one place, not two.
        assert!(claim("phone", "a", now).is_ok());
        // The same thing on another device is another.
        assert!(claim("tablet", "a", now).is_err());

        // Heard from a second ago is playing; not for two minutes is not.
        let later = now + IDLE - Duration::from_secs(1);
        claim("phone", "a", later).unwrap();
        assert!(claim("tablet", "c", later).is_err());
        claim("tablet", "c", now + IDLE).unwrap();
        assert!(second.load(Ordering::Relaxed), "the silent one is cut off");
        assert!(!first.load(Ordering::Relaxed));
    }

    #[test]
    fn a_lower_limit_holds_at_once() {
        let streams = Streams::default();
        let now = Instant::now();
        streams.claim_at("u", "phone", "a", 2, now).unwrap();
        let second = streams.claim_at("u", "laptop", "b", 2, now).unwrap();
        assert!(streams.claim_at("u", "laptop", "b", 1, now).is_err());
        assert!(second.load(Ordering::Relaxed));
        assert!(streams.claim_at("u", "phone", "a", 1, now).is_ok());
    }

    #[test]
    fn accounts_do_not_share_places() {
        let streams = Streams::default();
        let now = Instant::now();
        streams.claim_at("u", "phone", "a", 1, now).unwrap();
        assert!(streams.claim_at("v", "phone", "a", 1, now).is_ok());
    }
}
