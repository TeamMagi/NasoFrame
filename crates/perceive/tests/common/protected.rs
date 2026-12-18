//! Korumalı paket yükleyicisinin yalnız sentetik, ORT gerektirmeyen kabul testleri.

use std::{
    fs,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use super::{Error, ModelKeyAccess, ModelPackage};
use naso_contracts::{ModelManifest, PackageIdentity};
use naso_license::{
    ActivateRequest, LicenseClaims, LicenseManager, LicenseStorage, LicenseTransport,
    ModelKeyGrant, ModelKeyLease, ModelKeysPayload, ModelKeysRequest, SigningKey,
    TransportResponse, TrustedKeys, generate_content_key, generate_key_id, seal_model,
    seal_model_keys_response, sign_license, sign_manifest,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use zeroize::Zeroizing;

pub(crate) fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(char::from(DIGITS[usize::from(byte >> 4)]));
        result.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    result
}

pub(crate) fn checksum(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn signer() -> SigningKey {
    SigningKey::from_hex(&"31".repeat(32)).unwrap()
}

#[derive(Default)]
struct Storage(Mutex<Option<Zeroizing<Vec<u8>>>>);

impl LicenseStorage for Storage {
    type Error = ();
    fn load(&self) -> Result<Option<Vec<u8>>, ()> {
        Ok(self.0.lock().unwrap().as_ref().map(|bytes| bytes.to_vec()))
    }
    fn save(&self, bytes: &[u8]) -> Result<(), ()> {
        *self.0.lock().unwrap() = Some(Zeroizing::new(bytes.to_vec()));
        Ok(())
    }
    fn delete(&self) -> Result<(), ()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

struct Transport {
    key: Zeroizing<[u8; 32]>,
}

impl LicenseTransport for Transport {
    type Error = ();
    fn post(&mut self, path: &str, bytes: &[u8]) -> Result<TransportResponse, ()> {
        let body = match path {
            "/v1/activate" => {
                let request: ActivateRequest = serde_json::from_slice(bytes).unwrap();
                request.verify(request.timestamp).unwrap();
                let claims = LicenseClaims {
                    schema_version: 1,
                    license_id: "sentetik-lisans".into(),
                    install_public_key: request.install_public_key,
                    clinic_name: "Sentetik Klinik".into(),
                    seats: 1,
                    issued_at: request.timestamp,
                    expires_at: request.timestamp + 3600,
                    offline_until: request.timestamp + 3600,
                };
                let token = sign_license(&claims, &signer()).unwrap();
                serde_json::to_vec(&json!({"token": token.expose()})).unwrap()
            }
            "/v1/model-keys" => {
                let request: ModelKeysRequest = serde_json::from_slice(bytes).unwrap();
                request.verify(request.timestamp).unwrap();
                let payload = ModelKeysPayload {
                    schema_version: 1,
                    license_id: request.license_id,
                    install_public_key: request.install_public_key,
                    request_nonce: request.request_nonce,
                    token_sha256: request.token_sha256,
                    issued_at: request.timestamp,
                    not_after: request.timestamp + 1800,
                    keys: request
                        .packages
                        .into_iter()
                        .map(|identity| ModelKeyGrant {
                            identity,
                            key: hex(self.key.as_ref()),
                        })
                        .collect(),
                };
                serde_json::to_vec(&seal_model_keys_response(&payload, &signer()).unwrap()).unwrap()
            }
            _ => panic!("Beklenmeyen sentetik taşıma yolu"),
        };
        Ok(TransportResponse {
            status: 200,
            body: Zeroizing::new(body),
        })
    }
}

// Lease yalnız gerçek yönetici üzerinden alınır; iç kurucuya erişilmez.
pub(crate) struct Access(Mutex<Option<ModelKeyLease>>);

impl ModelKeyAccess for Access {
    fn acquire(&self, id: &PackageIdentity) -> Result<ModelKeyLease, Error> {
        let lease = self.0.lock().unwrap().take().ok_or(Error::KeyUnavailable)?;
        if lease.identity() != id {
            return Err(Error::Decryption);
        }
        Ok(lease)
    }
}

pub(crate) struct Missing;

impl ModelKeyAccess for Missing {
    fn acquire(&self, _: &PackageIdentity) -> Result<ModelKeyLease, Error> {
        Err(Error::KeyUnavailable)
    }
}

pub(crate) struct Fixture {
    directory: TempDir,
    pub(crate) keys: TrustedKeys,
    pub(crate) manifest: ModelManifest,
    key_id: String,
    pub(crate) content_key: Zeroizing<[u8; 32]>,
}

impl Fixture {
    pub(crate) fn new(plain: &[u8], encrypted: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let keys = TrustedKeys::from_hex(&[&signer().public_key_hex()]).unwrap();
        let key_id = generate_key_id().unwrap();
        let content_key = generate_content_key().unwrap();
        let id = PackageIdentity {
            name: "sentetik".into(),
            version: "1.0".into(),
            key_id: key_id.clone(),
            cipher_sha256: None,
        };
        let mut bytes = Vec::new();
        if encrypted {
            seal_model(plain, plain.len() as u64, &mut bytes, &id, &content_key).unwrap();
        } else {
            bytes.extend_from_slice(plain);
        }
        let manifest = serde_json::from_value(json!({
            "schema_version": 1, "name": "sentetik", "version": "1.0",
            "file": {"path": "model.onnx", "sha256": checksum(&bytes), "size_bytes": bytes.len()},
            "inputs": [{"name": "x", "dtype": "f32", "shape": [null, 2]}],
            "outputs": [{"name": "y", "dtype": "f32", "shape": [null, 2]}],
            "preprocess": {"width": 2, "height": 2, "color": "rgb", "layout": "nchw", "pixel_scale": 1.0,
                "mean": [0.0, 0.0, 0.0], "std": [1.0, 1.0, 1.0]},
            "license": {"code": "MIT", "weights": "CC0", "training_data": "sentetik", "attribution": null},
            "encrypted": encrypted
        })).unwrap();
        fs::write(directory.path().join("model.onnx"), &bytes).unwrap();
        let fixture = Self {
            directory,
            keys,
            manifest,
            key_id,
            content_key,
        };
        fixture.write_manifest();
        fixture
    }

    pub(crate) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(crate) fn write_manifest(&self) {
        let bytes = serde_json::to_vec(&self.manifest).unwrap();
        fs::write(self.path().join("manifest.json"), &bytes).unwrap();
        fs::write(
            self.path().join("manifest.sig"),
            sign_manifest(&bytes, &signer()),
        )
        .unwrap();
    }

    pub(crate) fn identity(&self) -> PackageIdentity {
        PackageIdentity {
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            key_id: self.key_id.clone(),
            cipher_sha256: Some(self.manifest.file.sha256.clone()),
        }
    }

    pub(crate) fn access(&self, timestamp: i64) -> Access {
        let transport = Transport {
            key: self.content_key.clone(),
        };
        let mut manager = LicenseManager::new(
            Storage::default(),
            transport,
            Some(&signer().public_key_hex()),
            "0.1.0",
        )
        .unwrap();
        manager
            .activate("NF-00000-11111-ABCDE-ZYXWV".parse().unwrap(), timestamp)
            .unwrap();
        let id = self.identity();
        manager
            .refresh_model_keys(std::slice::from_ref(&id), timestamp)
            .unwrap();
        Access(Mutex::new(Some(manager.model_key(&id, timestamp).unwrap())))
    }

    pub(crate) fn load(&self, access: &dyn ModelKeyAccess) -> Result<ModelPackage, Error> {
        ModelPackage::load_protected(self.path(), &self.keys, access)
    }
}

// Mevcut paket testindeki küçük protobuf yazıcısı; yalnız sentetik Add grafı.
pub(crate) fn varint(mut value: u64) -> Vec<u8> {
    let mut result = Vec::new();
    while value >= 128 {
        result.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    result.push(value as u8);
    result
}
pub(crate) fn integer(field: u64, value: u64) -> Vec<u8> {
    [varint(field << 3), varint(value)].concat()
}
pub(crate) fn message(field: u64, value: &[u8]) -> Vec<u8> {
    [
        varint((field << 3) | 2),
        varint(value.len() as u64),
        value.to_vec(),
    ]
    .concat()
}
pub(crate) fn value_info(name: &str) -> Vec<u8> {
    let dimensions = [
        message(1, &message(2, b"batch")),
        message(1, &integer(1, 2)),
    ]
    .concat();
    let tensor_type = [integer(1, 1), message(2, &dimensions)].concat();
    [
        message(1, name.as_bytes()),
        message(2, &message(1, &tensor_type)),
    ]
    .concat()
}
pub(crate) fn model() -> Vec<u8> {
    let node = [
        message(1, b"x"),
        message(1, b"x"),
        message(2, b"y"),
        message(4, b"Add"),
    ]
    .concat();
    let graph = [
        message(1, &node),
        message(2, b"sentetik"),
        message(11, &value_info("x")),
        message(12, &value_info("y")),
    ]
    .concat();
    [
        integer(1, 8),
        message(7, &graph),
        message(8, &integer(2, 17)),
    ]
    .concat()
}
