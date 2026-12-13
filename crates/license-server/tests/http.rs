//! Süreç içi HTTP testleri: gerçek yönlendirici, dosya tabanlı depo, yalnız sentetik veri.

use std::{net::SocketAddr, path::PathBuf};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_license::{
    ActivateRequest, DeactivateRequest, InstallKey, LicenseClaims, LicenseKey, RefreshRequest,
    SigningKey, verify_license,
};
use naso_license_server::{AppState, Database, Error, LicenseSummary, router};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const DAY: i64 = 86_400;
/// Gerçek saate bağlı olmayan, uzak gelecekteki sabit sunucu zamanı.
const NOW: i64 = 4_000_000_000;

const ACTIVATE: &str = "/v1/activate";
const REFRESH: &str = "/v1/refresh";
const DEACTIVATE: &str = "/v1/deactivate";

fn at_start() -> i64 {
    NOW
}

fn five_days_later() -> i64 {
    NOW + 5 * DAY
}

fn just_before_expiry() -> i64 {
    NOW + 10 * DAY - 1
}

fn at_expiry() -> i64 {
    NOW + 10 * DAY
}

struct Fixture {
    _directory: tempfile::TempDir,
    path: PathBuf,
    signing_key: String,
    public_key: String,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let key = SigningKey::generate().unwrap();
        Self {
            path: directory.path().join("licenses.sqlite"),
            signing_key: key.to_hex().to_string(),
            public_key: key.public_key_hex(),
            _directory: directory,
        }
    }

    /// Yönetim komutları gibi aynı dosyaya ayrı bağlantı açar.
    fn database(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn app(&self, clock: fn() -> i64) -> Router {
        let key = SigningKey::from_hex(&self.signing_key).unwrap();
        router(AppState::new(self.database(), key).with_clock(clock))
    }

    fn license(&self, seats: u32, days: i64) -> (String, LicenseKey) {
        self.database()
            .create_license("Sentetik Klinik", seats, NOW + days * DAY)
            .unwrap()
    }

    fn summary(&self) -> LicenseSummary {
        self.database().list().unwrap().remove(0)
    }

    fn claims(&self, reply: &Reply) -> LicenseClaims {
        assert_eq!(reply.status, StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
        verify_license(body["token"].as_str().unwrap(), &self.public_key).unwrap()
    }

    /// Kurulumun ilk ve son görülme zamanı.
    fn seen(&self, install: &InstallKey) -> (i64, i64) {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .query_row(
                "SELECT first_seen, last_seen FROM activations WHERE install_public_key = ?1",
                [install.public_key_hex()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    Reply {
        status,
        headers,
        body: body.to_vec(),
    }
}

fn raw(path: &str, content_type: &str, body: Vec<u8>) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap()
}

async fn post(app: &Router, path: &str, body: &impl Serialize) -> Reply {
    let body = serde_json::to_vec(body).unwrap();
    send(app, raw(path, "application/json", body)).await
}

fn install() -> InstallKey {
    InstallKey::generate().unwrap()
}

fn activation(key: &LicenseKey, install: &InstallKey, timestamp: i64) -> ActivateRequest {
    ActivateRequest::new(key.clone(), "0.1.0", timestamp, install)
}

/// Hata gövdesi sözleşmeye uyar ve bütün ret nedenlerinde aynı iletiyi taşır.
fn assert_failure(reply: &Reply, status: StatusCode, code: ErrorCode) {
    assert_eq!(reply.status, status);
    let info: ErrorInfo = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(info.code, code);
    assert_eq!(info.message, "Lisans işlemi yapılamadı.");
    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Yönetim komutlarının gösterdiği kurulum kimliği.
fn short_id(install: &InstallKey) -> String {
    Sha256::digest(install.public_key_hex().as_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[tokio::test]
async fn etkinlestirme_sunucu_imzali_belirtec_dondurur() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(2, 365);
    let install = install();

    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &install, NOW),
    )
    .await;

    assert_eq!(reply.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        fixture.claims(&reply),
        LicenseClaims {
            schema_version: 1,
            license_id: id,
            install_public_key: install.public_key_hex(),
            clinic_name: "Sentetik Klinik".into(),
            seats: 2,
            issued_at: NOW,
            expires_at: NOW + 365 * DAY,
            offline_until: NOW + 30 * DAY,
        }
    );
}

#[tokio::test]
async fn cevrimdisi_sure_lisans_bitisini_asmaz() {
    let fixture = Fixture::new();
    let (_, key) = fixture.license(1, 10);

    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &install(), NOW),
    )
    .await;

    let claims = fixture.claims(&reply);
    assert_eq!(claims.offline_until, NOW + 10 * DAY);
    assert_eq!(claims.expires_at, NOW + 10 * DAY);
}

#[tokio::test]
async fn ayni_kurulum_koltuk_artirmaz_ve_sinir_asilinca_409() {
    let fixture = Fixture::new();
    let (_, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let first = install();

    for timestamp in [NOW, NOW + 1] {
        let reply = post(&app, ACTIVATE, &activation(&key, &first, timestamp)).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(fixture.summary().active_seats, 1);
    }

    let reply = post(&app, ACTIVATE, &activation(&key, &install(), NOW)).await;
    assert_failure(&reply, StatusCode::CONFLICT, ErrorCode::Conflict);
    assert_eq!(fixture.summary().active_seats, 1);
}

#[tokio::test]
async fn yenileme_yeni_belirtec_verir_ve_son_gorulmeyi_gunceller() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 365);
    let install = install();
    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &install, NOW),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let request = RefreshRequest::new(&id, five_days_later(), &install);
    let reply = post(&fixture.app(five_days_later), REFRESH, &request).await;

    let claims = fixture.claims(&reply);
    assert_eq!(claims.license_id, id);
    assert_eq!(claims.issued_at, NOW + 5 * DAY);
    assert_eq!(claims.offline_until, NOW + 35 * DAY);
    assert_eq!(fixture.seen(&install), (NOW, NOW + 5 * DAY));
}

