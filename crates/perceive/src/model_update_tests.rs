//! Model çiftlerinin atomik kurulum, şifreli önbellek ve geri alma testleri.

use naso_contracts::{MODEL_SCHEMA_VERSION, TensorSpec};
use naso_license::{SigningKey, sign_manifest};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::*;

fn fixture(detector: bool, version: &str, key: &SigningKey) -> DownloadedModel {
    let (name, path) = names(detector);
    let side = if detector { 128 } else { 256 };
    let input = tensor("input", &[1, side, side, 3]);
    let outputs = if detector {
        [
            tensor("regressors", &[1, 896, 16]),
            tensor("classificators", &[1, 896, 1]),
        ]
    } else {
        [
            tensor("Identity", &[1, 1, 1, 1434]),
            tensor("Identity_1", &[1, 1, 1, 1]),
        ]
    };
    let payload = constant_graph(&input, &outputs);
    let sha256: String = Sha256::digest(&payload)
        .into_iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mean = [if detector { 1.0 } else { 0.0 }; 3];
    let manifest = serde_json::to_vec(&json!({
        "schema_version": MODEL_SCHEMA_VERSION,
        "name": name,
        "version": version,
        "file": {"path": path, "size_bytes": payload.len(), "sha256": sha256},
        "inputs": [input],
        "outputs": outputs,
        "preprocess": {"width": side, "height": side, "color": "rgb", "layout": "nhwc",
            "pixel_scale": if detector {2.0 / 255.0} else {1.0 / 255.0},
            "mean": mean, "std": [1.0, 1.0, 1.0]},
        "license": {"code": "MIT", "weights": "CC0", "training_data": "sentetik", "attribution": null},
        "encrypted": false
    })).unwrap();
    let signature = sign_manifest(&manifest, key).into_bytes();
    DownloadedModel {
        manifest,
        signature,
        payload,
    }
}

fn tensor(name: &str, shape: &[u32]) -> TensorSpec {
    TensorSpec {
        name: name.to_owned(),
        dtype: naso_contracts::TensorType::F32,
        shape: shape.iter().copied().map(Some).collect(),
    }
}

// Geçerli küçük bir ONNX grafiğinin çıktıları, kendi içindeki sıfır tensörleridir.
fn constant_graph(input: &TensorSpec, outputs: &[TensorSpec]) -> Vec<u8> {
    let mut graph = bytes(2, b"synthetic_model_update");
    graph.extend(bytes(11, &value_info(input)));
    for output in outputs {
        let mut initializer = Vec::new();
        let mut count = 1;
        for dimension in output.shape.iter().flatten() {
            initializer.extend(integer(1, u64::from(*dimension)));
            count *= *dimension as usize;
        }
        initializer.extend(integer(2, 1)); // FLOAT
        initializer.extend(bytes(8, output.name.as_bytes()));
        initializer.extend(bytes(9, &vec![0; count * 4]));
        graph.extend(bytes(5, &initializer));
        graph.extend(bytes(12, &value_info(output)));
    }
    [integer(1, 8), bytes(7, &graph), bytes(8, &integer(2, 17))].concat()
}

fn value_info(spec: &TensorSpec) -> Vec<u8> {
    let dimensions = spec
        .shape
        .iter()
        .flatten()
        .flat_map(|dimension| bytes(1, &integer(1, u64::from(*dimension))))
        .collect::<Vec<_>>();
    let tensor_type = [integer(1, 1), bytes(2, &dimensions)].concat();
    [
        bytes(1, spec.name.as_bytes()),
        bytes(2, &bytes(1, &tensor_type)),
    ]
    .concat()
}

fn integer(field: u64, value: u64) -> Vec<u8> {
    [varint(field << 3), varint(value)].concat()
}

