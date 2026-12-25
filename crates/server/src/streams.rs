//! How many things an account plays at once.
//!
//! Each thing playing on a device holds one of the account's places. Audio is only sent to
//! whoever holds one, and a response is cut off when its place is taken away, so no account
//! ever receives more streams at once than it is allowed. A place that is paused, or that
//! nothing has been heard of for [`IDLE`], may be taken by something else. Nothing is kept
//! over a restart. What this can't do is in docs/security/threat-model.md.
//!
//! What is playing is also noted for every account, limited or not, for the administrator's
//! dashboard. That is kept in memory only, and forgotten [`IDLE`] after it was last heard of.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::response::Response;

use crate::auth::Viewer;
use crate::catalog::FileLocation;
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::tap::{self, Seen};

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
struct Accounts {
    places: Mutex<HashMap<String, Vec<Slot>>>,
    /// Never held while `places` is being locked.
    playing: Mutex<HashMap<Key, Playback>>,
}

/// Cheap to clone: clones share the places.
#[derive(Default, Clone)]
pub struct Streams(Arc<Accounts>);

/// A place held, to send something under.
#[derive(Clone)]
pub struct Held {
    streams: Streams,
    key: Key,
    /// Only for an account with a limit, whose responses can be cut off.
    gone: Option<Arc<AtomicBool>>,
    joined: bool,
}

/// One thing on one sign-in of one account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub user: String,
    pub device: String,
    /// The edition or episode.
    pub thing: String,
}

impl Key {
    fn of(viewer: &Viewer, thing: &str) -> Self {
        Self { user: viewer.user_id.clone(), device: viewer.session_id.clone(), thing: thing.to_owned() }
    }
}

/// What a response carries, noted on it by whatever made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// The format of the original.
    pub format: String,
    pub converted: bool,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file of a library folder.
    Library { location_id: String, path: String },
    /// The server's own copy of a podcast episode.
    Download,
    /// Passed on from where a podcast's feed says it is.
    Feed,
}

impl Media {
    pub fn file(file: &FileLocation, converted: bool) -> Self {
        let source = if file.location_id.is_empty() {
            Source::Download
        } else {
            Source::Library { location_id: file.location_id.clone(), path: file.path.clone() }
        };
        Self { format: file.format.clone(), converted, source }
    }
}