#[tokio::test]
async fn devre_disi_birakma_koltugu_bosaltir() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let (first, second) = (install(), install());
    let reply = post(&app, ACTIVATE, &activation(&key, &first, NOW)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let reply = post(&app, ACTIVATE, &activation(&key, &second, NOW)).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);

    let request = DeactivateRequest::new(&id, NOW, &first);
    let reply = post(&app, DEACTIVATE, &request).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(reply.body.is_empty());
    assert_eq!(fixture.summary().active_seats, 0);

    let reply = post(&app, ACTIVATE, &activation(&key, &second, NOW + 1)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let request = RefreshRequest::new(&id, NOW, &first);
    let reply = post(&app, REFRESH, &request).await;
    assert_failure(&reply, StatusCode::NOT_FOUND, ErrorCode::NotFound);
    let request = DeactivateRequest::new(&id, NOW + 1, &first);
    let reply = post(&app, DEACTIVATE, &request).await;
    assert_failure(&reply, StatusCode::NOT_FOUND, ErrorCode::NotFound);
}

#[tokio::test]
async fn birakilan_kurulum_yenileyemez_ve_koltuk_bosalir() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let (lost, replacement) = (install(), install());
    let original = activation(&key, &lost, NOW);
    let reply = post(&app, ACTIVATE, &original).await;
    assert_eq!(reply.status, StatusCode::OK);
    let admin = fixture.database();

    assert!(admin.release(&id, &short_id(&lost)).unwrap());

    assert_eq!(fixture.summary().active_seats, 0);
    let request = RefreshRequest::new(&id, NOW, &lost);
    let reply = post(&app, REFRESH, &request).await;
    assert_failure(&reply, StatusCode::NOT_FOUND, ErrorCode::NotFound);
    // Yakalanmış eski istek bırakılan koltuğu geri alamaz.
    let reply = post(&app, ACTIVATE, &original).await;
    assert_failure(&reply, StatusCode::TOO_EARLY, ErrorCode::Conflict);
    assert_eq!(fixture.summary().active_seats, 0);

    // Boşalan koltuk yedek bilgisayara gider; doluyken eskisi dönemez.
    let reply = post(&app, ACTIVATE, &activation(&key, &replacement, NOW)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let returning = activation(&key, &lost, NOW + 1);
    let reply = post(&app, ACTIVATE, &returning).await;
    assert_failure(&reply, StatusCode::CONFLICT, ErrorCode::Conflict);
    // Koltuk açılınca aynı kurulum anahtarı yeniden etkinleşir.
    assert!(admin.release(&id, &short_id(&replacement)).unwrap());
    let reply = post(&app, ACTIVATE, &returning).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(fixture.summary().active_seats, 1);
}

