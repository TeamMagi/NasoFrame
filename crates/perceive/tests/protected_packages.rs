//! Korumalı paket yükleyicisinin yalnız sentetik, ORT gerektirmeyen kabul testleri.

use naso_license::generate_content_key;
use naso_perceive::{
    Error, ModelKeyAccess, ModelPackage, REQUIRE_ENCRYPTED_MODELS, requires_encrypted_models,
};
use std::fs;
use zeroize::Zeroizing;

#[path = "common/protected.rs"]
mod fixtures;
use fixtures::*;

#[test]
fn protected_package_roundtrip_decrypts_in_memory() {
    let plain = Zeroizing::new(model());
    let fixture = Fixture::new(&plain, true);
    let package = fixture.load(&fixture.access(now())).unwrap();
    assert!(package.manifest().encrypted);
    let envelope = fs::read(fixture.path().join("model.onnx")).unwrap();
    assert!(envelope.starts_with(b"NASOMPK1"));
    let lease = fixture.access(now()).acquire(&fixture.identity()).unwrap();
    let decrypted = lease
        .decrypt_model(&envelope, &fixture.identity(), now())
        .unwrap();
    assert_eq!(decrypted.len(), plain.len());
    assert!(decrypted.as_slice() == plain.as_slice());
    let mut files: Vec<_> = fs::read_dir(fixture.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["manifest.json", "manifest.sig", "model.onnx"]);
}

#[test]
fn missing_key_does_not_load() {
    let fixture = Fixture::new(&model(), true);
    assert!(matches!(fixture.load(&Missing), Err(Error::KeyUnavailable)));
}

#[test]
fn expired_license_blocks_load() {
    let fixture = Fixture::new(&model(), true);
    // Yönetici kendi sentetik saatinde geçerli lease verir; yükleyici gerçek saati kullanır.
    let access = fixture.access(now() - 7200);
    assert!(matches!(fixture.load(&access), Err(Error::LicenseDenied)));
}

#[test]
fn wrong_key_or_tampered_ciphertext_rejected() {
    let mut fixture = Fixture::new(&model(), true);
    let path = fixture.path().join("model.onnx");
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(fixture.load(&Missing), Err(Error::Integrity)));
    fixture.manifest.file.sha256 = checksum(&bytes);
    fixture.write_manifest();
    assert!(matches!(
        fixture.load(&fixture.access(now())),
        Err(Error::Decryption)
    ));
    let mut fixture = Fixture::new(&model(), true);
    fixture.content_key = generate_content_key().unwrap();
    assert!(matches!(
        fixture.load(&fixture.access(now())),
        Err(Error::Decryption)
    ));
}

#[test]
fn wrong_identity_rejected() {
    for change_name in [false, true] {
        let mut fixture = Fixture::new(&model(), true);
        if change_name {
            fixture.manifest.name = "baska".into();
        } else {
            fixture.manifest.version = "2.0".into();
        }
        fixture.write_manifest();
        assert!(matches!(
            fixture.load(&fixture.access(now())),
            Err(Error::Decryption)
        ));
    }
}

#[test]
fn external_data_after_decryption_rejected() {
    let external = [integer(14, 1), message(13, &message(1, b"location"))].concat();
    let plain = [integer(1, 8), message(7, &message(5, &external))].concat();
    let fixture = Fixture::new(&plain, true);
    assert!(matches!(
        fixture.load(&fixture.access(now())),
        Err(Error::Incompatible)
    ));
}

#[test]
fn plaintext_build_policy() {
    let expected = match option_env!("NASO_REQUIRE_ENCRYPTED_MODELS") {
        None => !cfg!(debug_assertions),
        Some("1") => true,
        Some("0") => false,
        Some(_) => panic!("NASO_REQUIRE_ENCRYPTED_MODELS yalnız 0 veya 1 olabilir"),
    };
    assert_eq!(REQUIRE_ENCRYPTED_MODELS, expected);
    assert_eq!(requires_encrypted_models(), expected);
    let fixture = Fixture::new(&model(), false);
    let result = fixture.load(&Missing);
    if expected {
        assert!(matches!(result, Err(Error::PlaintextForbidden)));
    } else {
        assert!(result.is_ok());
    }
    assert!(ModelPackage::load(fixture.path(), &fixture.keys).is_ok());
}

#[test]
fn legacy_load_still_rejects_encrypted() {
    let fixture = Fixture::new(&model(), true);
    assert!(matches!(
        ModelPackage::load(fixture.path(), &fixture.keys),
        Err(Error::Incompatible)
    ));
}

#[test]
fn protected_version_checks_path_and_manifest_identity() {
    let fixture = Fixture::new(&model(), true);
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("sentetik").join("1.0");
    fs::create_dir_all(&directory).unwrap();
    for name in ["manifest.json", "manifest.sig", "model.onnx"] {
        fs::copy(fixture.path().join(name), directory.join(name)).unwrap();
    }
    assert!(
        ModelPackage::load_version_protected(
            root.path(),
            "sentetik",
            "1.0",
            &fixture.keys,
            &fixture.access(now())
        )
        .is_ok()
    );
    for name in ["..", "a/b", "a\\b", "CON"] {
        assert!(matches!(
            ModelPackage::load_version_protected(root.path(), name, "1.0", &fixture.keys, &Missing),
            Err(Error::Package)
        ));
    }
    let mismatched = root.path().join("baska").join("1.0");
    fs::create_dir_all(&mismatched).unwrap();
    for name in ["manifest.json", "manifest.sig", "model.onnx"] {
        fs::copy(fixture.path().join(name), mismatched.join(name)).unwrap();
    }
    assert!(matches!(
        ModelPackage::load_version_protected(
            root.path(),
            "baska",
            "1.0",
            &fixture.keys,
            &fixture.access(now())
        ),
        Err(Error::Incompatible)
    ));
}
