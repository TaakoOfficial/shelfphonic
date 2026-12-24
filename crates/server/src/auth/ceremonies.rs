//! What is remembered between the two halves of a sign-in: a challenge sent to a passkey,
//! or a trip to the provider and back. Anyone may start one, so what is kept is bounded.
//! Held in memory: a restart only means starting again.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::limiter::network;
use super::random_token;
use crate::error::Result;

/// Long enough to find a security key or type a password at the provider.
pub const LIFETIME: Duration = Duration::from_secs(10 * 60);
const PER_CLIENT: usize = 10;
const IN_ALL: usize = 20_000;

struct Entry<T> {
    client: IpAddr,
    since: Instant,
    value: T,
}

pub struct Pending<T>(Mutex<HashMap<String, Entry<T>>>);

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

/// Drops the oldest entry that `which` accepts, while there are `limit` or more of them.
fn make_room<T>(entries: &mut HashMap<String, Entry<T>>, limit: usize, which: impl Fn(&Entry<T>) -> bool) {
    while entries.values().filter(|entry| which(entry)).count() >= limit {
        let oldest = entries
            .iter()
            .filter(|(_, entry)| which(entry))
            .min_by_key(|(_, entry)| entry.since)
            .map(|(id, _)| id.clone());
        let Some(oldest) = oldest else { return };
        entries.remove(&oldest);
    }
}

impl<T> Pending<T> {
    /// Keeps a value and returns the unguessable name it can be taken back with.
    pub fn insert(&self, client: IpAddr, value: T) -> Result<String> {
        let id = random_token()?;
        let client = network(client);
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|_, entry| entry.since.elapsed() < LIFETIME);
        // One client crowds out only itself.
        make_room(&mut entries, PER_CLIENT, |entry| entry.client == client);
        make_room(&mut entries, IN_ALL, |_| true);
        entries.insert(id.clone(), Entry { client, since: Instant::now(), value });
        Ok(id)
    }

    /// Each is used once.
    pub fn take(&self, id: &str) -> Option<T> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(id).filter(|entry| entry.since.elapsed() < LIFETIME).map(|entry| entry.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_taken_once_and_a_client_cannot_fill_the_room() {
        let pending = Pending::default();
        let busy: IpAddr = "203.0.113.5".parse().unwrap();
        let other: IpAddr = "198.51.100.7".parse().unwrap();
        let kept = pending.insert(other, 0).unwrap();
        let first = pending.insert(busy, 1).unwrap();
        let ids: Vec<_> = (0..PER_CLIENT).map(|n| pending.insert(busy, n).unwrap()).collect();
        assert_eq!(pending.take(&first), None, "the oldest made way");
        assert_eq!(pending.take(&ids[9]), Some(9));
        assert_eq!(pending.take(&ids[9]), None);
        assert_eq!(pending.take(&kept), Some(0));
    }
}
