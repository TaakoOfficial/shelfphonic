//! Encrypts what the database must keep but may not hold in the clear, such as the keys to
//! a bucket. A copy of the database alone, such as a backup, does not give them away.

use std::path::Path;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};

use crate::auth::load_or_create_key;

pub struct Secrets {
    key: RandomizedNonceKey,
}

impl Secrets {
    pub fn new(key_path: &Path) -> anyhow::Result<Self> {
        let key = load_or_create_key(key_path)?;
        let key = RandomizedNonceKey::new(&AES_256_GCM, &key[..32])
            .map_err(|_| anyhow::anyhow!("cannot use {}", key_path.display()))?;
        Ok(Self { key })
    }

    /// The result opens only with the same `owner`, so that it can't be moved to another row.
    pub fn seal(&self, plain: &[u8], owner: &str) -> anyhow::Result<Vec<u8>> {
        let mut data = plain.to_vec();
        let nonce = self
            .key
            .seal_in_place_append_tag(Aad::from(owner.as_bytes()), &mut data)
            .map_err(|_| anyhow::anyhow!("cannot encrypt"))?;
        Ok([nonce.as_ref().as_slice(), &data].concat())
    }

    /// `None` if it was sealed with another key, for another owner, or has been changed.
    pub fn open(&self, sealed: &[u8], owner: &str) -> Option<Vec<u8>> {
        let (nonce, data) = sealed.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut data = data.to_vec();
        let length = self.key.open_in_place(nonce, Aad::from(owner.as_bytes()), &mut data).ok()?.len();
        data.truncate(length);
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_key_and_owner_open_it() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::new(&dir.path().join("secrets.key")).unwrap();
        let sealed = secrets.seal(b"hidden words", "one").unwrap();
        assert!(!sealed.windows(6).any(|part| part == b"hidden"));
        assert_ne!(sealed, secrets.seal(b"hidden words", "one").unwrap());
        // Read again, as after a restart.
        let again = Secrets::new(&dir.path().join("secrets.key")).unwrap();
        assert_eq!(again.open(&sealed, "one").unwrap(), b"hidden words");
        assert!(again.open(&sealed, "two").is_none());
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(again.open(&changed, "one").is_none());
        assert!(again.open(b"short", "one").is_none());
        let other = Secrets::new(&dir.path().join("other.key")).unwrap();
        assert!(other.open(&sealed, "one").is_none());
    }
}