fn bytes(field: u64, value: &[u8]) -> Vec<u8> {
    let mut result = varint((field << 3) | 2);
    result.extend(varint(value.len() as u64));
    result.extend_from_slice(value);
    result
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut result = Vec::new();
    while value >= 128 {
        result.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    result.push(value as u8);
    result
}

fn versions(version: &str) -> ModelVersions {
    ModelVersions {
        detector: version.to_owned(),
        landmarker: version.to_owned(),
    }
}

fn install(
    cache: &ModelUpdateCache,
    version: &str,
    key: &SigningKey,
    keys: &TrustedKeys,
) -> Result<bool, Error> {
    cache.install(
        versions(version),
        fixture(true, version, key),
        fixture(false, version, key),
        keys,
    )
}

fn temporary_key() -> (SigningKey, TrustedKeys) {
    let key = SigningKey::generate().unwrap();
    let keys = TrustedKeys::from_hex(&[&key.public_key_hex()]).unwrap();
    (key, keys)
}

#[test]
fn updates_and_rolls_back_a_pair_atomically() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let (key, keys) = temporary_key();
    assert_eq!(cache.active_versions(), Ok(None));
    assert_eq!(install(&cache, "1.0.0", &key, &keys), Ok(true));

    let mut corrupt = fixture(false, "2.0.0", &key);
    corrupt.signature[0] = b'x';
    assert_eq!(
        cache.install(
            versions("2.0.0"),
            fixture(true, "2.0.0", &key),
            corrupt,
            &keys
        ),
        Err(Error::Signature)
    );
    assert_eq!(cache.active_versions(), Ok(Some(versions("1.0.0"))));

    let mut corrupt = fixture(false, "2.0.0", &key);
    corrupt.payload[0] ^= 1;
    assert_eq!(
        cache.install(
            versions("2.0.0"),
            fixture(true, "2.0.0", &key),
            corrupt,
            &keys
        ),
        Err(Error::Integrity)
    );
    assert_eq!(cache.active_versions(), Ok(Some(versions("1.0.0"))));

    assert_eq!(install(&cache, "2.0.0", &key, &keys), Ok(true));
    assert_eq!(cache.active_versions(), Ok(Some(versions("2.0.0"))));
    if std::env::var_os("ORT_DYLIB_PATH").is_some_and(|path| !path.is_empty()) {
        crate::init_runtime_from_env().unwrap();
        assert!(cache.load_active(&keys, Provider::Cpu).unwrap().is_some());
    }
    let reopened = ModelUpdateCache::new(root.path());
    assert_eq!(reopened.rollback(&keys), Ok(true));
    assert_eq!(reopened.active_versions(), Ok(Some(versions("1.0.0"))));
    assert_eq!(install(&reopened, "2.0.0", &key, &keys), Ok(false));
    assert_eq!(reopened.rollback(&keys), Ok(false));
    assert_eq!(install(&reopened, "3.0.0", &key, &keys), Ok(true));
}

#[test]
fn invalid_identity_and_component_downgrade_leave_active_untouched() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let (key, keys) = temporary_key();
    assert_eq!(install(&cache, "1.1.0", &key, &keys), Ok(true));

    let mismatched = cache.install(
        versions("2.0.0"),
        fixture(true, "2.0.0", &key),
        fixture(false, "1.9.0", &key),
        &keys,
    );
    assert_eq!(mismatched, Err(Error::Incompatible));
    let lower = cache.install(
        ModelVersions {
            detector: "2.0.0".into(),
            landmarker: "1.0.0".into(),
        },
        fixture(true, "2.0.0", &key),
        fixture(false, "1.0.0", &key),
        &keys,
    );
    assert_eq!(lower, Err(Error::Incompatible));
    assert_eq!(cache.active_versions(), Ok(Some(versions("1.1.0"))));
}

#[test]
fn rollback_reverifies_the_previous_pair() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let (old_key, old_keys) = temporary_key();
    let (key, keys) = temporary_key();
    assert_eq!(install(&cache, "1.0.0", &old_key, &old_keys), Ok(true));
    assert_eq!(install(&cache, "2.0.0", &key, &keys), Ok(true));

    assert_eq!(cache.rollback(&keys), Err(Error::Signature));
    assert_eq!(cache.active_versions(), Ok(Some(versions("2.0.0"))));
}

use crate::protected_fixture;

struct ProtectedPair {
    models: Vec<protected_fixture::Fixture>,
    timestamp: i64,
}

impl ModelKeyAccess for ProtectedPair {
    fn acquire(
        &self,
        id: &naso_contracts::PackageIdentity,
    ) -> Result<naso_license::ModelKeyLease, Error> {
        let model = self
            .models
            .iter()
            .find(|model| model.identity() == *id)
            .ok_or(Error::KeyUnavailable)?;
        model.access(self.timestamp).acquire(id)
    }
}

