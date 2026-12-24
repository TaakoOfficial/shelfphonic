//! Time-based one-time passwords (RFC 6238) as authenticator apps make them by default:
//! HMAC-SHA-1, six digits, thirty seconds. Nothing here touches the database.

use aws_lc_rs::hmac;
use subtle::ConstantTimeEq;

const STEP_SECS: i64 = 30;
pub const DIGITS: usize = 6;
/// Steps either side of the current one that are accepted, for clocks that are a little off.
const DRIFT: i64 = 1;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn code_at(secret: &[u8], step: i64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let digest = tag.as_ref();
    // RFC 4226, section 5.3. The offset is at most 15 and the digest 20 bytes.
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let mut four = [0u8; 4];
    four.copy_from_slice(&digest[offset..offset + 4]);
    let number = (u32::from_be_bytes(four) & 0x7fff_ffff) % 10u32.pow(DIGITS as u32);
    format!("{number:0width$}", width = DIGITS)
}

/// The time step whose code this is, if it is near `now_secs` and later than `after`.
pub fn matching_step(secret: &[u8], code: &str, now_secs: i64, after: i64) -> Option<i64> {
    let now = now_secs / STEP_SECS;
    (now - DRIFT..=now + DRIFT)
        .filter(|&step| step > after)
        .find(|&step| code_at(secret, step).as_bytes().ct_eq(code.as_bytes()).into())
}

/// RFC 4648 base32 without padding.
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The address an authenticator app reads from the QR code.
pub fn uri(secret_base32: &str, username: &str) -> String {
    format!(
        "otpauth://totp/Shelfphonic:{}?secret={secret_base32}&issuer=Shelfphonic\
         &algorithm=SHA1&digits={DIGITS}&period={STEP_SECS}",
        percent_encode(username)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_rfc_6238_test_values() {
        let secret = b"12345678901234567890";
        // The RFC lists eight digits; these are their last six.
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code_at(secret, time / STEP_SECS), code, "at {time}");
        }
    }

    #[test]
    fn accepts_one_step_of_drift_and_never_the_same_step_twice() {
        let secret = b"12345678901234567890";
        let now = 1_111_111_111;
        let step = now / STEP_SECS;
        for offset in -1..=1 {
            let code = code_at(secret, step + offset);
            assert_eq!(matching_step(secret, &code, now, 0), Some(step + offset));
            assert_eq!(matching_step(secret, &code, now, step + offset), None);
        }
        for offset in [-2, 2] {
            assert_eq!(matching_step(secret, &code_at(secret, step + offset), now, 0), None);
        }
        assert_eq!(matching_step(secret, "", now, 0), None);
    }

    #[test]
    fn encodes_base32_and_the_address() {
        for (plain, encoded) in
            [("", ""), ("f", "MY"), ("fo", "MZXQ"), ("foo", "MZXW6"), ("foobar", "MZXW6YTBOI")]
        {
            assert_eq!(base32(plain.as_bytes()), encoded);
        }
        assert_eq!(
            uri("MZXW6", "Ann Lee:é"),
            "otpauth://totp/Shelfphonic:Ann%20Lee%3A%C3%A9?secret=MZXW6&issuer=Shelfphonic\
             &algorithm=SHA1&digits=6&period=30"
        );
    }
}
