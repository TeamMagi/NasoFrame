//! Ana süreç, kimlik denetimi ve sentetik medya hattı bütünleşme testleri.

use std::{io::Cursor, path::Path, time::Duration};

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use naso_contracts::JOB_SCHEMA_VERSION;
use naso_host::{Host, HostConfig, HostError, StoreKey};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

async fn start(directory: &Path) -> Result<Host, HostError> {
    Host::start_with_link_config(
        config(directory),
        naso_link::LinkConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            mdns: false,
            ..Default::default()
        },
    )
    .await
}

fn config(directory: &Path) -> HostConfig {
    HostConfig {
        license: None,
        data_dir: directory.to_path_buf(),
        store_key: StoreKey::Fixed([37; 32]),
        // Var olan ortam kitaplığına veya gerçek modellere bağımlı değildir.
        ort_library: Some(directory.join("olmayan-ort-kitapligi")),
        models_root: None,
        trusted_model_keys: Vec::new(),
    }
}

struct Response {
    status: u16,
    headers: String,
    body: String,
}

impl Response {
    fn location(&self) -> &str {
        self.headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("location"))
            .map(|(_, value)| value.trim())
            .expect("İş yanıtında Location başlığı bulunmalı.")
    }
}

async fn request(
    host: &Host,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &str,
) -> Response {
    timeout(Duration::from_secs(5), async {
        let address = host
            .base_url()
            .strip_prefix("http://")
            .expect("Ana süreç HTTP kök adresi vermeli.");
        let mut stream = TcpStream::connect(address)
            .await
            .expect("Yerel API'ye bağlanılmalı.");
        let authorization = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("HTTP isteği gönderilmeli.");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("HTTP yanıtı okunmalı.");
        let response = String::from_utf8(response).expect("JSON yanıtı UTF-8 olmalı.");
        let (headers, body) = response
            .split_once("\r\n\r\n")
            .expect("HTTP başlıkları gövdeden ayrılmalı.");
        let status = headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|status| status.parse().ok())
            .expect("HTTP durum kodu okunmalı.");
        Response {
            status,
            headers: headers.to_owned(),
            body: body.to_owned(),
        }
    })
    .await
    .expect("HTTP isteği beş saniyede tamamlanmalı.")
}