fn protected_download(
    detector: bool,
    version: &str,
) -> (DownloadedModel, protected_fixture::Fixture) {
    let key = protected_fixture::signer();
    let download = fixture(detector, version, &key);
    let mut model = protected_fixture::Fixture::new(&protected_fixture::model(), true);
    assert!(model.load(&model.access(protected_fixture::now())).is_ok());
    let mut identity = model.identity();
    identity.name = names(detector).0.into();
    identity.version = version.into();
    identity.cipher_sha256 = None;
    let mut payload = Vec::new();
    naso_license::seal_model(
        download.payload.as_slice(),
        download.payload.len() as u64,
        &mut payload,
        &identity,
        &model.content_key,
    )
    .unwrap();
    model.manifest = serde_json::from_slice(&download.manifest).unwrap();
    model.manifest.encrypted = true;
    model.manifest.file.size_bytes = payload.len() as u64;
    model.manifest.file.sha256 = protected_fixture::checksum(&payload);
    let manifest = serde_json::to_vec(&model.manifest).unwrap();
    let signature = sign_manifest(&manifest, &key).into_bytes();
    (
        DownloadedModel {
            manifest,
            signature,
            payload,
        },
        model,
    )
}

fn protected_install(cache: &ModelUpdateCache, version: &str, timestamp: i64) -> ProtectedPair {
    let (detector, detector_key) = protected_download(true, version);
    let (landmarker, landmarker_key) = protected_download(false, version);
    let access = ProtectedPair {
        models: vec![detector_key, landmarker_key],
        timestamp,
    };
    assert_eq!(
        cache.install_protected(
            versions(version),
            detector,
            landmarker,
            &access.models[0].keys,
            &access
        ),
        Ok(true)
    );
    access
}

fn protected_runtime() -> bool {
    if std::env::var_os("ORT_DYLIB_PATH").is_none_or(|path| path.is_empty()) {
        assert_ne!(
            std::env::var("NASO_REQUIRE_ORT").as_deref(),
            Ok("1"),
            "ORT_DYLIB_PATH zorunlu fakat tanımlı değil"
        );
        eprintln!("ORT_DYLIB_PATH yok; ONNX Runtime testi atlandı");
        return false;
    }
    crate::init_runtime_from_env().expect("Belirtilen ONNX Runtime yüklenemedi");
    true
}

fn pair_count(root: &Path) -> usize {
    fs::read_dir(root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(PAIR_PREFIX))
        .count()
}

