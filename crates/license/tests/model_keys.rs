//! Model anahtarı protokolünün sentetik sunucu ve bellek içi depoyla güvenlik testleri.

use std::{cell::RefCell, rc::Rc};

use ed25519_dalek::Signer;
use naso_contracts::PackageIdentity;
use naso_license::{
    ActivateRequest, InstallKey, LicenseClaims, LicenseManager, LicenseState, LicenseStorage,
    LicenseTransport, ManagerError, ModelKeyError, ModelKeyGrant, ModelKeysPayload,
    ModelKeysRequest, RefreshRequest, SigningKey, TransportResponse, TrustedKeys, seal_model,
    sign_license, sign_model_keys, token_sha256, verify_model_keys,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const NOW: i64 = 2_000_000;
const CEK_HEX: &str = "0707070707070707070707070707070707070707070707070707070707070707";

#[derive(Default)]
struct Memory {
    bytes: Option<Vec<u8>>,
    fail_save: bool,
}

#[derive(Clone, Default)]
struct Storage(Rc<RefCell<Memory>>);

impl LicenseStorage for Storage {
    type Error = ();

    fn load(&self) -> Result<Option<Vec<u8>>, ()> {
        Ok(self.0.borrow().bytes.clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), ()> {
        let mut memory = self.0.borrow_mut();
        if memory.fail_save {
            return Err(());
        }
        memory.bytes = Some(bytes.to_vec());
        Ok(())
    }

    fn delete(&self) -> Result<(), ()> {
        self.0.borrow_mut().bytes = None;
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
enum Reply {
    #[default]
    Good,
    Nonce,
    TokenHash,
    License,
    Install,
    Extra,
    Missing,
    Duplicate,
    IdentityDigest,
    TooLong,
    Stale,
    Expired,
    BadSignature,
    LicenseDomain,
    Replay,
    Network,
    Http(u16),
}

struct Server {
    reply: Reply,
    calls: Vec<String>,
    previous: Option<Vec<u8>>,
    expires_after: i64,
    offline_after: i64,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            reply: Reply::Good,
            calls: Vec::new(),
            previous: None,
            expires_after: 1_000,
            offline_after: 800,
        }
    }
}

#[derive(Clone, Default)]
struct Transport(Rc<RefCell<Server>>);

fn signer() -> SigningKey {
    SigningKey::from_hex(&"01".repeat(32)).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|byte| {
            [
                char::from(DIGITS[usize::from(byte >> 4)]),
                char::from(DIGITS[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

fn base64url(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut result = String::new();
    for part in bytes.chunks(3) {
        let a = part[0];
        result.push(char::from(TABLE[usize::from(a >> 2)]));
        let b = part.get(1).copied().unwrap_or(0);
        result.push(char::from(TABLE[usize::from((a & 3) << 4 | b >> 4)]));
        if part.len() > 1 {
            let c = part.get(2).copied().unwrap_or(0);
            result.push(char::from(TABLE[usize::from((b & 15) << 2 | c >> 6)]));
            if part.len() > 2 {
                result.push(char::from(TABLE[usize::from(c & 63)]));
            }
        }
    }
    result
}

fn response(status: u16, body: Vec<u8>) -> TransportResponse {
    TransportResponse {
        status,
        body: Zeroizing::new(body),
    }
}

impl LicenseTransport for Transport {
    type Error = ();

    fn post(&mut self, path: &str, json: &[u8]) -> Result<TransportResponse, ()> {
        let mut server = self.0.borrow_mut();
        server.calls.push(path.into());
        match server.reply {
            Reply::Network => return Err(()),
            Reply::Http(code) => return Ok(response(code, Vec::new())),
            _ => {}
        }
        if path == "/v1/deactivate" {
            return Ok(response(204, Vec::new()));
        }
        if path == "/v1/model-keys" {
            let request: ModelKeysRequest = serde_json::from_slice(json).unwrap();
            request.verify(request.timestamp).unwrap();
            if matches!(server.reply, Reply::Replay) {
                return Ok(response(200, server.previous.clone().unwrap()));
            }
            let mut payload = payload_for(&request);
            match server.reply {
                Reply::Nonce => payload.request_nonce = "ff".repeat(16),
                Reply::TokenHash => payload.token_sha256 = "ff".repeat(32),
                Reply::License => payload.license_id = "other-license".into(),
                Reply::Install => {
                    payload.install_public_key =
                        InstallKey::from_secret(Zeroizing::new([9; 32])).public_key_hex();
                }
                Reply::Extra => {
                    let mut id = request.packages[0].clone();
                    id.name.push('x');
                    payload.keys.push(ModelKeyGrant {
                        identity: id,
                        key: CEK_HEX.into(),
                    });
                }
                Reply::Missing => payload.keys.clear(),
                Reply::Duplicate => payload.keys.push(ModelKeyGrant {
                    identity: request.packages[0].clone(),
                    key: CEK_HEX.into(),
                }),
                Reply::IdentityDigest => {
                    payload.keys[0].identity.cipher_sha256 = Some("ff".repeat(32));
                }
                Reply::TooLong => {
                    payload.not_after =
                        request.timestamp + server.expires_after.min(server.offline_after) + 1;
                }
                Reply::Stale => payload.issued_at = request.timestamp - 86_401,
                Reply::Expired => payload.not_after = request.timestamp,
                _ => {}
            }
            // Geçersiz cevapları da oluşturabilmek için doğrudan serde kullanılır.
            let bytes = Zeroizing::new(serde_json::to_vec(&payload).unwrap());
            let signature = match server.reply {
                Reply::BadSignature => {
                    sign_model_keys(&bytes, &SigningKey::from_hex(&"02".repeat(32)).unwrap())
                }
                Reply::LicenseDomain => {
                    let mut message = Zeroizing::new(b"nasoframe/license/v1\0".to_vec());
                    message.extend_from_slice(&bytes);
                    hex(&ed25519_dalek::SigningKey::from_bytes(&[1; 32])
                        .sign(&message)
                        .to_bytes())
                }
                _ => sign_model_keys(&bytes, &signer()),
            };
            let body = serde_json::to_vec(&serde_json::json!({
                "payload": base64url(&bytes), "signature": signature,
            }))
            .unwrap();
            server.previous = Some(body.clone());
            return Ok(response(200, body));
        }
        let (install, now) = match path {
            "/v1/activate" => {
                let request: ActivateRequest = serde_json::from_slice(json).unwrap();
                request.verify(request.timestamp).unwrap();
                (request.install_public_key, request.timestamp)
            }
            "/v1/refresh" => {
                let request: RefreshRequest = serde_json::from_slice(json).unwrap();
                request.verify(request.timestamp).unwrap();
                (request.install_public_key, request.timestamp)
            }
            _ => panic!("Beklenmeyen sunucu yolu"),
        };
        let claims = LicenseClaims {
            schema_version: 1,
            license_id: "synthetic-license".into(),
            install_public_key: install,
            clinic_name: "Sentetik Klinik".into(),
            seats: 1,
            issued_at: now,
            expires_at: now + server.expires_after,
            offline_until: now + server.offline_after,
        };
        let token = sign_license(&claims, &signer()).unwrap();
        Ok(response(
            200,
            serde_json::to_vec(&serde_json::json!({"token": token.expose()})).unwrap(),
        ))
    }
}

fn payload_for(request: &ModelKeysRequest) -> ModelKeysPayload {
    ModelKeysPayload {
        schema_version: 1,
        license_id: request.license_id.clone(),
        install_public_key: request.install_public_key.clone(),
        request_nonce: request.request_nonce.clone(),
        token_sha256: request.token_sha256.clone(),
        issued_at: request.timestamp,
        not_after: request.timestamp + 100,
        keys: request
            .packages
            .iter()
            .map(|identity| ModelKeyGrant {
                identity: identity.clone(),
                key: CEK_HEX.into(),
            })
            .collect(),
    }
}

fn identity() -> PackageIdentity {
    PackageIdentity {
        name: "synthetic-model".into(),
        version: "1.0".into(),
        key_id: "01".repeat(16),
        cipher_sha256: Some("ab".repeat(32)),
    }
}

fn manager(storage: &Storage, transport: &Transport) -> LicenseManager<Storage, Transport> {
    LicenseManager::new(
        storage.clone(),
        transport.clone(),
        Some(&signer().public_key_hex()),
        "0.1.0",
    )
    .unwrap()
}

fn active() -> (Storage, Transport, LicenseManager<Storage, Transport>) {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    client
        .activate("NF-00000-11111-ABCDE-ZYXWV".parse().unwrap(), NOW)
        .unwrap();
    (storage, transport, client)
}

fn record(storage: &Storage) -> serde_json::Value {
    serde_json::from_slice(storage.0.borrow().bytes.as_ref().unwrap()).unwrap()
}

#[test]
fn key_response_binding_and_replay() {
    for bounds in [(1_000, 800), (800, 1_000)] {
        let (storage, transport, mut client) = active();
        // Her iki üst sınırı ayrı ayrı zorlamak için belirteç yenilenir.
        transport.0.borrow_mut().expires_after = bounds.0;
        transport.0.borrow_mut().offline_after = bounds.1;
        client.refresh(NOW).unwrap();
        client.refresh_model_keys(&[identity()], NOW).unwrap();
        let original = storage.0.borrow().bytes.clone();
        for reply in [
            Reply::Replay,
            Reply::Nonce,
            Reply::TokenHash,
            Reply::License,
            Reply::Install,
            Reply::Extra,
            Reply::Missing,
            Reply::Duplicate,
            Reply::IdentityDigest,
            Reply::Stale,
            Reply::Expired,
            Reply::BadSignature,
            Reply::LicenseDomain,
        ] {
            transport.0.borrow_mut().reply = reply;
            assert_eq!(
                client.refresh_model_keys(&[identity()], NOW),
                Err(ManagerError::InvalidResponse)
            );
            assert_eq!(storage.0.borrow().bytes, original);
            assert!(client.model_key(&identity(), NOW).is_ok());
        }
    }
}

#[test]
fn not_after_is_clamped_to_token_limits() {
    for (expires, offline) in [(1_000, 800), (800, 1_000)] {
        let (_, transport, mut client) = active();
        transport.0.borrow_mut().expires_after = expires;
        transport.0.borrow_mut().offline_after = offline;
        client.refresh(NOW).unwrap();
        transport.0.borrow_mut().reply = Reply::TooLong;
        client.refresh_model_keys(&[identity()], NOW + 1).unwrap();
        let limit = NOW + expires.min(offline);
        assert_eq!(
            client.model_key(&identity(), NOW + 1).unwrap().not_after(),
            limit
        );

        // Yeni belirteç lisansı geçerli tutar; saklanan anahtarın süresini uzatmaz.
        transport.0.borrow_mut().reply = Reply::Good;
        client.refresh(limit - 1).unwrap();
        assert_eq!(
            client
                .model_key(&identity(), limit - 1)
                .unwrap()
                .not_after(),
            limit
        );
        for now in [limit, limit + 1] {
            assert!(matches!(
                client.model_key(&identity(), now),
                Err(ManagerError::ModelKeyUnavailable)
            ));
        }
    }
}

#[test]
fn license_expiry_denies_cached_key() {
    for (expires, offline) in [(200, 800), (1_000, 200)] {
        let (_, transport, mut client) = active();
        transport.0.borrow_mut().expires_after = expires;
        transport.0.borrow_mut().offline_after = offline;
        client.refresh(NOW).unwrap();
        client.refresh_model_keys(&[identity()], NOW).unwrap();
        assert!(client.model_key(&identity(), NOW + 99).is_ok());
        assert!(matches!(
            client.model_key(&identity(), NOW + 100),
            Err(ManagerError::ModelKeyUnavailable)
        ));
        assert!(matches!(
            client.model_key(&identity(), NOW + 200),
            Err(ManagerError::ModelKeyDenied)
        ));
    }
    let (_, transport, mut client) = active();
    let calls = transport.0.borrow().calls.len();
    assert!(matches!(
        client.model_key(&identity(), NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
    assert_eq!(transport.0.borrow().calls.len(), calls);
    let mut disabled = LicenseManager::new(Storage::default(), transport, None, "0.1").unwrap();
    assert!(matches!(
        disabled.model_key(&identity(), NOW),
        Err(ManagerError::ModelKeyDenied)
    ));
    assert_eq!(
        disabled.refresh_model_keys(&[identity()], NOW),
        Err(ManagerError::ModelKeyDenied)
    );
}

#[test]
fn v1_record_migrates_without_keys() {
    let storage = Storage::default();
    let transport = Transport::default();
    let install = InstallKey::from_secret(Zeroizing::new([4; 32]));
    let claims = LicenseClaims {
        schema_version: 1,
        license_id: "synthetic-license".into(),
        install_public_key: install.public_key_hex(),
        clinic_name: "Sentetik Klinik".into(),
        seats: 1,
        issued_at: NOW,
        expires_at: NOW + 1_000,
        offline_until: NOW + 800,
    };
    let token = sign_license(&claims, &signer()).unwrap();
    let secret = [4_u8; 32];
    storage.0.borrow_mut().bytes = Some(
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1, "install_secret": secret,
            "token": token.expose(), "high_water": NOW,
        }))
        .unwrap(),
    );
    let mut client = manager(&storage, &transport);
    assert!(matches!(
        client.status(NOW).unwrap(),
        LicenseState::Valid(_)
    ));
    assert!(matches!(
        client.model_key(&identity(), NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
    client.status(NOW + 1).unwrap();
    assert_eq!(record(&storage)["schema_version"], 2);
    assert_eq!(record(&storage)["model_keys"], serde_json::json!([]));
    drop(client);
    assert!(matches!(
        manager(&storage, &transport).status(NOW + 1).unwrap(),
        LicenseState::Valid(_)
    ));
}

#[test]
fn deactivate_clears_keys_even_when_transport_fails() {
    let (storage, transport, mut client) = active();
    client.refresh_model_keys(&[identity()], NOW).unwrap();
    transport.0.borrow_mut().reply = Reply::Network;
    assert_eq!(client.deactivate(NOW), Err(ManagerError::Transport));
    assert_eq!(record(&storage)["model_keys"], serde_json::json!([]));
    assert!(record(&storage)["token"].is_string());
    drop(client);
    let mut client = manager(&storage, &transport);
    assert!(matches!(
        client.model_key(&identity(), NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
    transport.0.borrow_mut().reply = Reply::Good;
    client.refresh_model_keys(&[identity()], NOW).unwrap();
    let calls = transport.0.borrow().calls.len();
    storage.0.borrow_mut().fail_save = true;
    assert_eq!(client.deactivate(NOW), Err(ManagerError::Storage));
    assert_eq!(transport.0.borrow().calls.len(), calls);
    assert!(matches!(
        client.model_key(&identity(), NOW),
        Err(ManagerError::Storage)
    ));
    storage.0.borrow_mut().fail_save = false;
    assert!(matches!(
        client.model_key(&identity(), NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
    for status in [403, 404] {
        let (storage, transport, mut client) = active();
        client.refresh_model_keys(&[identity()], NOW).unwrap();
        transport.0.borrow_mut().reply = Reply::Http(status);
        assert_eq!(
            client.refresh_model_keys(&[identity()], NOW),
            Err(ManagerError::Http(status))
        );
        assert!(record(&storage)["token"].is_null());
        assert_eq!(record(&storage)["model_keys"], serde_json::json!([]));
    }
}

#[test]
fn token_refresh_does_not_extend_model_keys() {
    let (storage, _, mut client) = active();
    client.refresh_model_keys(&[identity()], NOW).unwrap();
    let original = record(&storage)["model_keys"].clone();
    client.refresh(NOW + 50).unwrap();
    assert_eq!(record(&storage)["model_keys"], original);
    assert_eq!(
        client.model_key(&identity(), NOW + 99).unwrap().not_after(),
        NOW + 100
    );
    assert!(matches!(
        client.model_key(&identity(), NOW + 100),
        Err(ManagerError::ModelKeyUnavailable)
    ));
}

#[test]
fn lease_decrypts_and_checks_identity_and_digest() {
    let (storage, transport, mut client) = active();
    let mut id = identity();
    id.cipher_sha256 = None;
    let plain = b"sentetik ONNX baytlari";
    let mut envelope = Vec::new();
    seal_model(
        &plain[..],
        plain.len() as u64,
        &mut envelope,
        &id,
        &Zeroizing::new([7; 32]),
    )
    .unwrap();
    id.cipher_sha256 = Some(hex(&Sha256::digest(&envelope)));
    client
        .refresh_model_keys(std::slice::from_ref(&id), NOW)
        .unwrap();
    drop(client);
    let mut client = manager(&storage, &transport);
    let lease = client.model_key(&id, NOW).unwrap();
    assert_eq!(lease.identity(), &id);
    assert_eq!(lease.not_after(), NOW + 100);
    assert_eq!(
        lease.decrypt_model(&envelope, &id, NOW).unwrap().as_slice(),
        plain
    );
    assert!(matches!(
        lease.decrypt_model(&envelope, &id, NOW + 100),
        Err(ModelKeyError::Expired)
    ));
    for field in ["name", "version", "key_id", "cipher_sha256"] {
        let mut other = id.clone();
        match field {
            "name" => other.name.push('x'),
            "version" => other.version.push('x'),
            "key_id" => other.key_id = "ff".repeat(16),
            _ => other.cipher_sha256 = Some("ff".repeat(32)),
        }
        assert!(matches!(
            lease.decrypt_model(&envelope, &other, NOW),
            Err(ModelKeyError::Binding)
        ));
        assert!(matches!(
            client.model_key(&other, NOW),
            Err(ManagerError::ModelKeyUnavailable)
        ));
    }
    let mut changed = envelope.clone();
    changed[0] ^= 1;
    assert!(matches!(
        lease.decrypt_model(&changed, &id, NOW),
        Err(ModelKeyError::Binding)
    ));
    // Kaydedilen kimliğin özeti de yanlışsa özgün zarf kullanılamaz.
    id.cipher_sha256 = Some("ff".repeat(32));
    client
        .refresh_model_keys(std::slice::from_ref(&id), NOW)
        .unwrap();
    assert!(matches!(
        client
            .model_key(&id, NOW)
            .unwrap()
            .decrypt_model(&envelope, &id, NOW),
        Err(ModelKeyError::Binding)
    ));
}

#[test]
fn debug_and_display_never_leak_keys() {
    let install = InstallKey::from_secret(Zeroizing::new([3; 32]));
    let request = ModelKeysRequest::new(
        "sentetik-token",
        "synthetic-license",
        vec![identity()],
        NOW,
        &install,
    )
    .unwrap();
    let payload = payload_for(&request);
    for output in [
        format!("{payload:?}"),
        format!("{payload}"),
        format!("{:?}", payload.keys[0]),
        format!("{}", payload.keys[0]),
    ] {
        assert!(!output.contains(CEK_HEX));
        assert!(output.contains("[gizli]"));
    }
    let bytes = payload.encode();
    let trusted = TrustedKeys::from_hex(&[&signer().public_key_hex()]).unwrap();
    let decoded = verify_model_keys(&bytes, &sign_model_keys(&bytes, &signer()), &trusted).unwrap();
    assert_eq!(decoded.keys[0].key, CEK_HEX);
    let (_, _, mut client) = active();
    client.refresh_model_keys(&[identity()], NOW).unwrap();
    let lease = client.model_key(&identity(), NOW).unwrap();
    for output in [format!("{lease:?}"), format!("{lease}")] {
        assert!(!output.contains(CEK_HEX));
        assert!(!output.contains("[7, 7, 7"));
        assert!(output.contains("[gizli]"));
    }
    for error in [
        ModelKeyError::Signature,
        ModelKeyError::Binding,
        ModelKeyError::Expired,
        ModelKeyError::Format,
    ] {
        assert!(!format!("{error:?} {error}").contains(CEK_HEX));
    }
}

#[test]
fn request_signature_covers_every_field() {
    let install = InstallKey::from_secret(Zeroizing::new([3; 32]));
    let mut second = identity();
    second.name.push('x');
    let request = ModelKeysRequest::new(
        "sentetik-token",
        "synthetic-license",
        vec![identity(), second],
        NOW,
        &install,
    )
    .unwrap();
    request.verify(NOW).unwrap();
    assert_eq!(
        request.token_sha256,
        hex(&Sha256::digest(b"sentetik-token"))
    );
    assert_eq!(token_sha256("sentetik-token"), request.token_sha256);
    let value = serde_json::to_value(&request).unwrap();
    for field in [
        "schema_version",
        "license_id",
        "install_public_key",
        "token_sha256",
        "request_nonce",
        "timestamp",
        "signature",
    ] {
        let mut changed = value.clone();
        changed[field] = match field {
            "schema_version" => 2.into(),
            "timestamp" => (NOW + 1).into(),
            "install_public_key" => InstallKey::from_secret(Zeroizing::new([4; 32]))
                .public_key_hex()
                .into(),
            "token_sha256" => "ff".repeat(32).into(),
            "request_nonce" => "ff".repeat(16).into(),
            "signature" => "00".repeat(64).into(),
            _ => "another-license".into(),
        };
        let changed: ModelKeysRequest = serde_json::from_value(changed).unwrap();
        assert!(changed.verify(NOW).is_err(), "{field}");
    }
    for field in ["name", "version", "key_id", "cipher_sha256"] {
        let mut changed = value.clone();
        changed["packages"][0][field] = match field {
            "key_id" => "ff".repeat(16).into(),
            "cipher_sha256" => "ff".repeat(32).into(),
            _ => "changed".into(),
        };
        let changed: ModelKeysRequest = serde_json::from_value(changed).unwrap();
        assert!(changed.verify(NOW).is_err(), "{field}");
    }
    let mut reordered = value.clone();
    reordered["packages"].as_array_mut().unwrap().reverse();
    assert!(
        serde_json::from_value::<ModelKeysRequest>(reordered)
            .unwrap()
            .verify(NOW)
            .is_err()
    );
    assert!(request.verify(NOW + 601).is_err());
    assert!(request.verify(NOW - 601).is_err());
    for packages in [vec![], vec![identity(); 2], vec![identity(); 17]] {
        assert!(ModelKeysRequest::new("token", "license", packages, NOW, &install).is_err());
    }
    let mut no_digest = identity();
    no_digest.cipher_sha256 = None;
    assert!(ModelKeysRequest::new("token", "license", vec![no_digest], NOW, &install).is_err());
    let mut unknown = value;
    unknown["unknown"] = true.into();
    assert!(serde_json::from_value::<ModelKeysRequest>(unknown).is_err());
}

#[test]
fn payload_limits_and_original_bytes_are_verified() {
    let install = InstallKey::from_secret(Zeroizing::new([3; 32]));
    let request = ModelKeysRequest::new(
        "token",
        "synthetic-license",
        vec![identity()],
        NOW,
        &install,
    )
    .unwrap();
    let payload = payload_for(&request);
    let trusted = TrustedKeys::from_hex(&[&signer().public_key_hex()]).unwrap();
    let mut original = Zeroizing::new(b"\n  ".to_vec());
    original.extend_from_slice(&serde_json::to_vec_pretty(&payload).unwrap());
    original.extend_from_slice(b"  \n");
    let signature = sign_model_keys(&original, &signer());
    assert!(verify_model_keys(&original, &signature, &trusted).is_ok());
    assert!(matches!(
        verify_model_keys(&payload.encode(), &signature, &trusted),
        Err(ModelKeyError::Signature)
    ));
    let value = serde_json::to_value(&payload).unwrap();
    for field in [
        "unknown",
        "schema_version",
        "key",
        "identity_unknown",
        "identity_digest",
    ] {
        let mut changed = value.clone();
        match field {
            "unknown" => changed["unknown"] = true.into(),
            "schema_version" => changed["schema_version"] = 2.into(),
            "key" => changed["keys"][0]["key"] = "GG".repeat(32).into(),
            "identity_unknown" => changed["keys"][0]["identity"]["unknown"] = true.into(),
            _ => changed["keys"][0]["identity"]["cipher_sha256"] = serde_json::Value::Null,
        }
        let bytes = Zeroizing::new(serde_json::to_vec(&changed).unwrap());
        assert!(ModelKeysPayload::decode(&bytes).is_err(), "{field}");
        assert!(verify_model_keys(&bytes, &sign_model_keys(&bytes, &signer()), &trusted).is_err());
    }
    let mut too_many = value;
    let template = too_many["keys"][0].clone();
    too_many["keys"] = serde_json::Value::Array(
        (0..17)
            .map(|index| {
                let mut grant = template.clone();
                grant["identity"]["name"] = format!("model-{index}").into();
                grant
            })
            .collect(),
    );
    let bytes = Zeroizing::new(serde_json::to_vec(&too_many).unwrap());
    assert!(ModelKeysPayload::decode(&bytes).is_err());
    let oversized = Zeroizing::new(vec![b' '; 64 * 1024 + 1]);
    assert!(ModelKeysPayload::decode(&oversized).is_err());
    assert!(
        verify_model_keys(
            &oversized,
            &sign_model_keys(&oversized, &signer()),
            &trusted
        )
        .is_err()
    );
}

#[test]
fn cache_capacity_replacement_and_refresh_denials() {
    let (storage, transport, mut client) = active();
    let ids: Vec<_> = (0..16)
        .map(|index| {
            let mut id = identity();
            id.name = format!("model-{index}");
            id
        })
        .collect();
    client.refresh_model_keys(&ids, NOW).unwrap();
    let original = record(&storage)["model_keys"].clone();
    assert_eq!(original.as_array().unwrap().len(), 16);
    let calls = transport.0.borrow().calls.len();
    for id in &ids {
        assert!(client.model_key(id, NOW).is_ok());
    }
    assert_eq!(transport.0.borrow().calls.len(), calls);
    assert_eq!(
        client.refresh_model_keys(&[identity()], NOW),
        Err(ManagerError::InvalidResponse)
    );
    assert_eq!(record(&storage)["model_keys"], original);
    let mut replacement = ids[0].clone();
    replacement.key_id = "ff".repeat(16);
    client
        .refresh_model_keys(std::slice::from_ref(&replacement), NOW)
        .unwrap();
    assert_eq!(record(&storage)["model_keys"].as_array().unwrap().len(), 16);
    assert!(client.model_key(&replacement, NOW).is_ok());
    assert!(matches!(
        client.model_key(&ids[0], NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
    for code in [403, 404] {
        let (storage, transport, mut client) = active();
        client.refresh_model_keys(&[identity()], NOW).unwrap();
        transport.0.borrow_mut().reply = Reply::Http(code);
        assert_eq!(client.refresh(NOW), Err(ManagerError::Http(code)));
        assert_eq!(record(&storage)["model_keys"], serde_json::json!([]));
        assert!(record(&storage)["token"].is_null());
    }
}

#[test]
fn combined_record_limit_preserves_previous_keys() {
    let (storage, _, mut client) = active();
    // Her yanıt 64 KiB altında kalır; üçüncü eklemede toplam kayıt 128 KiB'ı aşar.
    let ids: Vec<_> = (0..3)
        .map(|index| {
            let mut id = identity();
            id.name = format!("{}-{index}", "m".repeat(50_000));
            id
        })
        .collect();
    for id in &ids[..2] {
        client
            .refresh_model_keys(std::slice::from_ref(id), NOW)
            .unwrap();
    }
    let original = storage.0.borrow().bytes.clone();
    assert!(original.as_ref().unwrap().len() < 128 * 1024);
    assert_eq!(
        client.refresh_model_keys(std::slice::from_ref(&ids[2]), NOW),
        Err(ManagerError::InvalidResponse)
    );
    assert_eq!(storage.0.borrow().bytes, original);
    for id in &ids[..2] {
        assert!(client.model_key(id, NOW).is_ok());
    }
    assert!(matches!(
        client.model_key(&ids[2], NOW),
        Err(ManagerError::ModelKeyUnavailable)
    ));
}