#[tokio::test]
async fn kurulum_listesi_yalniz_etkinleri_verir_ve_birakma_hedeflidir() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(2, 365);
    let (unrelated, _) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let (first, second) = (install(), install());
    for install in [&first, &second] {
        let reply = post(&app, ACTIVATE, &activation(&key, install, NOW)).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    let request = RefreshRequest::new(&id, five_days_later(), &first);
    let reply = post(&fixture.app(five_days_later), REFRESH, &request).await;
    assert_eq!(reply.status, StatusCode::OK);
    let admin = fixture.database();
    let listed = |license: &str| {
        let installations = admin.installations(license).unwrap().unwrap();
        let mut rows: Vec<_> = installations
            .into_iter()
            .map(|item| (item.id, item.first_seen, item.last_seen))
            .collect();
        rows.sort();
        rows
    };
    let mut expected = vec![
        (short_id(&first), NOW, NOW + 5 * DAY),
        (short_id(&second), NOW, NOW),
    ];
    expected.sort();
    assert_eq!(listed(&id), expected);
    assert!(listed(&unrelated).is_empty());
    assert!(admin.installations("yok").unwrap().is_none());

    // Başka lisans, bilinmeyen kimlik ya da bilinmeyen lisans hiçbir kurulumu bırakmaz.
    assert!(!admin.release(&unrelated, &short_id(&first)).unwrap());
    assert!(!admin.release(&id, "0000000000000000").unwrap());
    assert!(!admin.release("yok", &short_id(&first)).unwrap());
    assert_eq!(listed(&id), expected);

    assert!(admin.release(&id, &short_id(&first)).unwrap());
    assert!(!admin.release(&id, &short_id(&first)).unwrap());
    assert_eq!(listed(&id), [(short_id(&second), NOW, NOW)]);
    let request = RefreshRequest::new(&id, NOW, &second);
    let reply = post(&app, REFRESH, &request).await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn iptal_edilen_lisans_403() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(2, 365);
    let app = fixture.app(at_start);
    let member = install();
    let reply = post(&app, ACTIVATE, &activation(&key, &member, NOW)).await;
    assert_eq!(reply.status, StatusCode::OK);

    // İptal ayrı bağlantıdan yapılır; sunucu yeniden başlatılmadan görür.
    assert!(fixture.database().revoke(&id).unwrap());

    let replies = [
        post(&app, ACTIVATE, &activation(&key, &member, NOW + 1)).await,
        post(&app, ACTIVATE, &activation(&key, &install(), NOW)).await,
        post(&app, REFRESH, &RefreshRequest::new(&id, NOW, &member)).await,
        post(&app, DEACTIVATE, &DeactivateRequest::new(&id, NOW, &member)).await,
    ];
    for reply in &replies {
        assert_failure(reply, StatusCode::FORBIDDEN, ErrorCode::InvalidInput);
    }
    assert!(fixture.summary().revoked);
}

#[tokio::test]
async fn suresi_dolan_lisans_403() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(2, 10);
    let member = install();
    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &member, NOW),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let request = RefreshRequest::new(&id, just_before_expiry(), &member);
    let reply = post(&fixture.app(just_before_expiry), REFRESH, &request).await;
    assert_eq!(fixture.claims(&reply).offline_until, at_expiry());

    // Bitiş anının kendisi geçerli sayılmaz.
    let app = fixture.app(at_expiry);
    let now = at_expiry();
    let replies = [
        post(&app, ACTIVATE, &activation(&key, &install(), now)).await,
        post(&app, REFRESH, &RefreshRequest::new(&id, now, &member)).await,
        post(&app, DEACTIVATE, &DeactivateRequest::new(&id, now, &member)).await,
    ];
    for reply in &replies {
        assert_failure(reply, StatusCode::FORBIDDEN, ErrorCode::InvalidInput);
    }
}

#[tokio::test]
async fn uye_olmayan_kurulum_lisans_durumunu_ogrenemez() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 10);
    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &install(), NOW),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(fixture.database().revoke(&id).unwrap());
    let stranger = install();

    for clock in [at_start as fn() -> i64, at_expiry] {
        let app = fixture.app(clock);
        let now = clock();
        let replies = [
            post(&app, REFRESH, &RefreshRequest::new(&id, now, &stranger)).await,
            post(
                &app,
                DEACTIVATE,
                &DeactivateRequest::new(&id, now, &stranger),
            )
            .await,
        ];
        for reply in &replies {
            assert_failure(reply, StatusCode::NOT_FOUND, ErrorCode::NotFound);
        }
    }
}

#[tokio::test]
async fn bilinmeyen_anahtar_ve_kimlik_404() {
    let fixture = Fixture::new();
    let app = fixture.app(at_start);
    let install = install();
    let key = LicenseKey::generate().unwrap();
    let id = "0".repeat(64);

    let replies = [
        post(&app, ACTIVATE, &activation(&key, &install, NOW)).await,
        post(&app, REFRESH, &RefreshRequest::new(&id, NOW, &install)).await,
        post(
            &app,
            DEACTIVATE,
            &DeactivateRequest::new(&id, NOW, &install),
        )
        .await,
    ];

    for reply in &replies {
        assert_failure(reply, StatusCode::NOT_FOUND, ErrorCode::NotFound);
    }
}

