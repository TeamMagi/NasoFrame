//! Gerçek sentetik lisans sunucusuyla süreç içi tembel model anahtarı kiralama.

use std::{
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use naso_contracts::PackageIdentity;
use naso_host::{Host, HostConfig, LicenseConfig, StoreKey};
use naso_license::{LicenseKey, ManagerError, generate_content_key};
use naso_license_server::{
    AppState, Database, ModelVault, key_file,
    pack::{PackInput, PackOptions, pack_model},
    router,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap()
}

struct Fixture {
    host: Host,
    server: JoinHandle<()>,
    directory: tempfile::TempDir,
    key: LicenseKey,
    id: PackageIdentity,
    envelope: Vec<u8>,
    known_id: PackageIdentity,
    known_cek: Vec<u8>,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let db_path = root.join("server.sqlite");
        let database = Database::open(&db_path).unwrap();
        let (_, key) = database
            .create_license("Sentetik Klinik", 1, now() + 86_400)
            .unwrap();
        let signing_path = root.join("signing.key");
        let kek_path = root.join("kek.key");
        let public_key = key_file::generate(&signing_path).unwrap();
        key_file::generate_kek(&kek_path).unwrap();
        let manifest_path = root.join("metadata.json");
        let owned_path = root.join("owned.json");
        let output = root.join("package");
        let metadata = serde_json::json!({
            "schema_version": 1, "name": "sentetik", "version": "1.0",
            "file": {"path": "model.onnx", "sha256": "00".repeat(32), "size_bytes": 1},
            "inputs": [{"name": "x", "dtype": "f32", "shape": [null, 2]}],
            "outputs": [{"name": "y", "dtype": "f32", "shape": [null, 2]}],
            "preprocess": {"width": 2, "height": 2, "color": "rgb", "layout": "nchw", "pixel_scale": 1.0,
                "mean": [0.0, 0.0, 0.0], "std": [1.0, 1.0, 1.0]},
            "license": {"code": "MIT", "weights": "CC0", "training_data": "sentetik", "attribution": null},
            "encrypted": true
        });
        std::fs::write(&manifest_path, serde_json::to_vec(&metadata).unwrap()).unwrap();
        std::fs::write(&owned_path, br#"{"models":["sentetik"]}"#).unwrap();
        // Mevcut üretim aracı seal_model ve Database::register_model çağrılarını yapar;
        // zarf özetini de üretir, teste yeni dış bağımlılık eklenmez.
        let report = pack_model(PackOptions {
            manifest_path: &manifest_path,
            input: PackInput::Reader(Box::new(&b"sentetik model"[..])),
            output: &output,
            db: &db_path,
            kek_file: &kek_path,
            signing_key_file: &signing_path,
            owned_models_path: &owned_path,
            confirm_owned_model: true,
        })
        .unwrap();
        let id = PackageIdentity {
            name: report.name,
            version: report.version,
            key_id: report.key_id,
            cipher_sha256: Some(report.cipher_sha256),
        };
        let envelope = std::fs::read(output.join("model.onnx")).unwrap();
        let vault = ModelVault::new(key_file::read_kek(&kek_path).unwrap());
        let known_id = PackageIdentity {
            name: "sentetik-anahtar".into(),
            version: "1.0".into(),
            key_id: "11".repeat(16),
            cipher_sha256: Some("22".repeat(32)),
        };
        let cek = generate_content_key().unwrap();
        database
            .register_model(&vault, &known_id, &cek, now())
            .unwrap();
        let known_cek = cek.to_vec();
        let signing_key = key_file::read(&signing_path).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let server_url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                router(AppState::new(database, signing_key).with_model_vault(vault))
                    .into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        // Bozuk paket ve eksik ORT başlangıçta okunmamalıdır.
        let models_root = root.join("broken-models");
        std::fs::create_dir(&models_root).unwrap();
        std::fs::write(models_root.join("manifest.json"), b"bozuk sentetik paket").unwrap();
        let host = Host::start_with_link_config(
            HostConfig {
                data_dir: directory.path().join("host"),
                store_key: StoreKey::Fixed([37; 32]),
                ort_library: Some(directory.path().join("missing-ort")),
                models_root: Some(models_root),
                trusted_model_keys: Vec::new(),
                license: Some(LicenseConfig {
                    server_url,
                    server_public_key: public_key,
                }),
            },
            naso_link::LinkConfig {
                bind_addr: ([127, 0, 0, 1], 0).into(),
                mdns: false,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        Self {
            host,
            server,
            directory,
            key,
            id,
            envelope,
            known_id,
            known_cek,
        }
    }

    async fn close(self) {
        self.host.shutdown().await;
        self.server.abort();
        let _ = self.server.await;
        drop(self.directory);
    }
}

#[tokio::test]
async fn lazy_key_fetch_after_activation() {
    let fixture = Fixture::new().await;
    let handle = fixture.host.license_handle().unwrap();
    handle
        .activate(fixture.key.expose().as_str().parse().unwrap())
        .await
        .unwrap();
    let lease = handle.model_key(fixture.id.clone()).await.unwrap();
    assert_eq!(
        lease
            .decrypt_model(&fixture.envelope, &fixture.id, now())
            .unwrap()
            .as_slice(),
        b"sentetik model"
    );
    // Sunucu kapalıyken de geçerli yerel yetki kiralanabilir.
    fixture.server.abort();
    assert!(handle.model_key(fixture.id.clone()).await.is_ok());
    drop(handle);
    fixture.close().await;
}

#[tokio::test]
async fn key_unavailable_without_activation() {
    let fixture = Fixture::new().await;
    assert!(matches!(
        fixture
            .host
            .license_handle()
            .unwrap()
            .model_key(fixture.id.clone())
            .await,
        Err(ManagerError::ModelKeyDenied)
    ));
    fixture.close().await;
}

#[tokio::test]
async fn unregistered_package_unavailable() {
    let fixture = Fixture::new().await;
    let handle = fixture.host.license_handle().unwrap();
    handle
        .activate(fixture.key.expose().as_str().parse().unwrap())
        .await
        .unwrap();
    let mut id = fixture.id.clone();
    id.version = "2.0".into();
    assert!(matches!(
        handle.model_key(id).await,
        Err(ManagerError::ModelKeyUnavailable)
    ));
    drop(handle);
    fixture.close().await;
}

#[tokio::test]
async fn deactivated_install_cannot_fetch() {
    let fixture = Fixture::new().await;
    let handle = fixture.host.license_handle().unwrap();
    handle
        .activate(fixture.key.expose().as_str().parse().unwrap())
        .await
        .unwrap();
    assert!(handle.model_key(fixture.id.clone()).await.is_ok());
    handle.deactivate().await.unwrap();
    assert!(matches!(
        handle.model_key(fixture.id.clone()).await,
        Err(ManagerError::ModelKeyDenied)
    ));
    drop(handle);
    fixture.close().await;
}

async fn request(
    host: &Host,
    method: &str,
    path: &str,
    session: Option<&str>,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let address = host.base_url().strip_prefix("http://").unwrap();
        let mut stream = TcpStream::connect(address).await.unwrap();
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let session = session.map(|session| format!("{}: {session}\r\n", naso_api::SESSION_HEADER)).unwrap_or_default();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n{session}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", host.token(), body.len());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, if body.is_empty() { serde_json::Value::Null } else { serde_json::from_str(body).unwrap() })
    }).await.unwrap()
}

#[tokio::test]
async fn patient_read_survives_license_expiry() {
    let fixture = Fixture::new().await;
    let handle = fixture.host.license_handle().unwrap();
    handle
        .activate(fixture.key.expose().as_str().parse().unwrap())
        .await
        .unwrap();
    let credentials = serde_json::json!({"username":"yonetici", "password":"Sentetik-Parola-2026!", "display_name":"Sentetik Yönetici"});
    assert_eq!(
        request(&fixture.host, "POST", "/v1/auth/setup", None, credentials)
            .await
            .0,
        201
    );
    let (status, login) = request(
        &fixture.host,
        "POST",
        "/v1/auth/login",
        None,
        serde_json::json!({"username":"yonetici", "password":"Sentetik-Parola-2026!"}),
    )
    .await;
    assert_eq!(status, 200);
    let session = login["session"].as_str().unwrap();
    let (status, patient) = request(
        &fixture.host,
        "POST",
        "/v1/patients",
        Some(session),
        serde_json::json!({"full_name":"Sentetik Hasta", "file_number":"S-4B", "birth_year":1999}),
    )
    .await;
    assert_eq!(status, 201);
    let path = format!("/v1/patients/{}", patient["id"].as_str().unwrap());
    // Bırakılmış lisans, mevcut klinik verisini okumayı engellemez.
    handle.deactivate().await.unwrap();
    assert_eq!(
        request(
            &fixture.host,
            "GET",
            &path,
            Some(session),
            serde_json::Value::Null
        )
        .await
        .0,
        200
    );
    drop(handle);
    fixture.close().await;
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for shift in [18, 12, 6, 0].into_iter().take(chunk.len() + 1) {
            output.push(char::from(ALPHABET[((word >> shift) & 63) as usize]));
        }
    }
    output
}

fn assert_no_key(directory: &std::path::Path, patterns: &[&[u8]]) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_no_key(&path, patterns);
        } else {
            let bytes = std::fs::read(path).unwrap();
            for pattern in patterns {
                assert!(
                    !bytes
                        .windows(pattern.len())
                        .any(|window| window == *pattern),
                    "Depo ham model anahtarı içeremez."
                );
            }
        }
    }
}

#[tokio::test]
async fn license_store_contains_no_raw_key() {
    let fixture = Fixture::new().await;
    let handle = fixture.host.license_handle().unwrap();
    handle
        .activate(fixture.key.expose().as_str().parse().unwrap())
        .await
        .unwrap();
    let lease = handle.model_key(fixture.known_id.clone()).await.unwrap();
    let hex: String = fixture
        .known_cek
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let encoded = base64url(&fixture.known_cek);
    assert_no_key(
        &fixture.directory.path().join("host"),
        &[&fixture.known_cek, hex.as_bytes(), encoded.as_bytes()],
    );
    drop(lease);
    drop(handle);
    fixture.close().await;
}
