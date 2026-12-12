//! Lisans belirtecinin imzası, süre sınırları ve saat koruması testleri.

use ed25519_dalek::Signer;
use naso_license::{
    LicenseClaims, LicenseState, LicenseTokenError, SigningKey, evaluate, sign_license,
    verify_license,
};

fn server() -> SigningKey {
    SigningKey::from_hex(&"09".repeat(32)).unwrap()
}

fn claims() -> LicenseClaims {
    LicenseClaims {
        schema_version: 1,
        license_id: "synthetic-license-1".into(),
        install_public_key: SigningKey::from_hex(&"08".repeat(32))
            .unwrap()
            .public_key_hex(),
        clinic_name: "Sentetik Klinik".into(),
        seats: 2,
        issued_at: 1_000_000,
        expires_at: 2_000_000,
        offline_until: 1_500_000,
    }
}

fn encoded(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bits: Vec<_> = bytes
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |bit| (byte >> bit) & 1))
        .collect();
    bits.chunks(6)
        .map(|chunk| {
            let value = chunk.iter().fold(0_u8, |value, bit| value * 2 + bit);
            char::from(ALPHABET[usize::from(value << (6 - chunk.len()))])
        })
        .collect()
}

fn raw_token(payload: &[u8], domain: &[u8]) -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let mut message = domain.to_vec();
    message.extend_from_slice(payload);
    format!(
        "{}.{}",
        encoded(payload),
        encoded(&key.sign(&message).to_bytes())
    )
}

#[test]
fn signed_claims_round_trip_and_token_is_redacted() {
    let server = server();
    let claims = claims();
    let token = sign_license(&claims, &server).unwrap();
    assert_eq!(
        verify_license(token.expose(), &server.public_key_hex()).unwrap(),
        claims
    );
    assert_eq!(token.expose().split('.').count(), 2);
    assert!(!token.expose().contains('='));
    assert!(!format!("{token:?}").contains(token.expose()));
    assert!(!format!("{token}").contains(token.expose()));
    assert_eq!(
        evaluate(
            Some(token.expose()),
            &server.public_key_hex(),
            &claims.install_public_key,
            1_100_000,
            1_050_000
        ),
        naso_license::Evaluation {
            state: LicenseState::Valid(claims),
            high_water: 1_100_000
        }
    );
}

#[test]
fn verification_uses_exact_payload_bytes_and_domain() {
    let claims = claims();
    let payload = serde_json::to_vec_pretty(&claims).unwrap();
    let token = raw_token(&payload, b"nasoframe/license/v1\0");
    assert_eq!(
        verify_license(&token, &server().public_key_hex()).unwrap(),
        claims
    );
    assert!(verify_license(&raw_token(&payload, b""), &server().public_key_hex()).is_err());
    assert!(
        verify_license(
            &raw_token(&payload, b"nasoframe/model-manifest/v1\0"),
            &server().public_key_hex()
        )
        .is_err()
    );
    let (encoded_payload, signature) = token.split_once('.').unwrap();
    let compact = serde_json::to_vec(&claims).unwrap();
    assert_ne!(encoded_payload, encoded(&compact));
    assert!(
        verify_license(
            &format!("{}.{}", encoded(&compact), signature),
            &server().public_key_hex()
        )
        .is_err()
    );
}

#[test]
fn tampering_wrong_server_and_malformed_tokens_do_not_advance_time() {
    let claims = claims();
    let token = sign_license(&claims, &server()).unwrap();
    let (payload, signature) = token.expose().split_once('.').unwrap();
    let mut modified = claims.clone();
    modified.seats += 1;
    let modified = format!(
        "{}.{}",
        encoded(&serde_json::to_vec(&modified).unwrap()),
        signature
    );
    let wrong = SigningKey::from_hex(&"07".repeat(32)).unwrap();
    assert!(verify_license(token.expose(), &wrong.public_key_hex()).is_err());
    let changed_signature = format!("{payload}.{}", encoded(&[0; 64]));
    for bad in [
        "",
        "abc",
        "..",
        "e30.A",
        "e30=.AA",
        "e30.AA=",
        &modified,
        &changed_signature,
    ] {
        let result = evaluate(
            Some(bad),
            &server().public_key_hex(),
            &claims.install_public_key,
            i64::MAX,
            123,
        );
        assert_eq!(result.state, LicenseState::Invalid, "{bad}");
        assert_eq!(result.high_water, 123);
    }
    let missing = evaluate(None, "", "", i64::MAX, 123);
    assert_eq!(missing.state, LicenseState::Missing);
    assert_eq!(missing.high_water, 123);
}