#[tokio::test]
async fn bozuk_imza_ve_degistirilmis_alan_401() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(2, 365);
    let app = fixture.app(at_start);
    let (member, other) = (install(), install());
    let reply = post(&app, ACTIVATE, &activation(&key, &member, NOW)).await;
    assert_eq!(reply.status, StatusCode::OK);

    let mut broken = activation(&key, &other, NOW);
    let last = broken.signature.pop().unwrap();
    broken.signature.push(if last == '0' { '1' } else { '0' });
    let mut version_changed = activation(&key, &other, NOW);
    version_changed.app_version = "9.9.9".into();
    let mut key_changed = activation(&key, &other, NOW);
    key_changed.license_key = LicenseKey::generate().unwrap();
    let mut install_changed = activation(&key, &other, NOW);
    install_changed.install_public_key = member.public_key_hex();
    for request in [broken, version_changed, key_changed, install_changed] {
        let reply = post(&app, ACTIVATE, &request).await;
        assert_failure(&reply, StatusCode::UNAUTHORIZED, ErrorCode::InvalidInput);
    }

    // Yenileme imzası devre dışı bırakma için kullanılamaz.
    let signed = RefreshRequest::new(&id, NOW, &member);
    let crossed = DeactivateRequest {
        schema_version: signed.schema_version,
        license_id: signed.license_id,
        install_public_key: signed.install_public_key,
        timestamp: signed.timestamp,
        signature: signed.signature,
    };
    let reply = post(&app, DEACTIVATE, &crossed).await;
    assert_failure(&reply, StatusCode::UNAUTHORIZED, ErrorCode::InvalidInput);
    let mut unsupported = RefreshRequest::new(&id, NOW, &member);
    unsupported.schema_version = 2;
    let reply = post(&app, REFRESH, &unsupported).await;
    assert_failure(&reply, StatusCode::UNAUTHORIZED, ErrorCode::InvalidInput);

    assert_eq!(fixture.summary().active_seats, 1);
}

