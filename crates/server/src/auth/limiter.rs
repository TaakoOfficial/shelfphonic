use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_TRACKED: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// One client guessing at one account.
    Pair(IpAddr, String),
    /// One client trying many accounts.
    Client(IpAddr),
    /// Many clients guessing at one account. Set high, because reaching it also locks
    /// the owner out.
    Account(String),
}

impl Key {
    fn limit(&self) -> u32 {
        match self {
            Self::Pair(..) => 10,
            Self::Client(_) => 30,
            Self::Account(_) => 200,
        }
    }
}

/// Counts failed sign-ins in fixed ten-minute windows.
#[derive(Default)]
pub struct Limiter {
    failures: Mutex<HashMap<Key, (u32, Instant)>>,
}

fn keys(ip: IpAddr, username: &str) -> [Key; 3] {
    let ip = network(ip);
    let name = username.to_lowercase();
    [Key::Pair(ip, name.clone()), Key::Client(ip), Key::Account(name)]
}

/// A home IPv6 connection owns a whole /64, so its addresses count together.
pub(super) fn network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & !u128::from(u64::MAX)).into()),
        v4 => v4,
    }
}

impl Limiter {
    pub fn allows(&self, ip: IpAddr, username: &str) -> bool {
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        keys(ip, username).iter().all(|key| {
            failures.get(key).is_none_or(|(n, since)| *n < key.limit() || since.elapsed() >= WINDOW)
        })
    }

    /// For sign-ins that name no account: only the client is counted, so that guessing
    /// can't stop other people signing in that way.
    pub fn allows_client(&self, ip: IpAddr) -> bool {
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        let key = Key::Client(network(ip));
        failures.get(&key).is_none_or(|(n, since)| *n < key.limit() || since.elapsed() >= WINDOW)
    }

    pub fn record_client_failure(&self, ip: IpAddr) {
        self.count([Key::Client(network(ip))]);
    }

    pub fn record_failure(&self, ip: IpAddr, username: &str) {
        self.count(keys(ip, username));
    }

    fn count(&self, counted: impl IntoIterator<Item = Key>) {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        if failures.len() >= MAX_TRACKED {
            failures.retain(|_, (_, since)| since.elapsed() < WINDOW);
        }
        for key in counted {
            if failures.len() >= MAX_TRACKED && !failures.contains_key(&key) {
                continue;
            }
            let entry = failures.entry(key).or_insert((0, Instant::now()));
            if entry.1.elapsed() >= WINDOW {
                *entry = (0, Instant::now());
            }
            entry.0 += 1;
        }
    }

    /// A correct password clears the pair, but not the client's wider count.
    pub fn forget(&self, ip: IpAddr, username: &str) {
        let [pair, ..] = keys(ip, username);
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).remove(&pair);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_a_guessing_client_without_locking_out_others() {
        let limiter = Limiter::default();
        let attacker: IpAddr = "203.0.113.5".parse().unwrap();
        let owner: IpAddr = "198.51.100.7".parse().unwrap();
        for _ in 0..10 {
            assert!(limiter.allows(attacker, "Admin"));
            limiter.record_failure(attacker, "Admin");
        }
        assert!(!limiter.allows(attacker, "admin"), "names compare without case");
        assert!(limiter.allows(owner, "admin"));
        for n in 0..20 {
            limiter.record_failure(attacker, &format!("user{n}"));
        }
        assert!(!limiter.allows(attacker, "someone-new"));
    }

    #[test]
    fn an_ipv6_network_counts_once() {
        let a = network("2001:db8:1:2::1".parse().unwrap());
        assert_eq!(a, network("2001:db8:1:2:ffff::9".parse().unwrap()));
        assert_ne!(a, network("2001:db8:1:3::1".parse().unwrap()));
        let mapped = network("::ffff:192.0.2.1".parse().unwrap());
        assert_eq!(mapped, "192.0.2.1".parse::<IpAddr>().unwrap());
    }
}
