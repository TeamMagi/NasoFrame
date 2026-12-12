//! 127.0.0.1 üzerinde gerçek TLS ile uçtan uca protokol testleri. Bütün veri sentetiktir;
//! sabit kapı ve mDNS kullanılmaz.

use std::{
    io,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use data_encoding::{BASE64, BASE64URL_NOPAD};
use naso_link::{Clock, DevicePlatform, DeviceState, LinkConfig, LinkService};
use naso_store::{FileStore, LinkStore};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const KEY: [u8; 32] = [5; 32];
const START: u64 = 1_800_000_000;
const DAY: u64 = 24 * 60 * 60;
const WRONG_CODE: &str = "00000000000000000000000000000000";
const ME: &str = "/link/v1/me";
const PAIR: &str = "/link/v1/pair";
const UPLOADS: &str = "/link/v1/uploads";

struct TestClock(AtomicU64);

impl TestClock {
    fn advance(&self, seconds: u64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn config(clock: &Arc<TestClock>) -> LinkConfig {
    LinkConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        mdns: false,
        clock: clock.clone(),
        ..LinkConfig::default()
    }
}

async fn open(directory: &Path, config: LinkConfig) -> LinkService {
    let store = LinkStore::open_with_key(directory, &KEY).unwrap();
    let files = Arc::new(FileStore::open_with_key(directory, &KEY).unwrap());
    LinkService::open(store, files, config).await.unwrap()
}

async fn start() -> (tempfile::TempDir, Arc<TestClock>, LinkService) {
    let directory = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let service = open(directory.path(), config(&clock)).await;
    (directory, clock, service)
}

/// Telefon gibi yalnız QR'daki açık anahtar parmak izine güvenen doğrulayıcı.
#[derive(Debug)]
struct PinnedKey {
    spki: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedKey {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let certificate = webpki::EndEntityCert::try_from(end_entity)
            .map_err(|_| rustls::Error::General("sertifika okunamadı".into()))?;
        let spki = BASE64.encode(&Sha256::digest(certificate.subject_public_key_info()));
        if spki != self.spki {
            return Err(rustls::Error::General("parmak izi uyuşmuyor".into()));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("yalnız TLS 1.3".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

struct Reply {
    status: u16,
    /// Küçük harfe çevrilmiş durum satırı ve başlıklar.
    head: String,
    body: Value,
}

impl Reply {
    fn parse(data: &[u8]) -> Option<Self> {
        let (head, body) = std::str::from_utf8(data).ok()?.split_once("\r\n\r\n")?;
        let status = head.split(' ').nth(1)?.parse().ok()?;
        let head = head.to_ascii_lowercase();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))?
            .trim()
            .parse()
            .ok()?;
        let body = body.get(..length)?;
        Some(Self {
            status,
            body: serde_json::from_str(body).unwrap_or_default(),
            head,
        })
    }

    fn text(&self, field: &str) -> &str {
        self.body[field].as_str().unwrap()
    }
}

async fn read_reply(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Reply> {
    let mut data = Vec::new();
    let mut chunk = [0; 4096];
    let read = async {
        loop {
            if let Some(reply) = Reply::parse(&data) {
                return Ok(reply);
            }
            let count = stream.read(&mut chunk).await?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            data.extend_from_slice(&chunk[..count]);
        }
    };
    timeout(Duration::from_secs(5), read).await?
}

/// Sunucunun bağlantıyı yanıtsız kapattığını doğrular.
async fn assert_closed(stream: &mut (impl AsyncRead + Unpin)) {
    let mut chunk = [0; 64];
    let result = timeout(Duration::from_secs(5), stream.read(&mut chunk))
        .await
        .expect("sunucu bağlantıyı kapatmadı");
    assert!(matches!(result, Ok(0) | Err(_)));
}

async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    method: &str,
    path: &str,
    token: Option<&str>,
    content_type: &str,
    body: &str,
) -> io::Result<Reply> {
    let authorization = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: nasoframe\r\n{authorization}Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    read_reply(stream).await
}

struct Phone {
    address: SocketAddr,
    spki: String,
}

impl Phone {
    async fn connect(&self) -> io::Result<TlsStream<TcpStream>> {
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let verifier = PinnedKey {
            spki: self.spki.clone(),
            algorithms: provider.signature_verification_algorithms,
        };
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        let tcp = TcpStream::connect(self.address).await?;
        let name = ServerName::from(self.address.ip());
        let handshake = TlsConnector::from(Arc::new(config)).connect(name, tcp);
        timeout(Duration::from_secs(5), handshake).await?
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        content_type: &str,
        body: &str,
    ) -> Reply {
        let mut stream = self.connect().await.unwrap();
        exchange(&mut stream, method, path, token, content_type, body)
            .await
            .unwrap()
    }

    async fn request(&self, method: &str, path: &str, token: Option<&str>) -> Reply {
        self.send(method, path, token, "application/json", "").await
    }

    async fn me(&self, token: &str) -> Reply {
        self.request("GET", ME, Some(token)).await
    }

    async fn pair(&self, code: &str) -> Reply {
        let body = serde_json::json!({
            "code": code,
            "device_name": "Sentetik telefon",
            "platform": "ios",
        });
        self.send("POST", PAIR, None, "application/json", &body.to_string())
            .await
    }
}

/// QR URI'sinin içindeki JSON.
fn offer(uri: &str) -> Value {
    let data = uri.strip_prefix("nasoframe://pair?d=").unwrap();
    serde_json::from_slice(&BASE64URL_NOPAD.decode(data.as_bytes()).unwrap()).unwrap()
}

/// Yeni eşleştirme açar ve telefonun QR'dan öğrendiklerini döndürür.
async fn invite(service: &LinkService) -> (Phone, String) {
    let offer = offer(&service.start_pairing().await.unwrap().payload_uri);
    let phone = Phone {
        address: SocketAddr::new(
            offer["addrs"][0].as_str().unwrap().parse().unwrap(),
            u16::try_from(offer["port"].as_u64().unwrap()).unwrap(),
        ),
        spki: offer["spki"].as_str().unwrap().to_owned(),
    };
    (phone, offer["code"].as_str().unwrap().to_owned())
}

struct Member {
    phone: Phone,
    id: String,
    token: String,
}

/// Onay bekleyen yeni cihaz.
async fn enroll(service: &LinkService) -> Member {
    let (phone, code) = invite(service).await;
    let reply = phone.pair(&code).await;
    assert_eq!(reply.status, 200);
    Member {
        id: reply.text("device_id").to_owned(),
        token: reply.text("token").to_owned(),
        phone,
    }
}

/// Eşleşip onaylanmış yeni cihaz.
async fn join(service: &LinkService) -> Member {
    let member = enroll(service).await;
    service.approve(&member.id).await.unwrap();
    member
}

/// Gözetim döngüsünün gereksiz dinleyiciyi kapatmasını bekler.
async fn wait_until_closed(service: &LinkService) {
    let started = Instant::now();
    while service.local_addr().await.is_some() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "dinleyici açık kaldı"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn pairing_approval_and_revocation() {
    let (_directory, _clock, service) = start().await;
    assert!(service.local_addr().await.is_none());

    let ticket = service.start_pairing().await.unwrap();
    let payload = offer(&ticket.payload_uri);
    let address = service.local_addr().await.unwrap();
    assert_eq!(payload["v"], 1);
    assert_eq!(payload["id"], service.server_id());
    assert_eq!(payload["port"], address.port());
    assert_eq!(payload["addrs"], serde_json::json!(["127.0.0.1"]));
    assert_eq!(payload["spki"], service.spki_fingerprint());
    assert_eq!(payload["code"].as_str().unwrap().len(), 32);
    assert_eq!(payload["exp"], START + 300);
    assert_eq!(ticket.expires_at, START + 300);
    assert!(ticket.svg.contains("<svg"));
    let code = payload["code"].as_str().unwrap();
    let phone = Phone {
        address,
        spki: service.spki_fingerprint().to_owned(),
    };

    // Başka anahtarı sabitlemiş istemci bağlanamaz.
    let stranger = Phone {
        address,
        spki: BASE64.encode(&[0; 32]),
    };
    assert!(stranger.connect().await.is_err());

    for (method, path) in [
        ("GET", ME),
        ("POST", ME),
        ("GET", PAIR),
        ("DELETE", PAIR),
        ("GET", UPLOADS),
        ("POST", UPLOADS),
        ("GET", "/"),
    ] {
        let reply = phone.request(method, path, None).await;
        assert_eq!(reply.status, 401, "{method} {path}");
        assert!(reply.head.contains("www-authenticate: bearer"));
    }
    assert_eq!(phone.me(&"a".repeat(64)).await.status, 401);
    assert_eq!(phone.pair(WRONG_CODE).await.status, 401);

    let paired = phone.pair(code).await;
    assert_eq!(paired.status, 200);
    assert_eq!(paired.text("state"), "pending");
    assert_eq!(paired.text("server_id"), service.server_id());
    assert_eq!(paired.text("device_id").len(), 32);
    assert_eq!(paired.text("token").len(), 64);
    assert!(paired.head.contains("cache-control: no-store"));
    assert!(!paired.head.contains("access-control-"));
    let id = paired.text("device_id");
    let token = paired.text("token");
    assert_eq!(phone.pair(code).await.status, 401);

    let me = phone.me(token).await;
    assert_eq!((me.status, me.text("state")), (200, "pending"));
    assert_eq!(me.text("device_id"), id);
    for (method, path) in [("GET", UPLOADS), ("POST", ME), ("GET", PAIR), ("GET", "/")] {
        let reply = phone.request(method, path, Some(token)).await;
        assert_eq!(reply.status, 403, "{method} {path}");
    }
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, id);
    assert_eq!(devices[0].name, "Sentetik telefon");
    assert_eq!(devices[0].platform, DevicePlatform::Ios);
    assert_eq!(devices[0].state, DeviceState::Pending);
    assert_eq!(devices[0].address, Some(address.ip()));

    service.approve(id).await.unwrap();
    let me = phone.me(token).await;
    assert_eq!((me.status, me.text("state")), (200, "active"));
    for (method, path) in [("GET", UPLOADS), ("POST", ME), ("GET", PAIR)] {
        let reply = phone.request(method, path, Some(token)).await;
        assert_eq!(reply.status, 404, "{method} {path}");
    }

    // İkinci cihaz, ilki iptal edildiğinde dinleyiciyi açık tutar.
    let second = join(&service).await;
    let mut open_connection = phone.connect().await.unwrap();
    let json = "application/json";
    let before = exchange(&mut open_connection, "GET", ME, Some(token), json, "").await;
    assert_eq!(before.unwrap().status, 200);
    service.revoke(id).await.unwrap();
    let after = exchange(&mut open_connection, "GET", ME, Some(token), json, "").await;
    assert_eq!(after.unwrap().status, 401);
    assert_eq!(phone.me(token).await.status, 401);
    assert_eq!(second.phone.me(&second.token).await.status, 200);
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, second.id);

    service.revoke(&second.id).await.unwrap();
    assert!(service.local_addr().await.is_none());
    assert!(second.phone.connect().await.is_err());
    service.shutdown().await;
}

#[tokio::test]
async fn codes_and_unapproved_devices_expire() {
    let (_directory, clock, service) = start().await;
    let first = join(&service).await;

    let (phone, code) = invite(&service).await;
    clock.advance(300);
    assert_eq!(phone.pair(&code).await.status, 401);

    let waiting = enroll(&service).await;
    clock.advance(599);
    let me = waiting.phone.me(&waiting.token).await;
    assert_eq!((me.status, me.text("state")), (200, "pending"));
    clock.advance(1);
    assert_eq!(waiting.phone.me(&waiting.token).await.status, 401);
    assert!(service.approve(&waiting.id).await.is_err());
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, first.id);
    service.shutdown().await;
}

#[tokio::test]
async fn listener_runs_only_while_it_is_needed() {
    let (_directory, clock, service) = start().await;
    invite(&service).await;
    assert!(service.local_addr().await.is_some());
    clock.advance(300);
    wait_until_closed(&service).await;

    // Kodun süresi geçse de onay bekleyen telefon durumunu sorabilir.
    let waiting = enroll(&service).await;
    clock.advance(301);
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(waiting.phone.me(&waiting.token).await.status, 200);
    clock.advance(300);
    wait_until_closed(&service).await;
    assert!(service.devices().await.unwrap().is_empty());
    service.shutdown().await;
}

#[tokio::test]
async fn unused_device_is_rejected_after_90_days() {
    let (_directory, clock, service) = start().await;
    let used = join(&service).await;
    let unused = join(&service).await;

    clock.advance(89 * DAY);
    assert_eq!(used.phone.me(&used.token).await.status, 200);
    assert_eq!(unused.phone.me(&unused.token).await.status, 200);
    for device in service.devices().await.unwrap() {
        assert_eq!(device.created_at, START);
        assert_eq!(device.last_seen_at, START + 89 * DAY);
    }

    clock.advance(89 * DAY);
    assert_eq!(used.phone.me(&used.token).await.status, 200);
    clock.advance(DAY);
    assert_eq!(unused.phone.me(&unused.token).await.status, 401);
    assert_eq!(used.phone.me(&used.token).await.status, 200);
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, used.id);
    service.shutdown().await;
}

#[tokio::test]
async fn restart_keeps_identity_and_devices() {
    let (directory, clock, service) = start().await;
    let mut member = join(&service).await;
    let id = service.server_id().to_owned();
    let spki = service.spki_fingerprint().to_owned();
    service.shutdown().await;
    assert!(service.local_addr().await.is_none());
    drop(service);

    let service = open(directory.path(), config(&clock)).await;
    assert_eq!(service.server_id(), id);
    assert_eq!(service.spki_fingerprint(), spki);
    // Kayıtlı etkin cihaz olduğu için eşleştirme açmadan dinler.
    member.phone.address = service.local_addr().await.unwrap();
    let me = member.phone.me(&member.token).await;
    assert_eq!((me.status, me.text("state")), (200, "active"));
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, member.id);
    service.shutdown().await;
}

