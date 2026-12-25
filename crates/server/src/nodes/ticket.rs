//! The address of one file on one node, good until a time. It holds no path, account or
//! credential: only identifiers, and a keyed MAC over them.

/// What a node and the primary share. The number says which, after it has been replaced.
#[derive(Clone)]
pub struct Key {
    pub id: u32,
    pub secret: [u8; 32],
}

/// What a signed address says.
#[derive(Debug, PartialEq, Eq)]
pub struct Claims {
    pub node: String,
    /// Who asked for what, known to the primary alone.
    pub grant: String,
    pub file: String,
    /// Seconds since 1970 after which no request may begin.
    pub expires: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Signed with a key that isn't among those given.
    UnknownKey,
    /// Not made by the holder of the key, or changed since.
    Forged,
    Expired,
}

fn mac(key: &Key, signed: &str) -> blake3::Hash {
    blake3::keyed_hash(&key.secret, signed.as_bytes())
}

/// The names and identifiers hold no dot.
pub fn sign(key: &Key, claims: &Claims) -> String {
    let Claims { node, grant, file, expires } = claims;
    let signed = format!("v1.{}.{node}.{grant}.{file}.{expires}", key.id);
    let mac = mac(key, &signed).to_hex();
    format!("{signed}.{mac}")
}

pub fn verify<'a>(
    keys: impl IntoIterator<Item = &'a Key>,
    ticket: &str,
    now: i64,
) -> Result<Claims, Refused> {
    let (signed, given) = ticket.rsplit_once('.').ok_or(Refused::Forged)?;
    // Parsed as bytes and compared in constant time.
    let given = blake3::Hash::from_hex(given).map_err(|_| Refused::Forged)?;
    let parts: Vec<&str> = signed.split('.').collect();
    let ["v1", id, node, grant, file, expires] = parts[..] else { return Err(Refused::Forged) };
    let id: u32 = id.parse().map_err(|_| Refused::Forged)?;
    let key = keys.into_iter().find(|key| key.id == id).ok_or(Refused::UnknownKey)?;
    if mac(key, signed) != given {
        return Err(Refused::Forged);
    }
    let expires: i64 = expires.parse().map_err(|_| Refused::Forged)?;
    if now >= expires {
        return Err(Refused::Expired);
    }
    Ok(Claims { node: node.to_owned(), grant: grant.to_owned(), file: file.to_owned(), expires })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_signed_and_in_time_is_taken() {
        let key = Key { id: 3, secret: [7; 32] };
        let claims = Claims { node: "eu".into(), grant: "g-1".into(), file: "f-1".into(), expires: 100 };
        let ticket = sign(&key, &claims);
        assert_eq!(verify([&key], &ticket, 99), Ok(claims));
        assert_eq!(verify([&key], &ticket, 100), Err(Refused::Expired));
        for (from, to) in [(".eu.", ".us."), (".g-1.", ".g-2."), (".f-1.", ".f-2."), (".100.", ".900.")] {
            let changed = ticket.replace(from, to);
            assert_eq!(verify([&key], &changed, 99), Err(Refused::Forged), "{to}");
        }
        let other = Key { id: 3, secret: [8; 32] };
        assert_eq!(verify([&other], &ticket, 99), Err(Refused::Forged));
        assert_eq!(verify([&Key { id: 4, secret: [7; 32] }], &ticket, 99), Err(Refused::UnknownKey));
        for junk in ["", "v1", "a.b.c", "v1.3.eu.g.f.100.zz"] {
            assert_eq!(verify([&key], junk, 0), Err(Refused::Forged), "{junk}");
        }
    }
}
