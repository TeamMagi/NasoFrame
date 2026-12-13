//! Sentetik lisans sunucusuyla ana süreç lisans yaşam döngüsü.

use std::{
    net::SocketAddr,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use naso_host::{Host, HostConfig, HostError, LicenseConfig, StoreKey};
use naso_license::SigningKey;
use naso_license_server::{AppState, Database, router};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn config(directory: &Path, license: Option<LicenseConfig>) -> HostConfig {
    HostConfig {
        data_dir: directory.to_owned(),
        store_key: StoreKey::Fixed([37; 32]),
        ort_library: Some(directory.join("missing-ort")),
        models_root: None,
        trusted_model_keys: Vec::new(),
        license,
    }
}

async fn start(config: HostConfig) -> Host {
    Host::start_with_link_config(
        config,
        naso_link::LinkConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            mdns: false,
            ..Default::default()
        },
    )
    .await
    .expect("Ana süreç başlamalı.")
}

async fn request(host: &Host, method: &str, path: &str, body: &str) -> (u16, String) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let address = host.base_url().strip_prefix("http://").unwrap();
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            host.token(),
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, body.to_owned())
    })
    .await
    .expect("HTTP işlemi zamanında tamamlanmalı.")
}

async fn assert_state(host: &Host, expected: &str) {
    let (status, body) = request(host, "GET", "/v1/license", "").await;
    assert_eq!(status, 200);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["state"], expected);
}

#[tokio::test]
async fn activation_persists_across_restart_and_deactivation_blocks_new_jobs() {
    let database = Database::in_memory().unwrap();
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let (_, license_key) = database
        .create_license("Sentetik Klinik", 1, now + 86_400)
        .unwrap();
    let signing_key = SigningKey::generate().unwrap();
    let public_key = signing_key.public_key_hex();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let server_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router(AppState::new(database, signing_key))
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let directory = tempfile::tempdir().unwrap();
    let host_config = || {
        config(
            directory.path(),
            Some(LicenseConfig {
                server_url: server_url.clone(),
                server_public_key: public_key.clone(),
            }),
        )
    };
    let host = start(host_config()).await;
    let file_id = host.files().put(&b"sentetik ortam"[..]).unwrap();
    let job = format!(
        r#"{{"schema_version":1,"quality":"fast","media":[{{"file_id":"{file_id}","kind":"photo","view":null}}]}}"#
    );
    assert_state(&host, "missing").await;
    assert_eq!(request(&host, "POST", "/v1/jobs", &job).await.0, 403);
    let activate = serde_json::json!({"license_key": license_key.expose().as_str()}).to_string();
    assert_eq!(
        request(&host, "POST", "/v1/license/activate", &activate)
            .await
            .0,
        200
    );
    assert_state(&host, "valid").await;
    let (_, body) = request(&host, "GET", "/v1/license", "").await;
    assert!(body.contains("Sentetik Klinik"));
    assert!(!body.contains(license_key.expose().as_str()));
    assert_eq!(request(&host, "POST", "/v1/jobs", &job).await.0, 202);
    host.shutdown().await;

    let host = start(host_config()).await;
    assert_state(&host, "valid").await;
    assert_eq!(
        request(&host, "POST", "/v1/license/refresh", "").await.0,
        200
    );
    assert_state(&host, "valid").await;
    assert_eq!(
        request(&host, "POST", "/v1/license/deactivate", "").await.0,
        200
    );
    assert_state(&host, "missing").await;
    assert_eq!(request(&host, "POST", "/v1/jobs", &job).await.0, 403);
    // Lisans kısıtı kliniğin önceden yazılmış verisini okumayı engellemez.
    assert_eq!(host.files().read(&file_id).unwrap(), b"sentetik ortam");
    host.shutdown().await;
    let host = start(host_config()).await;
    assert_state(&host, "missing").await;
    host.shutdown().await;
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn disabled_licensing_opens_no_license_store() {
    let directory = tempfile::tempdir().unwrap();
    let host = start(config(directory.path(), None)).await;
    assert_state(&host, "disabled").await;
    assert!(!directory.path().join("license.lock").exists());
    assert!(!directory.path().join("license.bin").exists());
    host.shutdown().await;
}

#[tokio::test]
async fn corrupt_license_records_do_not_prevent_access_to_clinic_data() {
    for encrypted in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let record = b"sentetik bozuk lisans kaydi";
        if encrypted {
            let store =
                naso_store::LicenseStore::open_with_key(directory.path(), &[37; 32]).unwrap();
            store.save(record).unwrap();
        } else {
            std::fs::write(directory.path().join("license.bin"), record).unwrap();
        }
        let original = std::fs::read(directory.path().join("license.bin")).unwrap();
        let key = SigningKey::generate().unwrap();
        let host = start(config(
            directory.path(),
            Some(LicenseConfig {
                server_url: "http://127.0.0.1:1".into(),
                server_public_key: key.public_key_hex(),
            }),
        ))
        .await;
        assert_state(&host, "invalid").await;
        assert_eq!(request(&host, "GET", "/v1/health", "").await.0, 200);
        let file_id = host.files().put(&b"sentetik klinik verisi"[..]).unwrap();
        assert_eq!(
            host.files().read(&file_id).unwrap(),
            b"sentetik klinik verisi"
        );
        assert_ne!(
            request(&host, "POST", "/v1/license/refresh", "").await.0,
            200
        );
        host.shutdown().await;
        assert_eq!(
            std::fs::read(directory.path().join("license.bin")).unwrap(),
            original
        );
    }
}