#[tokio::test]
async fn health_requires_session_token() {
    let directory = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start(directory.path()).await.expect("Ana süreç başlamalı.");
    assert!(host.base_url().starts_with("http://127.0.0.1:"));
    assert_eq!(host.token().len(), 64);
    assert!(
        host.token()
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!(!format!("{host:?}").contains(host.token()));
    let unauthorized = request(&host, "GET", "/v1/health", None, "").await;
    assert_eq!(unauthorized.status, 401);
    let wrong = "0".repeat(64);
    let unauthorized = request(&host, "GET", "/v1/health", Some(&wrong), "").await;
    assert_eq!(unauthorized.status, 401);
    let authorized = request(&host, "GET", "/v1/health", Some(host.token()), "").await;
    assert_eq!(authorized.status, 200);
    let clinic = request(&host, "GET", "/v1/patients", Some(host.token()), "").await;
    assert_eq!(clinic.status, 401);
    host.shutdown().await;
}

#[tokio::test]
async fn synthetic_photo_fails_at_perceive_when_model_is_missing() {
    let directory = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start(directory.path()).await.expect("Ana süreç başlamalı.");
    let image = RgbImage::from_fn(32, 32, |x, y| Rgb([x as u8, y as u8, 128]));
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut png, ImageFormat::Png)
        .expect("Sentetik PNG bellekte oluşturulmalı.");
    png.set_position(0);
    let file_id = host
        .files()
        .put(png)
        .expect("Sentetik PNG depoya yazılmalı.");
    let body = format!(
        r#"{{"schema_version":{JOB_SCHEMA_VERSION},"quality":"fast","media":[{{"file_id":"{file_id}","kind":"photo","view":null}}]}}"#
    );
    let accepted = request(&host, "POST", "/v1/jobs", Some(host.token()), &body).await;
    assert_eq!(accepted.status, 202);
    let location = accepted.location().to_owned();
    assert!(location.starts_with("/v1/jobs/"));
    let failed = timeout(Duration::from_secs(10), async {
        loop {
            let response = request(&host, "GET", &location, Some(host.token()), "").await;
            assert_eq!(response.status, 200);
            if response.body.contains(r#""state":"failed""#) {
                break response;
            }
            assert!(!response.body.contains(r#""state":"succeeded""#));
            assert!(!response.body.contains(r#""state":"cancelled""#));
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Eksik model hatasıyla iş on saniyede sonlanmalı.");
    // Hem işin güncel aşaması hem hata aşaması Perceive olmalıdır.
    assert_eq!(failed.body.matches(r#""stage":"perceive""#).count(), 2);
    assert!(failed.body.contains(r#""code":"model_unavailable""#));
    assert!(failed.body.contains("Yüz algılama modeli yüklenemedi."));
    assert!(failed.body.contains(r#""retryable":false"#));
    assert!(failed.body.contains(r#""result":null"#));
    host.shutdown().await;
}

/// Depo dizini altında verilen koşula uyan dosyalar (alt dizinler dahil).
fn files_under(directory: &Path, matches: &dyn Fn(&str) -> bool) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).expect("Dizin okunmalı.") {
        let path = entry.expect("Dizin girdisi okunmalı.").path();
        if path.is_dir() {
            found.extend(files_under(&path, matches));
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(matches)
        {
            found.push(path);
        }
    }
    found
}

#[tokio::test]
async fn destroy_on_the_data_directory_removes_everything_the_host_wrote() {
    let directory = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start(directory.path()).await.expect("Ana süreç başlamalı.");
    let file_id = host
        .files()
        .put(Cursor::new(b"sentetik hasta verisi"))
        .expect("Sentetik veri depoya yazılmalı.");
    host.shutdown().await;
    let data = |name: &str| name.ends_with(".sqlite3") || name == file_id;
    assert_eq!(files_under(directory.path(), &data).len(), 6);
    assert!(directory.path().join("clinic.sqlite3").is_file());
    naso_store::destroy_with(directory.path(), |_| Ok(())).expect("İmha tamamlanmalı.");
    assert_eq!(
        files_under(directory.path(), &data),
        Vec::<std::path::PathBuf>::new()
    );
}

#[tokio::test]
async fn store_lock_is_released_after_shutdown() {
    let directory = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start(directory.path())
        .await
        .expect("İlk ana süreç başlamalı.");
    let original_token = host.token().to_owned();
    let file_id = host
        .files()
        .put(Cursor::new(b"sentetik kalici veri"))
        .expect("Sentetik veri depoya yazılmalı.");
    let error = start(directory.path())
        .await
        .expect_err("İkinci ana süreç aynı depoyu açamamalı.");
    assert!(matches!(error, HostError::AlreadyRunning));
    assert_eq!(error.to_string(), "Uygulama zaten açık olabilir.");
    host.shutdown().await;
    let reopened = start(directory.path())
        .await
        .expect("Kapanıştan sonra aynı depo yeniden açılmalı.");
    assert_ne!(original_token, reopened.token());
    assert_eq!(
        reopened
            .files()
            .read(&file_id)
            .expect("Kalıcı veri okunmalı."),
        b"sentetik kalici veri"
    );
    assert_eq!(
        request(&reopened, "GET", "/v1/health", Some(reopened.token()), "")
            .await
            .status,
        200
    );
    reopened.shutdown().await;
}

/// Ana süreç telefon servisini kurar ve kapanışta kalıcı depo kilidini bırakır.
#[tokio::test]
async fn link_management_is_wired_and_requires_shell_token() {
    let directory = tempfile::tempdir().unwrap();
    let host = start(directory.path()).await.unwrap();
    for (method, path) in [
        ("POST", "/v1/link/pairings"),
        ("GET", "/v1/link/devices"),
        ("GET", "/v1/link/uploads"),
        ("POST", "/v1/link/devices/missing/approve"),
        ("DELETE", "/v1/link/devices/missing"),
        ("DELETE", "/v1/link/uploads/missing"),
    ] {
        assert_eq!(request(&host, method, path, None, "").await.status, 401);
    }
    let pair = request(&host, "POST", "/v1/link/pairings", Some(host.token()), "").await;
    assert_eq!(pair.status, 200);
    assert!(pair.body.contains("nasoframe://"));
    assert!(
        pair.headers
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    let devices = request(&host, "GET", "/v1/link/devices", Some(host.token()), "").await;
    assert_eq!(devices.status, 200);
    assert_eq!(devices.body, "[]");
    host.shutdown().await;
    let store = naso_store::LinkStore::open_with_key(directory.path(), &[37; 32]).unwrap();
    assert!(store.server_identity().unwrap().is_some());
    drop(store);
    let reopened = start(directory.path()).await.unwrap();
    reopened.shutdown().await;
}
