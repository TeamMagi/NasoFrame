use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::{AuthError, Secret, TotpSetup};

pub(crate) fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

pub(crate) fn random_text(bytes: usize) -> Result<Secret, AuthError> {
    let mut value = zeroize::Zeroizing::new(vec![0; bytes]);
    getrandom::fill(&mut value).map_err(|_| AuthError::Crypto)?;
    Ok(Secret::new(data_encoding::HEXLOWER.encode(&value)))
}

pub(crate) fn code(secret: &[u8], step: u64, digits: u32) -> Result<String, AuthError> {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).map_err(|_| AuthError::Crypto)?;
    mac.update(&step.to_be_bytes());
    let bytes = mac.finalize().into_bytes();
    let offset = usize::from(bytes[19] & 0x0f);
    let value = u32::from_be_bytes([
        bytes[offset] & 0x7f,
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) % 10u32.pow(digits);
    Ok(format!("{value:0width$}", width = digits as usize))
}

pub(crate) fn verify(
    secret: &[u8],
    supplied: &str,
    now: i64,
    last: Option<u64>,
) -> Result<Option<u64>, AuthError> {
    if supplied.len() != 6 || !supplied.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let step = u64::try_from(now).map_err(|_| AuthError::Crypto)? / 30;
    let mut matched = None;
    for candidate in step.saturating_sub(1)..=step.saturating_add(1) {
        let expected = code(secret, candidate, 6)?;
        if constant_eq(expected.as_bytes(), supplied.as_bytes())
            && last.is_none_or(|last| candidate > last)
        {
            matched = Some(candidate);
        }
    }
    Ok(matched)
}

pub(crate) fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

pub(crate) fn recovery_codes() -> Result<(Vec<Secret>, Vec<String>), AuthError> {
    let codes = (0..8)
        .map(|_| random_text(16))
        .collect::<Result<Vec<_>, _>>()?;
    let hashes = codes.iter().map(|c| recovery_hash(c.expose())).collect();
    Ok((codes, hashes))
}

pub(crate) fn recovery_hash(code: &str) -> String {
    data_encoding::HEXLOWER.encode(&digest(code))
}

pub(crate) fn setup(secret: &[u8], username: &str) -> TotpSetup {
    let encoded = data_encoding::BASE32_NOPAD.encode(secret);
    let uri = format!(
        "otpauth://totp/NasoFrame:{}?secret={encoded}&issuer=NasoFrame&algorithm=SHA1&digits=6&period=30",
        percent_encode(username)
    );
    TotpSetup {
        secret: Secret::new(encoded),
        uri: Secret::new(uri),
    }
}

fn percent_encode(value: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 ek B'deki SHA-1 sırrı.
    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn matches_rfc_6238_sha1_vectors() {
        for (time, expected) in [
            (59_u64, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ] {
            assert_eq!(code(SECRET, time / 30, 8).unwrap(), expected);
        }
    }

    #[test]
    fn accepts_one_step_of_skew_and_only_newer_steps() {
        // t = 59 (adım 1) için altı haneli kod.
        let step_one = "287082";
        for now in [29, 59, 89] {
            assert_eq!(verify(SECRET, step_one, now, None).unwrap(), Some(1));
        }
        assert_eq!(verify(SECRET, step_one, 90, None).unwrap(), None);
        assert_eq!(verify(SECRET, step_one, 59, Some(0)).unwrap(), Some(1));
        assert_eq!(verify(SECRET, step_one, 59, Some(1)).unwrap(), None);
        assert_eq!(verify(SECRET, step_one, 59, Some(2)).unwrap(), None);
        for invalid in ["", "28708", "2870822", "28708a", " 287082"] {
            assert_eq!(verify(SECRET, invalid, 59, None).unwrap(), None);
        }
        assert!(verify(SECRET, step_one, -1, None).is_err());
    }

    #[test]
    fn otpauth_uri_escapes_the_account_name() {
        let setup = setup(SECRET, "ayşe y:1");
        assert_eq!(setup.secret.expose(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert!(
            setup
                .uri
                .expose()
                .starts_with("otpauth://totp/NasoFrame:ay%C5%9Fe%20y%3A1?secret=GEZ")
        );
    }
}
