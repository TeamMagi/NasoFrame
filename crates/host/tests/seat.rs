//! Ana bilgisayar kablolaması ile koltuk uygulamasının gerçek TLS ve HTTP üzerinden birlikte
//! çalışması (ADR 0022). `Host::start_with_link_config` koltuk yüzeyini, oturum kapısını ve
//! kapanış sırasını kurar; bu testler o kurulumu uçtan uca sınar: ana bilgisayar ile koltuk
//! ayrı veri dizinlerinde, yalnız 127.0.0.1 üzerinden ve sabitlenmiş TLS ile konuşur.
//!
//! Bütün veri sentetiktir. Belirteç, parola ve eşleştirme kodu hiçbir iddia iletisine yazılmaz;
//! başarılı (gizli değer taşıyabilen) yanıtların gövdesi iletilere girmez. Durum beklemeleri
//! uyku yerine koltuğun `watch` bildirimine bağlanır; yalnız "bir şey değişmedi" denetimi kısa
//! bir zaman penceresi kullanır.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use naso_host::{Host, HostConfig, HostError, StoreKey};
use naso_link::LinkConfig;
use naso_seat::{NoDiscovery, SeatApp, SeatConfig, SeatKey, SeatStatus};
use naso_store::{ClinicStore, FileStore, JobStore, LinkStore, SeatStore, UserStore};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

/// Her ağ adımının üst sınırı.
const STEP: Duration = Duration::from_secs(10);
/// Parola özeti (Argon2id, 19 MiB) hata ayıklama derlemesinde yavaştır; yalnız kurulum ve giriş
/// uçları bu sınırı kullanır.
const SLOW_STEP: Duration = Duration::from_secs(60);
/// "Durum değişmedi" denetiminin penceresi: yaklaşık altı yoklama turu.
const QUIET: Duration = Duration::from_millis(600);
const HOST_KEY: [u8; 32] = [37; 32];
const SEAT_KEY: [u8; 32] = [41; 32];
const USERNAME: &str = "admin";
const PASSWORD: &str = "sentetik-yonetici-parolasi";
const OFFER_PREFIX: &str = "nasoframe://pair?d=";
const PATIENT: &str =
    r#"{"full_name":"Sentetik Hasta","file_number":"SENT-001","birth_year":1990}"#;

// ---------------------------------------------------------------------------------------------
// Ana bilgisayar ve koltuk kurulumu
// ---------------------------------------------------------------------------------------------

fn host_config(directory: &Path) -> HostConfig {
    HostConfig {
        license: None,
        data_dir: directory.to_owned(),
        store_key: StoreKey::Fixed(HOST_KEY),
        // Var olan ortam kitaplığına veya gerçek modellere bağımlı değildir.
        ort_library: Some(directory.join("olmayan-ort")),
        models_root: None,
        trusted_model_keys: vec![],
    }
}

async fn start_host(directory: &Path) -> Result<Host, HostError> {
    Host::start_with_link_config(
        host_config(directory),
        LinkConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            mdns: false,
            ..Default::default()
        },
    )
    .await
}

async fn start_seat(directory: &Path) -> SeatApp {
    let mut config = SeatConfig::new(directory.to_owned(), SeatKey::Fixed(SEAT_KEY));
    config.discoverer = Arc::new(NoDiscovery);
    config.poll_interval = Duration::from_millis(100);
    // Vekil, parola özeti hesaplanan bir isteğin başlıklarını da bu süre içinde bekler.
    config.timeouts.request = SLOW_STEP;
    SeatApp::start(config)
        .await
        .expect("Koltuk uygulaması başlamalı.")
}

/// Koltuğun `watch` bildirimini bekler; uyku kullanılmaz.
async fn wait_for(seat: &SeatApp, expected: SeatStatus) {
    let mut status = seat.subscribe();
    match timeout(STEP, status.wait_for(|current| *current == expected)).await {
        Ok(Ok(_)) => {}
        Ok(Err(_)) => panic!("Koltuk durum kanalı kapandı."),
        Err(_) => panic!(
            "Koltuk {expected:?} durumuna {STEP:?} içinde ulaşmadı; son durum {:?}.",
            seat.status()
        ),
    }
}

