//! Model CEK kasasının dosya tabanlı, sabit saatli güvenlik ve bütünleşme testleri.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use naso_contracts::PackageIdentity;
use naso_license::{
    ActivateRequest, InstallKey, LicenseKey, LicenseManager, LicenseStorage, LicenseTransport,
    ModelKeysRequest, ModelKeysResponse, SigningKey, TransportResponse, TrustedKeys, seal_model,
    verify_model_keys,
};
use naso_license_server::{AppState, Database, Error, ModelVault, router};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, path::PathBuf};
use tower::ServiceExt;
use zeroize::Zeroizing;

const NOW: i64 = 4_000_000_000;
const DAY: i64 = 86_400;
fn clock() -> i64 {
    NOW
}
fn vault() -> ModelVault {
    ModelVault::new(Zeroizing::new([19; 32]))
}
fn identity() -> PackageIdentity {
    PackageIdentity {
        name: "synthetic".into(),
        version: "1.0".into(),
        key_id: "ab".repeat(16),
        cipher_sha256: Some("cd".repeat(32)),
    }
}
struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    id: String,
    key: LicenseKey,
    install: InstallKey,
}
impl Fixture {
    fn new(days: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("license.sqlite");
        let (id, key) = Database::open(&path)
            .unwrap()
            .create_license("Sentetik", 1, NOW + days * DAY)
            .unwrap();
        Self {
            _dir: dir,
            path,
            id,
            key,
            install: InstallKey::from_secret(Zeroizing::new([3; 32])),
        }
    }
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.path).unwrap()
    }
    fn app(&self, enabled: bool) -> Router {
        let state = AppState::new(self.db(), signer()).with_clock(clock);
        router(if enabled {
            state.with_model_vault(vault())
        } else {
            state
        })
    }
    fn register(&self, id: &PackageIdentity) {
        self.db()
            .register_model(&vault(), id, &Zeroizing::new([7; 32]), NOW)
            .unwrap();
    }
    fn request(&self, id: PackageIdentity) -> ModelKeysRequest {
        ModelKeysRequest::new("sentetik-belirtec", &self.id, vec![id], NOW, &self.install).unwrap()
    }
    async fn activate(&self, app: &Router) {
        assert_eq!(
            post(
                app,
                "/v1/activate",
                &ActivateRequest::new(self.key.clone(), "0.1.0", NOW, &self.install)
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    fn receipt_count(&self, signature: &str) -> i64 {
        self.sql()
            .query_row(
                "SELECT count(*) FROM request_receipts WHERE signature = ?1",
                [signature],
                |r| r.get(0),
            )
            .unwrap()
    }
}
fn signer() -> SigningKey {
    SigningKey::from_hex(&"01".repeat(32)).unwrap()
}
async fn raw(app: &Router, path: &str, body: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(
            Request::post(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = response.status();
    (
        status,
        to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
}
async fn post(app: &Router, path: &str, body: &impl Serialize) -> (StatusCode, Vec<u8>) {
    raw(app, path, serde_json::to_vec(body).unwrap()).await
}
async fn issue(app: &Router, req: &ModelKeysRequest) -> StatusCode {
    post(app, "/v1/model-keys", req).await.0
}
fn decoded(body: &[u8]) -> naso_license::ModelKeysPayload {
    let response: ModelKeysResponse = serde_json::from_slice(body).unwrap();
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = Zeroizing::new(Vec::new());
    let mut bits = 0u32;
    let mut count = 0;
    for ch in response.payload.bytes() {
        bits = (bits << 6) | alphabet.iter().position(|v| *v == ch).unwrap() as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    verify_model_keys(
        &bytes,
        &response.signature,
        &TrustedKeys::from_hex(&[&signer().public_key_hex()]).unwrap(),
    )
    .unwrap()
}
#[test]
fn vault_never_persists_raw_cek() {
    let f = Fixture::new(365);
    f.register(&identity());
    let len: i64 = f
        .sql()
        .query_row("SELECT length(wrapped) FROM model_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(len, 72);
    let bytes = std::fs::read(&f.path).unwrap();
    for secret in [[7; 32], [19; 32]] {
        assert!(!bytes.windows(32).any(|v| v == secret));
    }
    assert_eq!(format!("{:?}", vault()), "ModelVault([gizli])");
}
#[test]
fn duplicate_registration_rejected() {
    let f = Fixture::new(365);
    f.register(&identity());
    assert!(matches!(
        f.db()
            .register_model(&vault(), &identity(), &Zeroizing::new([8; 32]), NOW),
        Err(Error::Conflict)
    ));
    let mut invalid = identity();
    invalid.cipher_sha256 = None;
    assert!(matches!(
        f.db()
            .register_model(&vault(), &invalid, &Zeroizing::new([7; 32]), NOW),
        Err(Error::InvalidInput)
    ));
}
#[tokio::test]
async fn inactive_expired_revoked_install_denied() {
    let f = Fixture::new(365);
    f.register(&identity());
    let app = f.app(true);
    assert_eq!(
        issue(&app, &f.request(identity())).await,
        StatusCode::NOT_FOUND
    );
    f.activate(&app).await;
    let stranger = InstallKey::from_secret(Zeroizing::new([4; 32]));
    let unknown = ModelKeysRequest::new("token", &f.id, vec![identity()], NOW, &stranger).unwrap();
    assert_eq!(issue(&app, &unknown).await, StatusCode::NOT_FOUND);
    for timestamp in [NOW - 601, NOW + 601] {
        let req =
            ModelKeysRequest::new("token", &f.id, vec![identity()], timestamp, &f.install).unwrap();
        assert_eq!(issue(&app, &req).await, StatusCode::UNAUTHORIZED);
    }
    let mut broken = f.request(identity());
    broken.signature = "00".repeat(64);
    assert_eq!(issue(&app, &broken).await, StatusCode::UNAUTHORIZED);
    f.sql()
        .execute("UPDATE licenses SET expires_at = ?1", [NOW])
        .unwrap();
    assert_eq!(
        issue(&app, &f.request(identity())).await,
        StatusCode::FORBIDDEN
    );
    f.sql()
        .execute(
            "UPDATE licenses SET expires_at = ?1, revoked = 1",
            [NOW + DAY],
        )
        .unwrap();
    assert_eq!(
        issue(&app, &f.request(identity())).await,
        StatusCode::FORBIDDEN
    );
    f.sql()
        .execute("UPDATE activations SET active = 0", [])
        .unwrap();
    assert_eq!(
        issue(&app, &f.request(identity())).await,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn replay_returns_425_and_failure_writes_no_receipt() {
    let f = Fixture::new(365);
    let app = f.app(true);
    f.activate(&app).await;
    let failed = f.request(identity());
    assert_eq!(issue(&app, &failed).await, StatusCode::NOT_FOUND);
    assert_eq!(f.receipt_count(&failed.signature), 0);
    f.register(&identity());
    let good = f.request(identity());
    assert_ne!(good.request_nonce, failed.request_nonce);
    assert_eq!(issue(&app, &good).await, StatusCode::OK);
    assert_eq!(issue(&app, &good).await, StatusCode::TOO_EARLY);
    assert_eq!(f.receipt_count(&good.signature), 1);
    assert_eq!(f.receipt_count(&failed.signature), 0);
}
#[tokio::test]
async fn unknown_or_mismatched_package_denied() {
    let f = Fixture::new(365);
    f.register(&identity());
    let app = f.app(true);
    f.activate(&app).await;
    for field in ["name", "version", "key_id", "cipher_sha256"] {
        let mut id = identity();
        match field {
            "name" => id.name.push('x'),
            "version" => id.version.push('x'),
            "key_id" => id.key_id = "ff".repeat(16),
            _ => id.cipher_sha256 = Some("ff".repeat(32)),
        }
        let req = f.request(id);
        assert_eq!(issue(&app, &req).await, StatusCode::NOT_FOUND);
        assert_eq!(f.receipt_count(&req.signature), 0);
    }
}
#[tokio::test]
async fn vault_absent_endpoint_closed() {
    let f = Fixture::new(365);
    let app = f.app(false);
    f.activate(&app).await;
    assert_eq!(
        issue(&app, &f.request(identity())).await,
        StatusCode::NOT_FOUND
    );
}
#[tokio::test]
async fn wrapped_blob_cannot_be_moved_between_rows() {
    let f = Fixture::new(365);
    let first = identity();
    let mut second = first.clone();
    second.name.push('x');
    f.register(&first);
    f.register(&second);
    let conn = f.sql();
    let one: Vec<u8> = conn
        .query_row(
            "SELECT wrapped FROM model_keys WHERE name = ?1",
            [&first.name],
            |r| r.get(0),
        )
        .unwrap();
    let two: Vec<u8> = conn
        .query_row(
            "SELECT wrapped FROM model_keys WHERE name = ?1",
            [&second.name],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute(
        "UPDATE model_keys SET wrapped = ?1 WHERE name = ?2",
        rusqlite::params![two, first.name],
    )
    .unwrap();
    conn.execute(
        "UPDATE model_keys SET wrapped = ?1 WHERE name = ?2",
        rusqlite::params![one, second.name],
    )
    .unwrap();
    let app = f.app(true);
    f.activate(&app).await;
    for id in [first, second] {
        let req = f.request(id);
        let (status, body) = post(&app, "/v1/model-keys", &req).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!String::from_utf8_lossy(&body).contains(&"07".repeat(32)));
        assert_eq!(f.receipt_count(&req.signature), 0);
    }
}
#[tokio::test]
async fn not_after_is_min_of_license_expiry_and_30_days() {
    for days in [10, 365] {
        let f = Fixture::new(days);
        f.register(&identity());
        let app = f.app(true);
        f.activate(&app).await;
        let req = f.request(identity());
        let (status, body) = post(&app, "/v1/model-keys", &req).await;
        assert_eq!(status, StatusCode::OK);
        let payload = decoded(&body);
        assert_eq!(payload.issued_at, NOW);
        assert_eq!(payload.not_after, NOW + days.min(30) * DAY);
        assert_eq!(payload.request_nonce, req.request_nonce);
        assert_eq!(payload.token_sha256, req.token_sha256);
        assert_eq!(payload.keys[0].key, "07".repeat(32));
    }
}
#[tokio::test]
async fn sixteen_packages_fit_route_limit() {
    let f = Fixture::new(365);
    let app = f.app(true);
    f.activate(&app).await;
    let ids: Vec<_> = (0..16)
        .map(|i| {
            let mut id = identity();
            id.name = format!("{}-{i}", "m".repeat(256));
            id.version = "v".repeat(100);
            f.register(&id);
            id
        })
        .collect();
    let req = ModelKeysRequest::new("token", &f.id, ids, NOW, &f.install).unwrap();
    let bytes = serde_json::to_vec(&req).unwrap();
    assert!(bytes.len() > 8192 && bytes.len() < 16384);
    assert_eq!(issue(&app, &req).await, StatusCode::OK);
}

#[test]
fn kek_file_roundtrip_and_create_new() {
    use naso_license_server::key_file::{generate_kek, read_kek};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kek.hex");
    generate_kek(&path).unwrap();
    let bytes = Zeroizing::new(std::fs::read(&path).unwrap());
    assert_eq!(bytes.len(), 64);
    let first = read_kek(&path).unwrap();
    assert!(generate_kek(&path).is_err());
    assert_eq!(*read_kek(&path).unwrap(), *first);
    std::fs::write(&path, b"gecersiz").unwrap();
    assert!(read_kek(&path).is_err());
}

#[cfg(unix)]
#[test]
fn kek_file_rejects_group_or_other_permissions() {
    use naso_license_server::key_file::{generate_kek, read_kek};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kek.hex");
    generate_kek(&path).unwrap();
    for mode in [0o640, 0o604] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(read_kek(&path).is_err());
    }
}

#[derive(Default)]
struct Storage(RefCell<Option<Zeroizing<Vec<u8>>>>);
impl LicenseStorage for Storage {
    type Error = ();
    fn load(&self) -> Result<Option<Vec<u8>>, ()> {
        Ok(self.0.borrow().as_ref().map(|v| v.to_vec()))
    }
    fn save(&self, bytes: &[u8]) -> Result<(), ()> {
        *self.0.borrow_mut() = Some(Zeroizing::new(bytes.to_vec()));
        Ok(())
    }
    fn delete(&self) -> Result<(), ()> {
        *self.0.borrow_mut() = None;
        Ok(())
    }
}
struct Transport(Router);
impl LicenseTransport for Transport {
    type Error = ();
    fn post(&mut self, path: &str, json: &[u8]) -> Result<TransportResponse, ()> {
        let (status, body) = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(raw(&self.0, path, json.to_vec()))
        });
        Ok(TransportResponse {
            status: status.as_u16(),
            body: Zeroizing::new(body),
        })
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn end_to_end_manager_refreshes_model_keys() {
    let f = Fixture::new(365);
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
    id.cipher_sha256 = Some(
        Sha256::digest(&envelope)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    );
    f.register(&id);
    let public = signer().public_key_hex();
    let mut manager = LicenseManager::new(
        Storage::default(),
        Transport(f.app(true)),
        Some(&public),
        "0.1.0",
    )
    .unwrap();
    manager.activate(f.key.clone(), NOW).unwrap();
    manager
        .refresh_model_keys(std::slice::from_ref(&id), NOW)
        .unwrap();
    let lease = manager.model_key(&id, NOW).unwrap();
    assert_eq!(
        lease.decrypt_model(&envelope, &id, NOW).unwrap().as_slice(),
        plain
    );
}