#[tokio::test]
async fn zaman_penceresi_disindaki_istek_401() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let install = install();

    for timestamp in [NOW - 601, NOW + 601] {
        let replies = [
            post(&app, ACTIVATE, &activation(&key, &install, timestamp)).await,
            post(
                &app,
                REFRESH,
                &RefreshRequest::new(&id, timestamp, &install),
            )
            .await,
            post(
                &app,
                DEACTIVATE,
                &DeactivateRequest::new(&id, timestamp, &install),
            )
            .await,
        ];
        for reply in &replies {
            assert_failure(reply, StatusCode::UNAUTHORIZED, ErrorCode::InvalidInput);
        }
    }
    assert_eq!(fixture.summary().active_seats, 0);

    for timestamp in [NOW - 600, NOW + 600] {
        let reply = post(&app, ACTIVATE, &activation(&key, &install, timestamp)).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn tekrarlanan_istek_425_ve_bosalan_koltugu_geri_alamaz() {
    let fixture = Fixture::new();
    let (id, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let install = install();
    let activate = activation(&key, &install, NOW);
    let refresh = RefreshRequest::new(&id, NOW, &install);

    assert_eq!(post(&app, ACTIVATE, &activate).await.status, StatusCode::OK);
    assert_eq!(post(&app, REFRESH, &refresh).await.status, StatusCode::OK);
    for reply in [
        post(&app, ACTIVATE, &activate).await,
        post(&app, REFRESH, &refresh).await,
    ] {
        assert_failure(&reply, StatusCode::TOO_EARLY, ErrorCode::Conflict);
    }

    let request = DeactivateRequest::new(&id, NOW, &install);
    let reply = post(&app, DEACTIVATE, &request).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    // Yakalanmış etkinleştirme isteği, sunucu yeniden başlasa da koltuğu geri alamaz.
    for app in [app, fixture.app(at_start)] {
        let reply = post(&app, ACTIVATE, &activate).await;
        assert_failure(&reply, StatusCode::TOO_EARLY, ErrorCode::Conflict);
    }
    assert_eq!(fixture.summary().active_seats, 0);
}

#[tokio::test]
async fn eszamanli_etkinlestirme_koltuk_sinirini_asmaz() {
    let fixture = Fixture::new();
    let (_, key) = fixture.license(2, 365);
    // İki ayrı bağlantı: yalnız süreç içi kilit değil, SQLite kilidi de sınanır.
    let apps = [fixture.app(at_start), fixture.app(at_start)];

    let tasks: Vec<_> = (0..8)
        .map(|index| {
            let app = apps[index % apps.len()].clone();
            let request = activation(&key, &install(), NOW);
            tokio::spawn(async move { post(&app, ACTIVATE, &request).await.status })
        })
        .collect();
    let mut statuses = Vec::new();
    for task in tasks {
        statuses.push(task.await.unwrap());
    }

    let count = |wanted| statuses.iter().filter(|status| **status == wanted).count();
    assert_eq!(count(StatusCode::OK), 2, "{statuses:?}");
    assert_eq!(count(StatusCode::CONFLICT), 6, "{statuses:?}");
    assert_eq!(fixture.summary().active_seats, 2);
}

#[tokio::test]
async fn govde_siniri_ve_bicim_hatalari_anahtari_yansitmaz() {
    let fixture = Fixture::new();
    let (_, key) = fixture.license(1, 365);
    let app = fixture.app(at_start);
    let valid = serde_json::to_value(activation(&key, &install(), NOW)).unwrap();
    let mut unknown_field = valid.clone();
    unknown_field["extra"] = 1.into();
    let mut wrong_type = valid.clone();
    wrong_type["timestamp"] = key.expose().as_str().into();
    let valid = serde_json::to_vec(&valid).unwrap();
    let mut oversized = valid.clone();
    oversized.resize(8193, b' ');

    for (content_type, body, status) in [
        ("application/json", oversized, StatusCode::PAYLOAD_TOO_LARGE),
        ("application/json", b"{".to_vec(), StatusCode::BAD_REQUEST),
        (
            "application/json",
            serde_json::to_vec(&unknown_field).unwrap(),
            StatusCode::BAD_REQUEST,
        ),
        (
            "application/json",
            serde_json::to_vec(&wrong_type).unwrap(),
            StatusCode::BAD_REQUEST,
        ),
        ("text/plain", valid, StatusCode::UNSUPPORTED_MEDIA_TYPE),
    ] {
        let reply = send(&app, raw(ACTIVATE, content_type, body)).await;
        assert_failure(&reply, status, ErrorCode::InvalidInput);
        assert!(!contains(&reply.body, key.expose().as_bytes()));
    }
    assert_eq!(fixture.summary().active_seats, 0);
}

#[tokio::test]
async fn kaynak_basina_dakikada_60_istek_siniri() {
    let fixture = Fixture::new();
    let app = fixture.app(at_start);
    let request = |address: Option<[u8; 4]>| {
        let mut request = raw(REFRESH, "application/json", b"{}".to_vec());
        if let Some(address) = address {
            let address = SocketAddr::from((address, 50_000));
            request.extensions_mut().insert(ConnectInfo(address));
        }
        request
    };

    for _ in 0..60 {
        let reply = send(&app, request(None)).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    }
    // Bağlantı bilgisi olmayan çağrılar loopback kotasını paylaşır.
    for address in [None, Some([127, 0, 0, 1])] {
        let reply = send(&app, request(address)).await;
        assert_failure(
            &reply,
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::InvalidInput,
        );
        assert_eq!(reply.headers[header::RETRY_AFTER], "60");
    }
    let reply = send(&app, request(Some([192, 0, 2, 1]))).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn depo_lisans_anahtarinin_kendisini_tutmaz() {
    let fixture = Fixture::new();
    let (_, key) = fixture.license(1, 365);
    let reply = post(
        &fixture.app(at_start),
        ACTIVATE,
        &activation(&key, &install(), NOW),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let stored = std::fs::read(&fixture.path).unwrap();
    let secret = key.expose();
    let digits = secret.replace('-', "");
    assert!(!contains(&stored, secret.as_bytes()));
    assert!(!contains(&stored, &digits.as_bytes()[2..]));
    assert!(contains(&stored, &key.sha256_digest()));
    let digest: String = key
        .sha256_digest()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(fixture.summary().key_digest, digest);
}

#[test]
fn gecersiz_lisans_alanlari_reddedilir() {
    let database = Database::in_memory().unwrap();
    for (clinic, seats, expires_at) in [
        ("", 1, NOW),
        ("   ", 1, NOW),
        ("Klinik\n", 1, NOW),
        ("Klinik\u{9b}31m", 1, NOW),
        (&"k".repeat(257), 1, NOW),
        ("Klinik", 0, NOW),
        ("Klinik", 1, 1),
    ] {
        let result = database.create_license(clinic, seats, expires_at);
        assert!(matches!(result, Err(Error::InvalidInput)), "{clinic:?}");
    }
    assert!(database.list().unwrap().is_empty());
    assert!(!database.revoke("yok").unwrap());
}
