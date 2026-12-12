//! İmza alan ayrımı, katı kodlama ve anahtar dosyası güvenliği testleri.

use naso_license::{
    SigningKey, TrustedKeys, generate_key_file, sign_manifest, sign_package, verify_manifest,
};

#[test]
fn signatures_are_exact_and_support_key_rotation() {
    let key = SigningKey::from_hex(&"01".repeat(32)).unwrap();
    let other = SigningKey::from_hex(&"02".repeat(32)).unwrap();
    let keys = TrustedKeys::from_hex(&[&other.public_key_hex(), &key.public_key_hex()]).unwrap();
    let manifest = b"{\"test\": true}\n";
    let sig = sign_manifest(manifest, &key);
    assert_eq!(sig.len(), 128);
    assert!(verify_manifest(manifest, sig.as_bytes(), &keys).is_ok());
    assert!(verify_manifest(manifest, format!("{sig}\n").as_bytes(), &keys).is_ok());
    assert!(verify_manifest(manifest, format!("{sig}\n\n").as_bytes(), &keys).is_err());
    assert!(verify_manifest(manifest, sig.to_uppercase().as_bytes(), &keys).is_err());
    assert!(verify_manifest(b"{\"test\":true}\n", sig.as_bytes(), &keys).is_err());
    let wrong = TrustedKeys::from_hex(&[&other.public_key_hex()]).unwrap();
    assert!(verify_manifest(manifest, sig.as_bytes(), &wrong).is_err());
    assert!(!format!("{key:?}").contains(&*key.to_hex()));
    assert_eq!(
        *key.to_hex(),
        *SigningKey::from_hex(&key.to_hex()).unwrap().to_hex()
    );
    assert!(TrustedKeys::from_hex(&[]).is_err());
    assert!(SigningKey::from_hex(&"GG".repeat(32)).is_err());
}

#[test]
fn file_helpers_protect_key_and_renew_signature() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("private");
    let public = generate_key_file(&key_file).unwrap();
    assert!(generate_key_file(&key_file).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let manifest = b"tam manifest baytlari\n";
    std::fs::write(dir.path().join("manifest.json"), manifest).unwrap();
    sign_package(dir.path(), &key_file).unwrap();
    let keys = TrustedKeys::from_hex(&[&public]).unwrap();
    let sig = std::fs::read(dir.path().join("manifest.sig")).unwrap();
    verify_manifest(manifest, &sig, &keys).unwrap();

    // Manifest değişince yeniden imzalama eski imzanın yerine geçer.
    let changed = b"degisen manifest";
    std::fs::write(dir.path().join("manifest.json"), changed).unwrap();
    sign_package(dir.path(), &key_file).unwrap();
    let renewed = std::fs::read(dir.path().join("manifest.sig")).unwrap();
    assert_ne!(sig, renewed);
    verify_manifest(changed, &renewed, &keys).unwrap();

    // İmza dosyasının yerindeki sembolik bağın hedefine yazılmaz.
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("dokunma");
        std::fs::write(&target, b"korunan").unwrap();
        let signature = dir.path().join("manifest.sig");
        std::fs::remove_file(&signature).unwrap();
        std::os::unix::fs::symlink(&target, &signature).unwrap();
        sign_package(dir.path(), &key_file).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"korunan");
        let kind = std::fs::symlink_metadata(&signature).unwrap().file_type();
        assert!(kind.is_file());
    }
}

#[test]
fn signature_cannot_be_used_without_domain_separation() {
    use ed25519_dalek::Signer;
    let secret = [7; 32];
    let raw_key = ed25519_dalek::SigningKey::from_bytes(&secret);
    let key = SigningKey::from_hex(&"07".repeat(32)).unwrap();
    let trusted = TrustedKeys::from_hex(&[&key.public_key_hex()]).unwrap();
    let raw = raw_key.sign(b"{}").to_bytes();
    let encoded: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
    assert!(verify_manifest(b"{}", encoded.as_bytes(), &trusted).is_err());
}