/// Ana bilgisayar kapandıktan sonra bütün şifreli depoların kilidi açılabilir olmalıdır.
fn assert_stores_released(directory: &Path) {
    assert!(
        JobStore::open_with_key(directory, &HOST_KEY).is_ok(),
        "İş deposunun kilidi bırakılmalı."
    );
    assert!(
        FileStore::open_with_key(directory, &HOST_KEY).is_ok(),
        "Dosya deposunun kilidi bırakılmalı."
    );
    assert!(
        UserStore::open_with_key(directory, &HOST_KEY).is_ok(),
        "Kullanıcı deposunun kilidi bırakılmalı."
    );
    assert!(
        LinkStore::open_with_key(directory, &HOST_KEY).is_ok(),
        "Telefon ve koltuk deposunun kilidi bırakılmalı."
    );
    assert!(
        ClinicStore::open_with_key(directory, &HOST_KEY).is_ok(),
        "Klinik deposunun kilidi bırakılmalı."
    );
}

// ---------------------------------------------------------------------------------------------
// Ham HTTP istemcisi
// ---------------------------------------------------------------------------------------------

/// Ham HTTP yanıtı: durum, başlık metni ve (parçalıysa birleştirilmiş) gövde.
struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn parse(raw: &[u8]) -> Self {
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("HTTP başlıkları gövdeden ayrılmalı.");
        let head = String::from_utf8(raw[..split].to_vec()).expect("HTTP başlıkları UTF-8 olmalı.");
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .expect("HTTP durum kodu okunmalı.");
        let body = &raw[split + 4..];
        let chunked = head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked");
        let body = if chunked {
            dechunk(body)
        } else {
            body.to_vec()
        };
        Self {
            status,
            head,
            body: String::from_utf8(body).expect("HTTP gövdesi UTF-8 olmalı."),
        }
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("Yanıt gövdesi JSON olmalı.")
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then_some(value.trim())
        })
    }

    /// İddia iletisi için kısa özet: gizli değer taşıyabilen başarılı yanıtların gövdesi
    /// (oturum belirteci, eşleştirme bağlantısı) hiçbir zaman iletiye girmez.
    fn brief(&self) -> String {
        if self.status < 400 {
            return format!("durum {}", self.status);
        }
        let body: String = self.body.chars().take(160).collect();
        format!("durum {}, gövde: {body}", self.status)
    }
}

