//! Lisans sırrı, kurulum kimliği ve istek imzalarının sentetik testleri.

use naso_license::{
    ActivateRequest, ActivationError, DeactivateRequest, InstallKey, LicenseKey, RefreshRequest,
};
use zeroize::Zeroizing;

fn install() -> InstallKey {
    InstallKey::from_secret(Zeroizing::new([7; 32]))
}

fn license() -> LicenseKey {
    "NF-00000-11111-ABCDE-ZYXWV".parse().unwrap()
}

#[test]
fn license_key_has_canonical_shape_and_tolerant_parsing() {
    let canonical = license();
    let tolerant: LicenseKey = "nf-ooooo-illli-abcde-zyxwv".parse().unwrap();
    assert_eq!(canonical, tolerant);
    assert_eq!(canonical.sha256_digest(), tolerant.sha256_digest());
    assert_eq!(&*canonical.expose(), "NF-00000-11111-ABCDE-ZYXWV");
    assert_ne!(
        canonical.sha256_digest(),
        LicenseKey::generate().unwrap().sha256_digest()
    );

    for _ in 0..32 {
        let generated = LicenseKey::generate().unwrap();
        let encoded = generated.expose();
        assert_eq!(encoded.len(), 26);
        assert_eq!(encoded.parse::<LicenseKey>().unwrap(), generated);
    }
    for malformed in [
        "NF-00000-11111-ABCDE-ZYXWU",
        "NF-00000-11111-ABCDE-ZYXW!",
        "NF0000011111ABCDEZYXWV",
        "NF_00000-11111-ABCDE-ZYXWV",
        "NF-00000_11111-ABCDE-ZYXWV",
        "NF-00000-11111-ABCDE-ZYXW",
        "NF-00000-11111-ABCDE-ZYXWVV",
        " NF-00000-11111-ABCDE-ZYXWV",
        "NF-00000-11111-ABCDE-ZYXWV\n",
        "NF-00000-11111-ABCDE-ZYXWé",
    ] {
        assert!(malformed.parse::<LicenseKey>().is_err());
    }
}

#[test]
fn secrets_are_redacted_and_explicitly_exported() {
    let key = license();
    assert!(!format!("{key:?}").contains(&*key.expose()));
    assert!(!format!("{key}").contains(&*key.expose()));
    let encoded = serde_json::to_string(&key).unwrap();
    assert!(encoded.contains(&*key.expose()));
    assert_eq!(serde_json::from_str::<LicenseKey>(&encoded).unwrap(), key);
    let invalid_error = serde_json::from_str::<LicenseKey>("\"private-invalid-value\"")
        .unwrap_err()
        .to_string();
    assert!(!invalid_error.contains("private-invalid-value"));

    let installation = install();
    assert_eq!(*installation.to_secret(), [7; 32]);
    assert_eq!(installation.public_key_hex().len(), 64);
    assert_eq!(
        InstallKey::from_secret(installation.to_secret()).public_key_hex(),
        installation.public_key_hex()
    );
    assert_eq!(format!("{installation:?}"), "InstallKey([gizli])");
    assert_ne!(
        InstallKey::generate().unwrap().public_key_hex(),
        installation.public_key_hex()
    );
    let request = ActivateRequest::new(key, "1.2.3", 1_000, &installation);
    assert!(!format!("{request:?}").contains(&*request.license_key.expose()));
}

#[test]
fn activation_round_trip_and_each_field_are_authenticated() {
    let key = install();
    let request = ActivateRequest::new(license(), "1.2.3", 1_000, &key);
    request.verify(1_000).unwrap();
    let json = serde_json::to_string(&request).unwrap();
    serde_json::from_str::<ActivateRequest>(&json)
        .unwrap()
        .verify(1_000)
        .unwrap();

    let mut changed = request.clone();
    changed.app_version.push('x');
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = request.clone();
    changed.license_key = "NF-10000-11111-ABCDE-ZYXWV".parse().unwrap();
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = request.clone();
    changed.timestamp += 1;
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = request.clone();
    changed.install_public_key = InstallKey::from_secret(Zeroizing::new([8; 32])).public_key_hex();
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = request.clone();
    changed.schema_version += 1;
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::UnsupportedVersion)
    );
    let mut changed = request.clone();
    changed.signature = "00".repeat(64);
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = request;
    changed.install_public_key = "bad".into();
    assert_eq!(changed.verify(1_000), Err(ActivationError::InvalidKey));
}