#[test]
fn installation_and_deadline_boundaries_are_enforced() {
    let claims = claims();
    let token = sign_license(&claims, &server()).unwrap();
    let evaluate_at = |now| {
        evaluate(
            Some(token.expose()),
            &server().public_key_hex(),
            &claims.install_public_key,
            now,
            claims.issued_at,
        )
        .state
    };
    assert!(matches!(evaluate_at(1_499_999), LicenseState::Valid(_)));
    assert_eq!(evaluate_at(1_500_000), LicenseState::OfflineTooLong);
    assert_eq!(evaluate_at(1_999_999), LicenseState::OfflineTooLong);
    assert_eq!(evaluate_at(2_000_000), LicenseState::Expired);
    let other = SigningKey::from_hex(&"07".repeat(32)).unwrap();
    assert_eq!(
        evaluate(
            Some(token.expose()),
            &server().public_key_hex(),
            &other.public_key_hex(),
            1_100_000,
            0,
        )
        .state,
        LicenseState::WrongInstall
    );
    let mut earlier_expiration = claims.clone();
    earlier_expiration.expires_at = 1_200_000;
    let token = sign_license(&earlier_expiration, &server()).unwrap();
    assert_eq!(
        evaluate(
            Some(token.expose()),
            &server().public_key_hex(),
            &claims.install_public_key,
            1_200_000,
            0,
        )
        .state,
        LicenseState::Expired
    );
}

#[test]
fn rollback_threshold_high_water_and_integer_extremes() {
    let claims = claims();
    let token = sign_license(&claims, &server()).unwrap();
    let evaluate_at = |now, high_water| {
        evaluate(
            Some(token.expose()),
            &server().public_key_hex(),
            &claims.install_public_key,
            now,
            high_water,
        )
    };
    assert!(matches!(
        evaluate_at(1_000_000, 1_086_400).state,
        LicenseState::Valid(_)
    ));
    let rolled_back = evaluate_at(1_000_000, 1_086_401);
    assert_eq!(rolled_back.state, LicenseState::ClockRolledBack);
    assert_eq!(rolled_back.high_water, 1_086_401);
    assert_eq!(
        evaluate_at(i64::MIN, i64::MAX).state,
        LicenseState::ClockRolledBack
    );
    assert_eq!(evaluate_at(i64::MAX, i64::MIN).state, LicenseState::Expired);
    let future_issued = evaluate_at(900_000, 0);
    assert_eq!(future_issued.high_water, claims.issued_at);
    assert_eq!(future_issued.state, LicenseState::ClockRolledBack);
}

#[test]
fn invalid_signed_claims_and_unknown_versions_are_rejected() {
    let original = claims();
    let mut invalid = Vec::new();
    let mut claim = original.clone();
    claim.schema_version = 2;
    invalid.push(claim);
    let mut claim = original.clone();
    claim.seats = 0;
    invalid.push(claim);
    let mut claim = original.clone();
    claim.license_id.clear();
    invalid.push(claim);
    let mut claim = original.clone();
    claim.install_public_key = "bad".into();
    invalid.push(claim);
    let mut claim = original.clone();
    claim.expires_at = claim.issued_at;
    invalid.push(claim);
    let mut claim = original;
    claim.offline_until = claim.issued_at;
    invalid.push(claim);
    for claim in invalid {
        assert!(sign_license(&claim, &server()).is_err());
        let token = raw_token(
            &serde_json::to_vec(&claim).unwrap(),
            b"nasoframe/license/v1\0",
        );
        assert!(verify_license(&token, &server().public_key_hex()).is_err());
        let result = evaluate(
            Some(&token),
            &server().public_key_hex(),
            &claim.install_public_key,
            i64::MAX,
            100,
        );
        assert_eq!(result.state, LicenseState::Invalid);
        assert_eq!(result.high_water, 100);
    }
    let mut oversized = claims();
    oversized.clinic_name = "x".repeat(64 * 1024);
    assert!(matches!(
        sign_license(&oversized, &server()),
        Err(LicenseTokenError::InvalidFormat)
    ));
    let oversized_token = raw_token(
        &serde_json::to_vec(&oversized).unwrap(),
        b"nasoframe/license/v1\0",
    );
    assert_eq!(
        verify_license(&oversized_token, &server().public_key_hex()),
        Err(LicenseTokenError::InvalidFormat)
    );
}