#[tokio::test]
async fn rate_limit_slows_attempts_without_cancelling_the_code() {
    let (_directory, clock, service) = start().await;
    let (phone, code) = invite(&service).await;
    for _ in 0..5 {
        assert_eq!(phone.pair(WRONG_CODE).await.status, 401);
    }
    let limited = phone.pair(WRONG_CODE).await;
    assert_eq!(limited.status, 429);
    assert!(limited.head.contains("retry-after: 60"));
    assert_eq!(limited.body["retryable"], true);
    assert_eq!(phone.pair(&code).await.status, 429);
    clock.advance(60);
    assert_eq!(phone.pair(&code).await.status, 200);
    service.shutdown().await;
}

#[tokio::test]
async fn bad_pair_requests_do_not_consume_the_code() {
    let (_directory, clock, service) = start().await;
    let (phone, code) = invite(&service).await;
    let body = |name: &str, platform: &str| {
        serde_json::json!({"code": code, "device_name": name, "platform": platform}).to_string()
    };
    let json = "application/json";
    let cases = [
        ("text/plain", body("Sentetik", "ios"), 415),
        (json, "{".to_owned(), 400),
        (json, serde_json::json!({"code": code}).to_string(), 422),
        (json, body("Sentetik", "windows"), 422),
        (json, body("", "ios"), 400),
        (json, body("   ", "android"), 400),
        (json, body(&"ğ".repeat(65), "ios"), 400),
        (json, body("iki\nsatır", "ios"), 400),
        (json, body(&"a".repeat(17 * 1024), "ios"), 413),
    ];
    for (index, (content_type, body, status)) in cases.iter().enumerate() {
        // Kaynak başına deneme sınırına takılmamak için yeni pencereye geçilir.
        if index % 4 == 3 {
            clock.advance(60);
        }
        let reply = phone.send("POST", PAIR, None, content_type, body).await;
        assert_eq!(reply.status, *status, "{index}");
    }
    assert!(service.devices().await.unwrap().is_empty());
    clock.advance(60);
    assert_eq!(phone.pair(&code).await.status, 200);
    service.shutdown().await;
}