#[test]
fn ciphertext_cache_and_rollback_roundtrip() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let first = protected_install(&cache, "1.0.0", protected_fixture::now());
    let second = protected_install(&cache, "1.1.0", protected_fixture::now());
    let keys = &first.models[0].keys;
    for pair in fs::read_dir(root.path())
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(PAIR_PREFIX))
    {
        for detector in [true, false] {
            let (name, file) = names(detector);
            let ciphertext = fs::read(pair.path().join(name).join(file)).unwrap();
            assert!(ciphertext.starts_with(b"NASOMPK1"));
            assert!(
                !ciphertext
                    .windows(b"synthetic_model_update".len())
                    .any(|window| window == b"synthetic_model_update")
            );
        }
    }
    let (detector, _) = protected_download(true, "1.2.0");
    let (landmarker, _) = protected_download(false, "1.2.0");
    assert_eq!(
        cache.install(versions("1.2.0"), detector, landmarker, keys),
        Err(Error::Incompatible)
    );
    assert_eq!(cache.rollback(keys), Err(Error::Incompatible));
    assert!(matches!(
        cache.load_active(keys, Provider::Cpu),
        Err(Error::Incompatible)
    ));
    if protected_runtime() {
        assert!(
            cache
                .load_active_protected(keys, Provider::Cpu, &second)
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(cache.rollback_protected(keys, &first), Ok(true));
    assert_eq!(cache.active_versions(), Ok(Some(versions("1.0.0"))));
    if protected_runtime() {
        assert!(
            cache
                .load_active_protected(keys, Provider::Cpu, &first)
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(pair_count(root.path()), 1);
}

#[test]
fn missing_key_does_not_activate_pair() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let first = protected_install(&cache, "1.0.0", protected_fixture::now());
    let before = fs::read(root.path().join(STATE_FILE)).unwrap();
    // İkinci paketteki hata da ilk paketin çözülmesinden sonra taslağı temizlemeli.
    for first_key_available in [false, true] {
        let (detector, detector_key) = protected_download(true, "1.1.0");
        let (landmarker, _) = protected_download(false, "1.1.0");
        let access = ProtectedPair {
            models: if first_key_available {
                vec![detector_key]
            } else {
                vec![]
            },
            timestamp: protected_fixture::now(),
        };
        assert_eq!(
            cache.install_protected(
                versions("1.1.0"),
                detector,
                landmarker,
                &first.models[0].keys,
                &access
            ),
            Err(Error::KeyUnavailable)
        );
        assert_eq!(cache.active_versions(), Ok(Some(versions("1.0.0"))));
        assert_eq!(fs::read(root.path().join(STATE_FILE)).unwrap(), before);
        assert_eq!(pair_count(root.path()), 1);
    }
}

#[test]
fn expired_license_blocks_load() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let mut first = protected_install(&cache, "1.0.0", protected_fixture::now());
    let before = fs::read(root.path().join(STATE_FILE)).unwrap();
    first.timestamp -= 7200;
    let keys = &first.models[0].keys;
    assert!(matches!(
        cache.load_active_protected(keys, Provider::Cpu, &first),
        Err(Error::LicenseDenied)
    ));
    let (detector, detector_key) = protected_download(true, "1.1.0");
    let (landmarker, landmarker_key) = protected_download(false, "1.1.0");
    let expired = ProtectedPair {
        models: vec![detector_key, landmarker_key],
        timestamp: protected_fixture::now() - 7200,
    };
    assert_eq!(
        cache.install_protected(versions("1.1.0"), detector, landmarker, keys, &expired),
        Err(Error::LicenseDenied)
    );
    assert_eq!(fs::read(root.path().join(STATE_FILE)).unwrap(), before);
    assert_eq!(pair_count(root.path()), 1);
}

#[test]
fn plaintext_pair_forbidden_when_policy_requires() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let (key, keys) = temporary_key();
    let result = cache.install_protected(
        versions("1.0.0"),
        fixture(true, "1.0.0", &key),
        fixture(false, "1.0.0", &key),
        &keys,
        &protected_fixture::Missing,
    );
    if crate::REQUIRE_ENCRYPTED_MODELS {
        assert_eq!(result, Err(Error::PlaintextForbidden));
        assert_eq!(cache.active_versions(), Ok(None));
        assert_eq!(pair_count(root.path()), 0);
    } else {
        assert_eq!(result, Ok(true));
    }
}

#[test]
fn rollback_requires_current_key() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let first = protected_install(&cache, "1.0.0", protected_fixture::now());
    let second = protected_install(&cache, "1.1.0", protected_fixture::now());
    let keys = &first.models[0].keys;
    let before = fs::read(root.path().join(STATE_FILE)).unwrap();
    assert_eq!(
        cache.rollback_protected(keys, &second),
        Err(Error::KeyUnavailable)
    );
    assert_eq!(cache.active_versions(), Ok(Some(versions("1.1.0"))));
    assert_eq!(fs::read(root.path().join(STATE_FILE)).unwrap(), before);
    assert_eq!(pair_count(root.path()), 2);
    assert_eq!(cache.rollback_protected(keys, &first), Ok(true));
}

#[test]
fn decryption_failure_preserves_both_pairs() {
    let root = tempfile::tempdir().unwrap();
    let cache = ModelUpdateCache::new(root.path());
    let first = protected_install(&cache, "1.0.0", protected_fixture::now());
    let _second = protected_install(&cache, "1.1.0", protected_fixture::now());
    let before = fs::read(root.path().join(STATE_FILE)).unwrap();
    let (detector, detector_key) = protected_download(true, "1.2.0");
    let (landmarker, mut landmarker_key) = protected_download(false, "1.2.0");
    landmarker_key.content_key = naso_license::generate_content_key().unwrap();
    let access = ProtectedPair {
        models: vec![detector_key, landmarker_key],
        timestamp: protected_fixture::now(),
    };
    let keys = &first.models[0].keys;
    assert_eq!(
        cache.install_protected(versions("1.2.0"), detector, landmarker, keys, &access),
        Err(Error::Decryption)
    );
    assert_eq!(fs::read(root.path().join(STATE_FILE)).unwrap(), before);
    assert_eq!(pair_count(root.path()), 2);
    assert_eq!(cache.rollback_protected(keys, &first), Ok(true));
}