/// What the dashboard is told about something that is playing.
#[derive(Debug, Clone)]
pub struct Playback {
    pub username: String,
    /// Unknown until something of it has been sent from here.
    pub media: Option<Media>,
    pub paused: bool,
    pub started_at: i64,
    /// Bytes of audio sent for it.
    pub sent: u64,
    /// How fast it was sent over the last measured interval.
    pub bytes_per_second: Option<u64>,
    seen: Instant,
    unmeasured: u64,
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
        self.0.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn activity(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Playback>> {
        self.0.playing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a place for `thing` on the viewer's device, or keeps the one it has.
    pub fn claim(&self, viewer: &Viewer, thing: &str) -> Result<Held> {
        let now = Instant::now();
        let gone = match viewer.max_streams() {
            Some(most) => Some(self.claim_at(&viewer.user_id, &viewer.session_id, thing, most, now)?),
            None => None,
        };
        let key = Key::of(viewer, thing);
        self.note(key.clone(), &viewer.username, now);
        Ok(Held { streams: self.clone(), key, gone, joined: false })
    }

    /// For something that is sent without taking a place: it is counted towards what already
    /// plays on this sign-in, and is nothing of its own.
    pub fn joining(&self, viewer: &Viewer, thing: &str) -> Held {
        Held { streams: self.clone(), key: Key::of(viewer, thing), gone: None, joined: true }
    }

    fn note(&self, key: Key, username: &str, now: Instant) {
        let mut playing = self.activity();
        playing.retain(|_, p| now.duration_since(p.seen) < IDLE);
        let playback = playing.entry(key).or_insert_with(|| Playback {
            username: username.to_owned(),
            media: None,
            paused: false,
            started_at: now_ms(),
            sent: 0,
            bytes_per_second: None,
            seen: now,
            unmeasured: 0,
        });
        (playback.seen, playback.paused) = (now, false);
    }

    /// What has been heard of within [`IDLE`], oldest first.
    pub fn playing(&self) -> Vec<(Key, Playback)> {
        let now = Instant::now();
        let mut playing = self.activity();
        playing.retain(|_, p| now.duration_since(p.seen) < IDLE);
        let mut all: Vec<_> = playing.iter().map(|(k, p)| (k.clone(), p.clone())).collect();
        all.sort_by(|a, b| a.1.started_at.cmp(&b.1.started_at).then_with(|| a.0.thing.cmp(&b.0.thing)));
        all
    }

    /// Turns what each playback was sent since the last call into a rate.
    pub fn measure(&self, over: Duration) {
        let millis = u64::try_from(over.as_millis()).unwrap_or(u64::MAX).max(1);
        for playback in self.activity().values_mut() {
            playback.bytes_per_second = Some(playback.unmeasured.saturating_mul(1000) / millis);
            playback.unmeasured = 0;
        }
    }

    fn forget(&self, user: &str, device: &str, thing: &str) {
        let key = Key { user: user.to_owned(), device: device.to_owned(), thing: thing.to_owned() };
        self.activity().remove(&key);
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
            let dropped = drop_slot(slots, at);
            self.forget(user, &dropped.device, &dropped.thing);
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
        self.release_where(viewer, |device, held| device == viewer.session_id && held != thing);
        self.claim(viewer, thing).map(drop)
    }

    /// The player is paused: its place may be taken until it plays again.
    pub fn pause(&self, viewer: &Viewer, thing: &str) {
        if let Some(playback) = self.activity().get_mut(&Key::of(viewer, thing)) {
            (playback.paused, playback.seen) = (true, Instant::now());
        }
        let mut accounts = self.accounts();
        let slots = accounts.get_mut(&viewer.user_id).into_iter().flatten();
        for slot in slots.filter(|s| s.device == viewer.session_id && s.thing == thing) {
            slot.paused = true;
        }
    }

    /// The player has stopped, and what was being sent to it ends.
    pub fn release(&self, viewer: &Viewer, thing: &str) {
        self.release_where(viewer, |device, held| device == viewer.session_id && held == thing);
    }

    /// `over` is asked about a device and what it plays.
    fn release_where(&self, viewer: &Viewer, over: impl Fn(&str, &str) -> bool) {
        self.activity().retain(|key, _| key.user != viewer.user_id || !over(&key.device, &key.thing));
        let mut accounts = self.accounts();
        if let Some(slots) = accounts.get_mut(&viewer.user_id) {
            slots.retain(|slot| {
                let over = over(&slot.device, &slot.thing);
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

fn drop_slot(slots: &mut Vec<Slot>, at: usize) -> Slot {
    let slot = slots.remove(at);
    slot.gone.store(true, Ordering::Relaxed);
    slot
}

impl Held {
    /// The edition or episode it is for.
    pub fn thing(&self) -> &str {
        &self.key.thing
    }

    /// Whether it was claimed, rather than joined to what already plays.
    pub fn claimed(&self) -> bool {
        !self.joined
    }

    /// Whether the place has been taken away, so that nothing more may be sent under it.
    pub fn cut(&self) -> bool {
        self.gone.as_ref().is_some_and(|gone| gone.load(Ordering::Relaxed))
    }

    /// Notes what is being sent, for the dashboard.
    pub fn carries(&self, media: &Media) {
        if let Some(playback) = self.streams.activity().get_mut(&self.key) {
            playback.media = Some(media.clone());
        }
    }

    /// Counts bytes of audio sent for it.
    pub fn sent(&self, bytes: u64) {
        if let Some(gone) = &self.gone {
            self.streams.heard(&self.key.user, gone);
        }
        if let Some(playback) = self.streams.activity().get_mut(&self.key) {
            playback.seen = Instant::now();
            playback.sent += bytes;
            playback.unmeasured += bytes;
        }
    }

    /// The response, sent for as long as the place is held, and counted.
    pub fn over(self, response: Response) -> Response {
        let media = response.extensions().get::<Media>().cloned();
        if let Some(media) = &media {
            self.carries(media);
        }
        if self.gone.is_none() && media.is_none() {
            return response;
        }
        tap::watch(response, move |seen| {
            match seen {
                Seen::Asking if self.cut() => {
                    // An error, so that the player knows it was cut off and not finished.
                    return Some(std::io::Error::other("this account is playing too many things at once"));
                }
                Seen::Sent(bytes) if media.is_some() => self.sent(bytes as u64),
                // Nothing of its own to count, but the place is still in use.
                Seen::Sent(_) => {
                    if let Some(gone) = &self.gone {
                        self.streams.heard(&self.key.user, gone);
                    }
                }
                Seen::Asking | Seen::Broke => {}
            }
            None
        })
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
    fn what_plays_is_noted_and_measured() {
        let streams = Streams::default();
        let now = Instant::now();
        let key = |device: &str| Key { user: "u".into(), device: device.into(), thing: "a".into() };
        streams.note(key("phone"), "lee", now);
        streams.activity().get_mut(&key("phone")).unwrap().unmeasured = 10_000;
        streams.measure(Duration::from_secs(5));
        let playing = streams.playing();
        assert_eq!(playing.len(), 1);
        assert_eq!(playing[0].1.bytes_per_second, Some(2000));
        // Something not heard of for long enough is not playing.
        streams.note(key("laptop"), "lee", now + IDLE);
        assert_eq!(streams.playing().iter().map(|p| p.0.device.as_str()).collect::<Vec<_>>(), ["laptop"]);
    }

    #[test]
    fn a_place_given_away_is_no_longer_playing() {
        let streams = Streams::default();
        let now = Instant::now();
        let key = Key { user: "u".into(), device: "phone".into(), thing: "a".into() };
        streams.claim_at("u", "phone", "a", 1, now).unwrap();
        streams.note(key, "lee", now);
        streams.claim_at("u", "laptop", "b", 1, now + IDLE).unwrap();
        assert!(streams.activity().is_empty());
    }

    #[test]
    fn accounts_do_not_share_places() {
        let streams = Streams::default();
        let now = Instant::now();
        streams.claim_at("u", "phone", "a", 1, now).unwrap();
        assert!(streams.claim_at("v", "phone", "a", 1, now).is_ok());
    }
}