#[tokio::test]
async fn slow_and_oversized_clients_are_dropped() {
    let directory = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let limit = Duration::from_millis(300);
    let service = open(
        directory.path(),
        LinkConfig {
            tls_timeout: limit,
            header_timeout: limit,
            body_timeout: limit,
            ..config(&clock)
        },
    )
    .await;
    let (phone, _) = invite(&service).await;

    // El sıkışmayan bağlantı.
    let mut silent = TcpStream::connect(phone.address).await.unwrap();
    assert_closed(&mut silent).await;

    // Yarım kalan başlık.
    let mut stream = phone.connect().await.unwrap();
    stream
        .write_all(b"GET /link/v1/me HTTP/1.1\r\nHost:")
        .await
        .unwrap();
    stream.flush().await.unwrap();
    assert_closed(&mut stream).await;

    // Yarım kalan gövde.
    let mut stream = phone.connect().await.unwrap();
    stream
        .write_all(b"POST /link/v1/pair HTTP/1.1\r\nHost: nasoframe\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{\"code\":")
        .await
        .unwrap();
    stream.flush().await.unwrap();
    let reply = read_reply(&mut stream).await.unwrap();
    assert_eq!(reply.status, 408);
    assert_eq!(reply.body["code"], "timeout");

    // Sınırı aşan başlık: 431 ya da bağlantının kesilmesi.
    let mut stream = phone.connect().await.unwrap();
    let request = format!(
        "GET /link/v1/me HTTP/1.1\r\nX-Sentetik: {}\r\n\r\n",
        "a".repeat(32 * 1024)
    );
    let _ = stream.write_all(request.as_bytes()).await;
    let _ = stream.flush().await;
    if let Ok(reply) = read_reply(&mut stream).await {
        assert_eq!(reply.status, 431);
    }
    service.shutdown().await;
}

#[tokio::test]
async fn concurrent_connections_are_limited() {
    let directory = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let service = open(
        directory.path(),
        LinkConfig {
            max_connections: 1,
            ..config(&clock)
        },
    )
    .await;
    let (phone, _) = invite(&service).await;

    let held = phone.connect().await.unwrap();
    assert!(phone.connect().await.is_err());
    drop(held);
    let started = Instant::now();
    while phone.connect().await.is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "izin bırakılmadı"
        );
        sleep(Duration::from_millis(20)).await;
    }
    service.shutdown().await;
}
