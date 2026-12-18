//! Gerçek sentetik lisans sunucusuyla süreç içi tembel model anahtarı kiralama.

use std::{
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use naso_contracts::PackageIdentity;
use naso_host::{Host, HostConfig, LicenseConfig, StoreKey};
use naso_license::{LicenseKey, ManagerError};
use naso_license_server::{
    AppState, Database, ModelVault, key_file,
    pack::{PackInput, PackOptions, pack_model},
    router,
};
use tokio::{net::TcpListener, task::JoinHandle};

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
        let host = Host::start_with_link_config(
            HostConfig {
                data_dir: directory.path().to_owned(),
                store_key: StoreKey::Fixed([37; 32]),
                ort_library: Some(directory.path().join("missing-ort")),
                models_root: None,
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