#[tokio::test]
async fn invalid_license_configuration_fails_startup_without_exposing_input() {
    let key = SigningKey::generate().unwrap();
    for (url, public_key, corrupt_record) in [
        (
            "http://license.example.invalid",
            key.public_key_hex(),
            false,
        ),
        (
            "https://sentetik-sir@license.example.invalid",
            key.public_key_hex(),
            false,
        ),
        ("http://127.0.0.1:1", "sentetik-bozuk-anahtar".into(), false),
        ("http://127.0.0.1:1", "sentetik-bozuk-anahtar".into(), true),
    ] {
        let directory = tempfile::tempdir().unwrap();
        if corrupt_record {
            std::fs::write(directory.path().join("license.bin"), b"bozuk kayit").unwrap();
        }
        let error = Host::start_with_link_config(
            config(
                directory.path(),
                Some(LicenseConfig {
                    server_url: url.into(),
                    server_public_key: public_key,
                }),
            ),
            naso_link::LinkConfig {
                bind_addr: ([127, 0, 0, 1], 0).into(),
                mdns: false,
                ..Default::default()
            },
        )
        .await
        .expect_err("Geçersiz lisans yapılandırması reddedilmeli.");
        assert!(matches!(error, HostError::License));
        assert!(!error.to_string().contains("sentetik"));
        assert!(!format!("{error:?}").contains("sentetik"));
    }
}

#[tokio::test]
async fn separately_locked_license_store_reports_already_running() {
    let directory = tempfile::tempdir().unwrap();
    let store = naso_store::LicenseStore::open_with_key(directory.path(), &[37; 32]).unwrap();
    let key = SigningKey::generate().unwrap();
    let error = Host::start_with_link_config(
        config(
            directory.path(),
            Some(LicenseConfig {
                server_url: "http://127.0.0.1:1".into(),
                server_public_key: key.public_key_hex(),
            }),
        ),
        naso_link::LinkConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            mdns: false,
            ..Default::default()
        },
    )
    .await
    .expect_err("Ayrıca açık tutulan lisans deposu ikinci açılışı engellemeli.");
    assert!(matches!(error, HostError::AlreadyRunning));
    drop(store);
    let host = start(config(
        directory.path(),
        Some(LicenseConfig {
            server_url: "http://127.0.0.1:1".into(),
            server_public_key: key.public_key_hex(),
        }),
    ))
    .await;
    host.shutdown().await;
}
