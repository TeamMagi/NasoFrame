use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};

use crate::AuthError;

// ADR 0016: Argon2id, 19 MiB, 2 tur, 1 şerit.
const MEMORY_KIB: u32 = 19_456;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;

// Düşük maliyet yalnız bu crate'in birim testleri için derlenir.
#[cfg(not(test))]
const ACTIVE_MEMORY_KIB: u32 = MEMORY_KIB;
#[cfg(test)]
const ACTIVE_MEMORY_KIB: u32 = 32;

fn engine(memory_kib: u32) -> Result<Argon2<'static>, AuthError> {
    let params = Params::new(memory_kib, ITERATIONS, LANES, None).map_err(|_| AuthError::Crypto)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

pub(crate) fn validate(password: &str) -> Result<(), AuthError> {
    if password.chars().count() < 10 || password.len() > 1024 {
        return Err(AuthError::InvalidInput);
    }
    Ok(())
}

pub(crate) fn hash(password: &str) -> Result<String, AuthError> {
    hash_with(&engine(ACTIVE_MEMORY_KIB)?, password)
}

fn hash_with(engine: &Argon2<'_>, password: &str) -> Result<String, AuthError> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| AuthError::Crypto)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| AuthError::Crypto)?;
    engine
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| AuthError::Crypto)
}

pub(crate) fn verify(password: &str, hash: &str) -> Result<bool, AuthError> {
    let parsed = PasswordHash::new(hash).map_err(|_| AuthError::Crypto)?;
    // Doğrulama maliyeti özetin içindeki parametrelerden gelir.
    Ok(engine(ACTIVE_MEMORY_KIB)?
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_parameters_match_adr() {
        let hash = hash_with(&engine(MEMORY_KIB).unwrap(), "sentetik-parola").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify("sentetik-parola", &hash).unwrap());
        assert!(!verify("sentetik-parol4", &hash).unwrap());
    }

    #[test]
    fn hashes_are_salted_and_length_is_limited() {
        assert_ne!(
            hash("sentetik-parola").unwrap(),
            hash("sentetik-parola").unwrap()
        );
        assert!(validate("ğğğğğğğğğğ").is_ok());
        assert!(validate("ğğğğğğğğğ").is_err());
        assert!(validate(&"a".repeat(1024)).is_ok());
        assert!(validate(&"a".repeat(1025)).is_err());
    }
}