#[test]
fn request_types_cannot_reuse_each_others_signatures() {
    let key = install();
    let refresh = RefreshRequest::new("license-1", 1_000, &key);
    let deactivate = DeactivateRequest::new("license-1", 1_000, &key);
    refresh.verify(1_000).unwrap();
    deactivate.verify(1_000).unwrap();
    serde_json::from_str::<RefreshRequest>(&serde_json::to_string(&refresh).unwrap())
        .unwrap()
        .verify(1_000)
        .unwrap();
    serde_json::from_str::<DeactivateRequest>(&serde_json::to_string(&deactivate).unwrap())
        .unwrap()
        .verify(1_000)
        .unwrap();

    let mut wrong_type = deactivate.clone();
    wrong_type.signature = refresh.signature.clone();
    assert_eq!(
        wrong_type.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = refresh.clone();
    changed.license_id.push('x');
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
    let mut changed = deactivate;
    changed.timestamp += 1;
    assert_eq!(
        changed.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
}

#[test]
fn timestamp_window_includes_boundaries_and_handles_extreme_values() {
    let key = install();
    let activate = ActivateRequest::new(license(), "1", 1_000, &key);
    let refresh = RefreshRequest::new("license-1", 1_000, &key);
    let deactivate = DeactivateRequest::new("license-1", 1_000, &key);
    for now in [400, 1_000, 1_600] {
        activate.verify(now).unwrap();
        refresh.verify(now).unwrap();
        deactivate.verify(now).unwrap();
    }
    for now in [399, 1_601, i64::MIN, i64::MAX] {
        assert_eq!(
            activate.verify(now),
            Err(ActivationError::TimestampOutOfRange)
        );
        assert_eq!(
            refresh.verify(now),
            Err(ActivationError::TimestampOutOfRange)
        );
        assert_eq!(
            deactivate.verify(now),
            Err(ActivationError::TimestampOutOfRange)
        );
    }
    RefreshRequest::new("license-1", i64::MAX, &key)
        .verify(i64::MAX)
        .unwrap();
    DeactivateRequest::new("license-1", i64::MIN, &key)
        .verify(i64::MIN)
        .unwrap();
}

#[test]
fn request_encoding_matches_documented_length_prefixes() {
    use ed25519_dalek::Signer;

    fn field(message: &mut Vec<u8>, value: &[u8]) {
        message.extend_from_slice(&(value.len() as u64).to_be_bytes());
        message.extend_from_slice(value);
    }

    let key = install();
    let mut request = ActivateRequest::new(license(), "1.2.3", 1_000, &key);
    let mut message = b"nasoframe/activation/v1\0".to_vec();
    field(&mut message, b"activate");
    field(&mut message, &1_u32.to_be_bytes());
    field(&mut message, request.license_key.expose().as_bytes());
    field(&mut message, request.install_public_key.as_bytes());
    field(&mut message, b"1.2.3");
    field(&mut message, &1_000_i64.to_be_bytes());
    let raw = ed25519_dalek::SigningKey::from_bytes(&key.to_secret());
    let signature = raw.sign(&message);
    request.signature = signature
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    request.verify(1_000).unwrap();

    let unsigned_domain_message = &message[b"nasoframe/activation/v1\0".len()..];
    request.signature = raw
        .sign(unsigned_domain_message)
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        request.verify(1_000),
        Err(ActivationError::InvalidSignature)
    );
}