/// `Transfer-Encoding: chunked` gövdesini birleştirir.
fn dechunk(mut data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .expect("Parça boyu satırı bulunmalı.");
        let size_line = std::str::from_utf8(&data[..line_end]).expect("Parça boyu ASCII olmalı.");
        let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
            .expect("Parça boyu onaltılık olmalı.");
        data = &data[line_end + 2..];
        if size == 0 {
            return body;
        }
        body.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

fn expect_status(reply: &Reply, expected: u16, what: &str) {
    assert_eq!(reply.status, expected, "{what}: {}", reply.brief());
}

/// Loopback HTTP uçlarına ham TCP ile bağlanan en küçük istemci. Belirteç taşıdığı için
/// `Debug` türetmez.
#[derive(Clone)]
struct Api {
    address: String,
    token: String,
}

impl Api {
    fn new(base_url: &str, token: &str) -> Self {
        let address = base_url
            .strip_prefix("http://")
            .expect("Kök adres http:// ile başlamalı.");
        Self {
            address: address.to_owned(),
            token: token.to_owned(),
        }
    }

    fn of_host(host: &Host) -> Self {
        Self::new(host.base_url(), host.token())
    }

    fn of_seat(seat: &SeatApp) -> Self {
        Self::new(seat.base_url(), seat.token())
    }

    /// Kendi yerel kabuk belirteciyle gönderir.
    async fn send(&self, method: &str, path: &str, session: Option<&str>, body: &str) -> Reply {
        self.send_with(method, path, Some(&self.token), session, body)
            .await
    }

    async fn send_with(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        session: Option<&str>,
        body: &str,
    ) -> Reply {
        let limit = if path.ends_with("/auth/setup") || path.ends_with("/auth/login") {
            SLOW_STEP
        } else {
            STEP
        };
        let address = &self.address;
        let exchange = async {
            let mut stream = TcpStream::connect(address.as_str())
                .await
                .expect("Yerel API'ye bağlanılmalı.");
            let authorization = bearer
                .map(|token| format!("Authorization: Bearer {token}\r\n"))
                .unwrap_or_default();
            let session = session
                .map(|token| format!("X-NasoFrame-Session: {token}\r\n"))
                .unwrap_or_default();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {address}\r\n{authorization}{session}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .write_all(request.as_bytes())
                .await
                .expect("HTTP isteği gönderilmeli.");
            let mut raw = Vec::new();
            stream
                .read_to_end(&mut raw)
                .await
                .expect("HTTP yanıtı okunmalı.");
            Reply::parse(&raw)
        };
        match timeout(limit, exchange).await {
            Ok(reply) => reply,
            Err(_) => panic!("{method} {path} isteği {limit:?} içinde tamamlanmalı."),
        }
    }
}

/// Dolgusuz base64url metnini çözer (eşleştirme teklifinin `d=` değeri).
fn decode_base64url(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = 0_u32;
    let mut bits = 0_u32;
    for symbol in text.bytes() {
        let value = match symbol {
            b'A'..=b'Z' => symbol - b'A',
            b'a'..=b'z' => symbol - b'a' + 26,
            b'0'..=b'9' => symbol - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => panic!("Teklif base64url olmalı."),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push(u8::try_from((buffer >> bits) & 0xff).expect("Değer bir bayttır."));
            buffer &= (1_u32 << bits) - 1;
        }
    }
    bytes
}

/// Eşleştirme bağlantısının içindeki teklif JSON'u.
fn offer_of(uri: &str) -> Value {
    let payload = uri
        .strip_prefix(OFFER_PREFIX)
        .expect("Eşleştirme bağlantısı nasoframe://pair?d= ile başlamalı.");
    serde_json::from_slice(&decode_base64url(payload)).expect("Teklif JSON olmalı.")
}

// ---------------------------------------------------------------------------------------------
// Yönetici, eşleştirme ve onay adımları
// ---------------------------------------------------------------------------------------------

fn login_body() -> String {
    json!({ "username": USERNAME, "password": PASSWORD }).to_string()
}

fn session_of(reply: &Reply) -> String {
    reply.json()["session"]
        .as_str()
        .expect("Oturum belirteci dönmeli.")
        .to_owned()
}

/// Kurulmuş yönetici ve ana bilgisayarın yerel API'sinde açılmış (cihaza bağlı olmayan) oturumu.
struct Admin {
    api: Api,
    session: String,
}

impl Admin {
    async fn setup(host: &Host) -> Self {
        let api = Api::of_host(host);
        let body = json!({
            "username": USERNAME,
            "display_name": "Sentetik Yönetici",
            "password": PASSWORD,
        })
        .to_string();
        let created = api.send("POST", "/v1/auth/setup", None, &body).await;
        expect_status(&created, 201, "Yönetici kurulumu");
        let login = api
            .send("POST", "/v1/auth/login", None, &login_body())
            .await;
        expect_status(&login, 200, "Yönetici girişi");
        let session = session_of(&login);
        Self { api, session }
    }

    async fn send(&self, method: &str, path: &str, body: &str) -> Reply {
        self.api.send(method, path, Some(&self.session), body).await
    }
}

/// Ana bilgisayarda `kind` türünde (`seat` ya da `phone`) eşleştirme açar; bağlantıyı verir.
async fn open_pairing(admin: &Admin, kind: &str) -> String {
    let body = json!({ "kind": kind }).to_string();
    let reply = admin.send("POST", "/v1/link/pairings", &body).await;
    expect_status(&reply, 200, "Eşleştirme başlatma");
    let reply = reply.json();
    assert!(
        reply["svg"]
            .as_str()
            .is_some_and(|svg| svg.contains("<svg")),
        "Eşleştirme yanıtı QR görüntüsü taşımalı."
    );
    let uri = reply["uri"]
        .as_str()
        .expect("Eşleştirme yanıtı bağlantı taşımalı.");
    assert!(
        uri.starts_with(OFFER_PREFIX),
        "Eşleştirme bağlantısı nasoframe://pair?d= ile başlamalı."
    );
    uri.to_owned()
}

/// Koltuğun yerel `pair` ucunu çağırır.
async fn pair_request(seat: &SeatApp, uri: &str, name: &str) -> Reply {
    let body = json!({ "uri": uri, "device_name": name }).to_string();
    Api::of_seat(seat)
        .send("POST", "/seat/v1/pair", None, &body)
        .await
}

/// Ada göre bekleyen koltuğu bulur ve onaylar; cihaz kimliğini verir.
async fn approve_pending(admin: &Admin, name: &str) -> String {
    let list = admin.send("GET", "/v1/link/devices", "").await;
    expect_status(&list, 200, "Cihaz listesi");
    let list = list.json();
    let device = list
        .as_array()
        .expect("Cihaz listesi dizi olmalı.")
        .iter()
        .find(|device| device["name"] == name && device["state"] == "pending")
        .unwrap_or_else(|| panic!("Bekleyen koltuk ({name}) listede bulunmalı."));
    assert_eq!(device["kind"], "seat");
    let id = device["id"]
        .as_str()
        .expect("Cihaz kimliği dönmeli.")
        .to_owned();
    let approved = admin
        .send("POST", &format!("/v1/link/devices/{id}/approve"), "")
        .await;
    expect_status(&approved, 204, "Koltuk onayı");
    id
}

/// Eşleşmiş, onaylanmış ve `Connected` durumuna ulaşmış koltuk.
struct Joined {
    seat: SeatApp,
    /// Koltuğun yerel vekiline giden istemci.
    api: Api,
    device_id: String,
    uri: String,
}

impl Joined {
    async fn shutdown(self) {
        self.seat.shutdown().await;
    }
}

/// Koltuğu uçtan uca bağlar: eşleştirme, bekleme, yönetici onayı, `Connected`.
async fn connect_seat(admin: &Admin, directory: &Path, name: &str) -> Joined {
    let uri = open_pairing(admin, "seat").await;
    let seat = start_seat(directory).await;
    assert_eq!(seat.status(), SeatStatus::Unpaired);
    let paired = pair_request(&seat, &uri, name).await;
    expect_status(&paired, 200, "Koltuk eşleştirmesi");
    assert_eq!(paired.json()["status"], "pending");
    assert_eq!(seat.status(), SeatStatus::Pending);
    // Onaydan önce vekil ana bilgisayara istek göndermez.
    let api = Api::of_seat(&seat);
    let held = api.send("GET", "/v1/health", None, "").await;
    expect_status(&held, 403, "Onaysız koltuğun vekil isteği");
    let device_id = approve_pending(admin, name).await;
    wait_for(&seat, SeatStatus::Connected).await;
    Joined {
        seat,
        api,
        device_id,
        uri,
    }
}

// ---------------------------------------------------------------------------------------------
// Disk taraması
// ---------------------------------------------------------------------------------------------

/// Dizindeki (alt dizinler dahil) bütün dosyaların yolları.
fn files_under(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).expect("Dizin okunmalı.") {
        let path = entry.expect("Dizin girdisi okunmalı.").path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Gizli değeri düz metin olarak içeren dosyaların adları; değerin kendisi hiçbir yere yazılmaz.
fn files_containing(directory: &Path, secret: &str) -> Vec<String> {
    files_under(directory)
        .into_iter()
        .filter(|path| {
            let bytes = fs::read(path).expect("Dosya okunmalı.");
            !secret.is_empty()
                && bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes())
        })
        .map(|path| file_name(&path))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Testler
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn seat_reaches_the_clinic_through_the_real_host_wiring() {
    let host_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let seat_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start_host(host_dir.path())
        .await
        .expect("Ana bilgisayar başlamalı.");
    let admin = Admin::setup(&host).await;
    let joined = connect_seat(&admin, seat_dir.path(), "Sentetik koltuk").await;
    let proxy = &joined.api;
    let offer = offer_of(&joined.uri);
    assert_eq!(offer["v"], 2);
    assert_eq!(offer["kind"], "seat");

    // Yerel durum ucu: bağlı ve ana bilgisayarın kimliğine eşleşmiş.
    let status = proxy.send("GET", "/seat/v1/status", None, "").await;
    expect_status(&status, 200, "Koltuk durumu");
    let status = status.json();
    assert_eq!(status["status"], "connected");
    assert_eq!(status["device_name"], "Sentetik koltuk");
    assert_eq!(status["server_id"], offer["id"]);

    // Koltuk yüzeyi gerçekten kurulu: sağlık ucu koltuk protokolünü bildirir.
    let health = proxy.send("GET", "/v1/health", None, "").await;
    expect_status(&health, 200, "Koltuk üzerinden sağlık");
    let health = health.json();
    assert_eq!(health["status"], "ok");
    assert_eq!(health["api_version"], 1);
    assert_eq!(health["seat_protocol"], 1);

    // Oturumsuz kimlik durumu: kurulum bitmiş, kullanıcı yok.
    let anonymous = proxy.send("GET", "/v1/auth/status", None, "").await;
    expect_status(&anonymous, 200, "Koltuk üzerinden kimlik durumu");
    let anonymous = anonymous.json();
    assert_eq!(anonymous["setup_required"], false);
    assert!(anonymous["user"].is_null());

    // Koltukta açılan oturum cihaza bağlıdır; yanıt önbelleğe girmez.
    let login = proxy
        .send("POST", "/v1/auth/login", None, &login_body())
        .await;
    expect_status(&login, 200, "Koltuktan oturum açma");
    assert_eq!(login.header("cache-control"), Some("no-store"));
    let seat_session = session_of(&login);

    // Klinik verisi oturum ister; kullanıcı oturumu 401'i koltuğu iptal edilmiş saymaz.
    let unauthenticated = proxy.send("GET", "/v1/patients", None, "").await;
    expect_status(&unauthenticated, 401, "Oturumsuz hasta listesi");
    assert_eq!(joined.seat.status(), SeatStatus::Connected);
    let patients = proxy
        .send("GET", "/v1/patients", Some(&seat_session), "")
        .await;
    expect_status(&patients, 200, "Koltuktan hasta listesi");
    assert_eq!(patients.json(), json!([]));

    // Hasta koltuktan yazılır; tek kopya ana bilgisayardadır.
    let created = proxy
        .send("POST", "/v1/patients", Some(&seat_session), PATIENT)
        .await;
    expect_status(&created, 201, "Koltuktan hasta oluşturma");
    let patient_id = created.json()["id"]
        .as_str()
        .expect("Hasta kimliği dönmeli.")
        .to_owned();
    let patient_path = format!("/v1/patients/{patient_id}");
    let on_host = admin.send("GET", &patient_path, "").await;
    expect_status(&on_host, 200, "Ana bilgisayarda hasta kaydı");
    assert_eq!(on_host.json()["full_name"], "Sentetik Hasta");

    // Yalnız-ana-bilgisayar uçları koltuğa 404 döner; oturum geçerli olsa da.
    let export_path = format!("{patient_path}/export");
    let new_user = json!({
        "username": "yeni",
        "display_name": "Yeni Kullanıcı",
        "role": "admin",
        "password": "sentetik-yeni-parola",
    })
    .to_string();
    let setup = json!({
        "username": "yeni",
        "display_name": "Yeni Kullanıcı",
        "password": "sentetik-yeni-parola",
    })
    .to_string();
    let host_only = [
        ("GET", "/v1/users", ""),
        ("POST", "/v1/users", new_user.as_str()),
        ("DELETE", "/v1/patients/yok", ""),
        ("DELETE", patient_path.as_str(), ""),
        ("GET", export_path.as_str(), ""),
        ("POST", "/v1/auth/setup", setup.as_str()),
        ("POST", "/v1/link/pairings", r#"{"kind":"seat"}"#),
        ("GET", "/v1/link/devices", ""),
    ];
    for (method, path, body) in host_only {
        let reply = proxy.send(method, path, Some(&seat_session), body).await;
        assert_eq!(
            reply.status,
            404,
            "{method} {path} yalnız ana bilgisayara ait olmalı: {}",
            reply.brief()
        );
    }
    // Yıkıcı uç gerçekten engellendi: hasta hâlâ ana bilgisayarda.
    let still_there = admin.send("GET", &patient_path, "").await;
    expect_status(&still_there, 200, "Silme denemesinden sonra hasta kaydı");
    assert_eq!(joined.seat.status(), SeatStatus::Connected);

    // Oturum cihaza bağlıdır: koltuk oturumu yerel API'de, yerel oturum koltukta geçmez.
    let me = proxy
        .send("GET", "/v1/auth/me", Some(&seat_session), "")
        .await;
    expect_status(&me, 200, "Koltuk oturumuyla kullanıcı bilgisi");
    assert_eq!(me.json()["username"], USERNAME);
    let seat_session_on_host = admin
        .api
        .send("GET", "/v1/auth/me", Some(&seat_session), "")
        .await;
    expect_status(
        &seat_session_on_host,
        401,
        "Koltuk oturumunun yerel API'de kullanımı",
    );
    let host_session_on_seat = proxy
        .send("GET", "/v1/auth/me", Some(&admin.session), "")
        .await;
    expect_status(
        &host_session_on_seat,
        401,
        "Yerel oturumun koltukta kullanımı",
    );
    assert_eq!(joined.seat.status(), SeatStatus::Connected);

    // Yerel belirteç olmadan ya da başka belirteçle vekil de, yerel API de açılmaz.
    let no_token = proxy.send_with("GET", "/v1/health", None, None, "").await;
    expect_status(&no_token, 401, "Belirteçsiz vekil isteği");
    assert_eq!(no_token.header("www-authenticate"), Some("Bearer"));
    let host_token_on_seat = proxy
        .send_with("GET", "/v1/health", Some(host.token()), None, "")
        .await;
    expect_status(
        &host_token_on_seat,
        401,
        "Ana bilgisayar belirtecinin vekilde kullanımı",
    );
    let seat_token_on_host = admin
        .api
        .send_with("GET", "/v1/health", Some(joined.seat.token()), None, "")
        .await;
    expect_status(
        &seat_token_on_host,
        401,
        "Koltuk belirtecinin yerel API'de kullanımı",
    );
    assert_eq!(joined.seat.status(), SeatStatus::Connected);

    // Koltuk diskine yalnız şifreli eşleştirme kaydı yazılır: bağlantı, kod ve yerel belirteç
    // düz metin olarak bulunmaz.
    let payload = joined
        .uri
        .strip_prefix(OFFER_PREFIX)
        .expect("Eşleştirme bağlantısı öneki taşımalı.");
    let code = offer["code"]
        .as_str()
        .expect("Teklif eşleştirme kodu taşımalı.");
    let names: Vec<String> = files_under(seat_dir.path())
        .iter()
        .map(|path| file_name(path))
        .collect();
    assert!(
        names.iter().any(|name| name == "seat.bin"),
        "Koltuk eşleştirme kaydı diske yazılmış olmalı."
    );
    for (label, secret) in [
        ("eşleştirme bağlantısı", joined.uri.as_str()),
        ("teklif yükü", payload),
        ("eşleştirme kodu", code),
        ("yerel kabuk belirteci", joined.seat.token()),
    ] {
        assert!(
            files_containing(seat_dir.path(), secret).is_empty(),
            "Koltuk diskinde {label} düz metin olarak bulunmamalı."
        );
    }
    // Tarama yöntemi gerçekten düz metni bulabilmeli; yoksa yukarıdaki denetim boş kalırdı.
    let control = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    fs::write(
        control.path().join("kontrol.txt"),
        format!("önek {code} sonek"),
    )
    .expect("Kontrol dosyası yazılmalı.");
    assert_eq!(files_containing(control.path(), code), ["kontrol.txt"]);

    // Cihaz belirteci yalnız şifreli kayıtta durur: depo çözüldüğünde görünür, ham dosyada yok.
    // Hasta verisi (koltuktan yazılan kayıt) koltuk diskine hiç girmez.
    joined.shutdown().await;
    let store = SeatStore::open_with_key(seat_dir.path(), &SEAT_KEY)
        .expect("Koltuk deposu kapanıştan sonra açılmalı.");
    let record = store
        .load()
        .expect("Koltuk kaydı okunmalı.")
        .expect("Koltuk kaydı bulunmalı.");
    drop(store);
    let record: Value = serde_json::from_slice(&record).expect("Koltuk kaydı JSON olmalı.");
    let device_token = record["token"]
        .as_str()
        .expect("Kayıt cihaz belirteci taşımalı.");
    assert!(!device_token.is_empty());
    assert!(
        files_containing(seat_dir.path(), device_token).is_empty(),
        "Koltuk diskinde cihaz belirteci düz metin olarak bulunmamalı."
    );
    for patient_data in ["Sentetik Hasta", "SENT-001"] {
        assert!(
            files_containing(seat_dir.path(), patient_data).is_empty(),
            "Koltuk diskine hasta verisi yazılmamalı."
        );
    }

    host.shutdown().await;
}

#[tokio::test]
async fn host_shutdown_with_a_connected_seat_releases_every_store() {
    let host_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let seat_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start_host(host_dir.path())
        .await
        .expect("Ana bilgisayar başlamalı.");
    let admin = Admin::setup(&host).await;
    let joined = connect_seat(&admin, seat_dir.path(), "Sentetik koltuk").await;
    // Koltuk yüzeyi kullanılmış olsun: yönlendirici ve oturum kapısı gerçekten çalışırken kapanır.
    let health = joined.api.send("GET", "/v1/health", None, "").await;
    expect_status(&health, 200, "Koltuk üzerinden sağlık");

    // Koltuk bağlıyken kapat: koltuk yüzeyi ↔ uygulama durumu döngüsü kırılmış olmalı.
    timeout(STEP, host.shutdown())
        .await
        .expect("Ana bilgisayar kapanışı zamanında bitmeli.");
    assert_stores_released(host_dir.path());

    // Kapanmış ana bilgisayar: koltuk birkaç yoklamada ulaşılamaz görür, vekil 503 döner.
    wait_for(&joined.seat, SeatStatus::Unreachable).await;
    let unreachable = joined.api.send("GET", "/v1/health", None, "").await;
    expect_status(&unreachable, 503, "Kapanmış ana bilgisayara vekil isteği");

    // Aynı dizinde yeni ana bilgisayar açılır ve kapanır.
    let again = start_host(host_dir.path())
        .await
        .expect("Aynı dizinde yeni ana bilgisayar açılmalı (depo kilitleri bırakılmış olmalı).");
    timeout(STEP, again.shutdown())
        .await
        .expect("İkinci ana bilgisayarın kapanışı zamanında bitmeli.");
    assert_stores_released(host_dir.path());
    joined.shutdown().await;
}

#[tokio::test]
async fn revoking_the_seat_through_the_host_api_ends_the_seat_session() {
    let host_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let first_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let second_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start_host(host_dir.path())
        .await
        .expect("Ana bilgisayar başlamalı.");
    let admin = Admin::setup(&host).await;
    let first = connect_seat(&admin, first_dir.path(), "Sentetik koltuk A").await;
    // İkinci koltuk dinleyiciyi açık tutar: son cihaz iptal edilince dinleyici de kapanır ve
    // iptal edilen koltuk Revoked yerine Unreachable görürdü (telefon ağı testlerindeki gibi).
    let second = connect_seat(&admin, second_dir.path(), "Sentetik koltuk B").await;

    let revoked = admin
        .send(
            "DELETE",
            &format!("/v1/link/devices/{}", first.device_id),
            "",
        )
        .await;
    expect_status(&revoked, 204, "Koltuk iptali");
    wait_for(&first.seat, SeatStatus::Revoked).await;

    // İptal edilen koltuğun vekili ana bilgisayara hiç gitmez.
    let after = first.api.send("GET", "/v1/health", None, "").await;
    expect_status(&after, 403, "İptal edilmiş koltuğun vekil isteği");

    // Revoked kalıcıdır: yoklamalar sürerken durum bir daha değişmez.
    let mut status = first.seat.subscribe();
    assert!(
        timeout(QUIET, status.changed()).await.is_err(),
        "Revoked durumu yoklamalarla değişmemeli."
    );
    assert_eq!(first.seat.status(), SeatStatus::Revoked);

    // İptal yalnız o cihazı etkiler.
    assert_eq!(second.seat.status(), SeatStatus::Connected);
    let health = second.api.send("GET", "/v1/health", None, "").await;
    expect_status(&health, 200, "Diğer koltuğun sağlık isteği");
    let devices = admin.send("GET", "/v1/link/devices", "").await;
    expect_status(&devices, 200, "Cihaz listesi");
    let devices = devices.json();
    let devices = devices.as_array().expect("Cihaz listesi dizi olmalı.");
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["name"], "Sentetik koltuk B");

    first.shutdown().await;
    second.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_phone_pairing_still_works_next_to_the_seat_surface() {
    let host_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let seat_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let stranger_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start_host(host_dir.path())
        .await
        .expect("Ana bilgisayar başlamalı.");
    let admin = Admin::setup(&host).await;
    let joined = connect_seat(&admin, seat_dir.path(), "Sentetik koltuk").await;

    // Koltuk teklifi v2 ve tür taşır; telefon teklifi bugünkü v1 biçimindedir.
    let seat_offer = offer_of(&joined.uri);
    assert_eq!(seat_offer["v"], 2);
    assert_eq!(seat_offer["kind"], "seat");
    let stale_seat_uri = open_pairing(&admin, "seat").await;
    let phone_uri = open_pairing(&admin, "phone").await;
    let phone_offer = offer_of(&phone_uri);
    assert_eq!(phone_offer["v"], 1);
    assert!(
        phone_offer.get("kind").is_none(),
        "Telefon teklifi tür taşımamalı (mobil uygulama v1 biçimi)."
    );
    assert_eq!(phone_offer["id"], seat_offer["id"]);
    assert_eq!(phone_offer["spki"], seat_offer["spki"]);

    // Bağlı koltuk telefon eşleştirmesinden etkilenmez.
    assert_eq!(joined.seat.status(), SeatStatus::Connected);
    let health = joined.api.send("GET", "/v1/health", None, "").await;
    expect_status(
        &health,
        200,
        "Telefon eşleştirmesi açıkken koltuk sağlık isteği",
    );

    // Telefon teklifi koltuk olarak eşleştirilemez: yerel olarak reddedilir, kod tüketilmez.
    let stranger = start_seat(stranger_dir.path()).await;
    let wrong_kind = pair_request(&stranger, &phone_uri, "Sentetik koltuk 2").await;
    expect_status(&wrong_kind, 400, "Telefon teklifiyle koltuk eşleştirmesi");
    assert_eq!(stranger.status(), SeatStatus::Unpaired);

    // Tek eşleştirme yuvası: telefon teklifi açılınca önceki koltuk kodu geçersiz olur.
    let replaced = pair_request(&stranger, &stale_seat_uri, "Sentetik koltuk 2").await;
    expect_status(&replaced, 403, "İptal edilmiş koltuk koduyla eşleştirme");
    assert_eq!(stranger.status(), SeatStatus::Unpaired);
    let devices = admin.send("GET", "/v1/link/devices", "").await;
    expect_status(&devices, 200, "Cihaz listesi");
    assert_eq!(
        devices
            .json()
            .as_array()
            .expect("Cihaz listesi dizi olmalı.")
            .len(),
        1
    );

    stranger.shutdown().await;
    joined.shutdown().await;
    host.shutdown().await;
}

/// Koltuk yükleme uçları ana bilgisayarda kurulan oturum kapısından geçer (`set_session_gate`).
#[tokio::test]
async fn seat_uploads_are_gated_by_the_device_bound_session_through_the_real_host() {
    let host_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let seat_dir = tempfile::tempdir().expect("Geçici dizin oluşturulmalı.");
    let host = start_host(host_dir.path())
        .await
        .expect("Ana bilgisayar başlamalı.");
    let admin = Admin::setup(&host).await;
    let joined = connect_seat(&admin, seat_dir.path(), "Sentetik koltuk").await;
    let proxy = &joined.api;
    let login = proxy
        .send("POST", "/v1/auth/login", None, &login_body())
        .await;
    expect_status(&login, 200, "Koltuktan oturum açma");
    let seat_session = session_of(&login);
    let upload = json!({
        "schema_version": 1,
        "capture_id": "11111111111111111111111111111111",
        "kind": "photo",
        "view": null,
        "size": 8,
        "sha256": "ab".repeat(32),
    })
    .to_string();

    // Oturum yok ya da başka cihaza ait: 401. Kullanıcı oturumu eksikliği cihaz belirtecinin
    // iptali sayılmaz; koltuk bağlı kalır.
    let missing = proxy.send("POST", "/link/v1/uploads", None, &upload).await;
    expect_status(&missing, 401, "Oturumsuz koltuk yüklemesi");
    assert_eq!(joined.seat.status(), SeatStatus::Connected);
    let foreign = proxy
        .send("POST", "/link/v1/uploads", Some(&admin.session), &upload)
        .await;
    expect_status(
        &foreign,
        401,
        "Cihaza bağlı olmayan oturumla koltuk yüklemesi",
    );
    assert_eq!(joined.seat.status(), SeatStatus::Connected);

    // Koltuğa bağlı oturumla yükleme açılır ve iptal edilir.
    let created = proxy
        .send("POST", "/link/v1/uploads", Some(&seat_session), &upload)
        .await;
    expect_status(&created, 200, "Koltuk oturumuyla yükleme");
    let created = created.json();
    assert_eq!(created["offset"], 0);
    let upload_id = created["upload_id"]
        .as_str()
        .expect("Yükleme kimliği dönmeli.")
        .to_owned();
    let cancelled = proxy
        .send(
            "DELETE",
            &format!("/link/v1/uploads/{upload_id}"),
            Some(&seat_session),
            "",
        )
        .await;
    expect_status(&cancelled, 204, "Yüklemenin iptali");
    assert_eq!(joined.seat.status(), SeatStatus::Connected);

    joined.shutdown().await;
    host.shutdown().await;
}
