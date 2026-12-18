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

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER};
use naso_link::{
    Clock, DeviceKind, DevicePlatform, DeviceState, LinkConfig, LinkError, LinkService,
};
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
        if status == 204 {
            return Some(Self {
                status,
                head,
                body: Value::Null,
            });
        }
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

    async fn pair_as(&self, code: &str, kind: &str, platform: &str) -> Reply {
        let body = serde_json::json!({
            "code": code,
            "device_name": "Sentetik cihaz",
            "platform": platform,
            "kind": kind,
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
    invite_kind(service, DeviceKind::Phone, None).await
}

/// Belirtilen tür ve koltuk sınırıyla eşleştirme açar.
async fn invite_kind(
    service: &LinkService,
    kind: DeviceKind,
    seat_limit: Option<usize>,
) -> (Phone, String) {
    let ticket = service.start_pairing(kind, seat_limit).await.unwrap();
    let offer = offer(&ticket.payload_uri);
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

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nsynthetic capture";

fn upload_request(capture: &str, kind: &str, size: u64, digest: &[u8]) -> Value {
    serde_json::json!({
        "schema_version": 1, "capture_id": capture, "kind": kind,
        "view": null, "size": size, "sha256": HEXLOWER.encode(digest),
    })
}

impl Member {
    async fn create(&self, body: &Value) -> Reply {
        self.phone
            .send(
                "POST",
                UPLOADS,
                Some(&self.token),
                "application/json",
                &body.to_string(),
            )
            .await
    }

    async fn upload(&self, capture: &str, data: &[u8]) -> Reply {
        self.create(&upload_request(
            capture,
            "photo",
            data.len() as u64,
            &Sha256::digest(data),
        ))
        .await
    }

    async fn status(&self, id: &str) -> Reply {
        self.phone
            .request("GET", &format!("{UPLOADS}/{id}"), Some(&self.token))
            .await
    }

    async fn patch(&self, id: &str, offset: u64, data: &[u8]) -> Reply {
        let mut stream = self.phone.connect().await.unwrap();
        let head = format!(
            "PATCH {UPLOADS}/{id} HTTP/1.1\r\nHost: nasoframe\r\nAuthorization: Bearer {}\r\nUpload-Offset: {offset}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
            self.token,
            data.len(),
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        // Sınırı aşan Content-Length sunucu gövdeyi okumadan reddedebilir.
        let _ = stream.write_all(data).await;
        let _ = stream.flush().await;
        read_reply(&mut stream).await.unwrap()
    }

    async fn cancel(&self, id: &str) -> Reply {
        self.phone
            .request("DELETE", &format!("{UPLOADS}/{id}"), Some(&self.token))
            .await
    }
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

/// Onay bekleyen sentetik Windows koltuğu oluşturur.
async fn enroll_seat(service: &LinkService, seat_limit: Option<usize>) -> Member {
    let (phone, code) = invite_kind(service, DeviceKind::Seat, seat_limit).await;
    let reply = phone.pair_as(&code, "seat", "windows").await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.text("kind"), "seat");
    assert_eq!(reply.text("state"), "pending");
    Member {
        id: reply.text("device_id").to_owned(),
        token: reply.text("token").to_owned(),
        phone,
    }
}

/// Eşleşip onaylanmış yeni cihaz.
async fn join(service: &LinkService) -> Member {
    let member = enroll(service).await;
    service.approve(&member.id, None).await.unwrap();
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
async fn auth_failures_block_valid_tokens_until_the_window_resets_but_not_pairing() {
    let (_directory, clock, service) = start().await;
    let member = join(&service).await;
    // Tek TLS bağlantısı kullanmak bağlantı kapatma zamanlamasını testten ayırır.
    let mut stream = member.phone.connect().await.unwrap();
    for _ in 0..30 {
        let reply = exchange(
            &mut stream,
            "GET",
            ME,
            Some("yanlis-belirtec"),
            "application/json",
            "",
        )
        .await
        .unwrap();
        assert_eq!(reply.status, 401);
    }
    let reply = exchange(
        &mut stream,
        "GET",
        ME,
        Some(&member.token),
        "application/json",
        "",
    )
    .await
    .unwrap();
    assert_eq!(reply.status, 429);
    assert!(reply.head.lines().any(|line| line == "retry-after: 60"));

    // Engellenmiş kaynak yeni bir telefonu yine kendi eşleştirme sınırıyla kaydedebilir.
    let second = enroll(&service).await;
    assert_eq!(second.phone.me(&second.token).await.status, 429);
    clock.advance(60);
    assert_eq!(member.phone.me(&member.token).await.status, 200);
    service.shutdown().await;
}

#[tokio::test]
async fn missing_malformed_and_duplicate_authorization_headers_count_as_failures() {
    let directory = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let service = open(
        directory.path(),
        LinkConfig {
            auth_failures_per_minute: 3,
            ..config(&clock)
        },
    )
    .await;
    let member = join(&service).await;
    let mut stream = member.phone.connect().await.unwrap();
    for authorization in [
        String::new(),
        "Authorization: Basic bozuk\r\n".to_owned(),
        format!(
            "Authorization: Bearer {}\r\nAuthorization: Bearer {}\r\n",
            member.token, member.token
        ),
    ] {
        let request = format!(
            "GET {ME} HTTP/1.1\r\nHost: nasoframe\r\n{authorization}Content-Length: 0\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        assert_eq!(read_reply(&mut stream).await.unwrap().status, 401);
    }
    assert_eq!(member.phone.me(&member.token).await.status, 429);
    service.shutdown().await;
}

#[tokio::test]
async fn valid_tokens_and_pending_responses_do_not_count_as_auth_failures() {
    let (_directory, _clock, service) = start().await;
    let member = enroll(&service).await;
    let mut stream = member.phone.connect().await.unwrap();
    for _ in 0..100 {
        let reply = exchange(
            &mut stream,
            "GET",
            ME,
            Some(&member.token),
            "application/json",
            "",
        )
        .await
        .unwrap();
        assert_eq!(reply.status, 200);
        let pending = exchange(
            &mut stream,
            "GET",
            UPLOADS,
            Some(&member.token),
            "application/json",
            "",
        )
        .await
        .unwrap();
        assert_eq!(pending.status, 403);
    }
    assert_eq!(member.phone.me("yanlis-belirtec").await.status, 401);
    service.shutdown().await;
}

#[tokio::test]
async fn pairing_approval_and_revocation() {
    let (_directory, _clock, service) = start().await;
    assert!(service.local_addr().await.is_none());

    let ticket = service
        .start_pairing(DeviceKind::Phone, None)
        .await
        .unwrap();
    let payload = offer(&ticket.payload_uri);
    let address = service.local_addr().await.unwrap();
    assert_eq!(payload["v"], 1);
    assert!(payload.get("kind").is_none());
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

    service.approve(id, None).await.unwrap();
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
    assert!(service.approve(&waiting.id, None).await.is_err());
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
async fn seat_offer_pairing_and_approval_preserve_kind() {
    let (_directory, _clock, service) = start().await;
    let ticket = service.start_pairing(DeviceKind::Seat, None).await.unwrap();
    let payload = offer(&ticket.payload_uri);
    assert_eq!(payload["v"], 2);
    assert_eq!(payload["kind"], "seat");

    let seat = enroll_seat(&service, None).await;
    let me = seat.phone.me(&seat.token).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.text("kind"), "seat");
    assert_eq!(me.text("state"), "pending");
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].kind, DeviceKind::Seat);
    assert_eq!(devices[0].platform, DevicePlatform::Windows);

    service.approve(&seat.id, None).await.unwrap();
    let me = seat.phone.me(&seat.token).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.text("kind"), "seat");
    assert_eq!(me.text("state"), "active");
    service.shutdown().await;
}

#[tokio::test]
async fn mismatched_kinds_do_not_consume_pairing_codes() {
    let (_directory, _clock, service) = start().await;
    let (phone, code) = invite(&service).await;
    let mismatch = phone.pair_as(&code, "seat", "windows").await;
    assert_eq!(mismatch.status, 401);
    assert_eq!(
        mismatch.text("message"),
        "Eşleştirme kodu geçersiz ya da süresi dolmuş."
    );
    let paired = phone.pair(&code).await;
    assert_eq!(paired.status, 200);
    assert_eq!(paired.text("kind"), "phone");

    let (seat, code) = invite_kind(&service, DeviceKind::Seat, None).await;
    let mismatch = seat.pair(&code).await;
    assert_eq!(mismatch.status, 401);
    assert_eq!(
        mismatch.text("message"),
        "Eşleştirme kodu geçersiz ya da süresi dolmuş."
    );
    let paired = seat.pair_as(&code, "seat", "macos").await;
    assert_eq!(paired.status, 200);
    assert_eq!(paired.text("kind"), "seat");
    service.shutdown().await;
}

#[tokio::test]
async fn inconsistent_seat_platform_does_not_consume_pairing_code() {
    let (_directory, _clock, service) = start().await;
    let (seat, code) = invite_kind(&service, DeviceKind::Seat, None).await;
    let invalid = seat.pair_as(&code, "seat", "ios").await;
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.text("message"), "Geçersiz eşleştirme isteği.");
    assert_eq!(seat.pair_as(&code, "seat", "windows").await.status, 200);
    service.shutdown().await;
}

#[tokio::test]
async fn seat_limits_count_pending_devices_and_recheck_approval() {
    let (_directory, _clock, service) = start().await;
    let (phone, phone_code) = invite(&service).await;
    assert!(matches!(
        service.start_pairing(DeviceKind::Seat, Some(0)).await,
        Err(LinkError::SeatLimit)
    ));
    // Reddedilen başlangıç önceki telefon kodunu geçersiz kılmaz.
    let paired = phone.pair(&phone_code).await;
    assert_eq!(paired.status, 200);
    let phone_id = paired.text("device_id");

    let first = enroll_seat(&service, Some(1)).await;
    assert!(matches!(
        service.start_pairing(DeviceKind::Seat, Some(1)).await,
        Err(LinkError::SeatLimit)
    ));
    // Sınırsız teklif ile ikinci bekleyen koltuk, onay anındaki sınırı sınar.
    let second = enroll_seat(&service, None).await;
    service.approve(&first.id, Some(1)).await.unwrap();
    assert!(matches!(
        service.approve(&second.id, Some(1)).await,
        Err(LinkError::SeatLimit)
    ));
    let me = second.phone.me(&second.token).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.text("state"), "pending");
    let devices = service.devices().await.unwrap();
    assert_eq!(
        devices
            .iter()
            .find(|device| device.id == second.id)
            .unwrap()
            .state,
        DeviceState::Pending
    );
    service.approve(phone_id, Some(0)).await.unwrap();
    let me = phone.me(paired.text("token")).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.text("state"), "active");
    assert_eq!(me.text("kind"), "phone");
    // Koltuk dolu olsa da telefon teklifi açılabilir.
    service
        .start_pairing(DeviceKind::Phone, Some(0))
        .await
        .unwrap();
    service.shutdown().await;
}

#[tokio::test]
async fn seat_expires_after_31_idle_days_while_phone_remains_valid() {
    let (_directory, clock, service) = start().await;
    let phone = join(&service).await;
    let seat = enroll_seat(&service, None).await;
    service.approve(&seat.id, None).await.unwrap();

    clock.advance(31 * DAY);
    assert_eq!(seat.phone.me(&seat.token).await.status, 401);
    assert_eq!(phone.phone.me(&phone.token).await.status, 200);
    let devices = service.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, phone.id);
    assert_eq!(devices[0].kind, DeviceKind::Phone);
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
        (json, body("Sentetik", "windows"), 400),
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

#[tokio::test]
async fn interrupted_upload_resumes_after_restart_and_keeps_exact_bytes() {
    let (directory, clock, service) = start().await;
    let mut data = PNG.to_vec();
    data.resize(4 * 1024 * 1024 + 4, 42);
    let mut member = join(&service).await;
    let created = member.upload("resume", data.as_slice()).await;
    assert_eq!(created.status, 200);
    assert_eq!(created.body["chunk_size"], 4 * 1024 * 1024);
    let id = created.text("upload_id").to_owned();
    assert_eq!(
        member.patch(&id, 0, &data.as_slice()[..4]).await.body["offset"],
        4
    );

    // Kopan HTTP gövdesi tam parça olarak kayda girmemelidir.
    let mut interrupted = member.phone.connect().await.unwrap();
    let head = format!(
        "PATCH {UPLOADS}/{id} HTTP/1.1\r\nHost: nasoframe\r\nAuthorization: Bearer {}\r\nUpload-Offset: 4\r\nContent-Length: 10\r\n\r\nab",
        member.token,
    );
    interrupted.write_all(head.as_bytes()).await.unwrap();
    interrupted.flush().await.unwrap();
    drop(interrupted);
    assert_eq!(member.status(&id).await.body["offset"], 4);
    service.shutdown().await;
    drop(service);

    let service = open(directory.path(), config(&clock)).await;
    member.phone.address = service.local_addr().await.unwrap();
    let repeated = member.upload("resume", data.as_slice()).await;
    assert_eq!(repeated.text("upload_id"), id);
    assert_eq!(repeated.body["offset"], 4);
    let wrong = member.patch(&id, 0, b"x").await;
    assert_eq!(wrong.status, 409);
    assert_eq!(wrong.body["offset"], 4);
    let finished = member.patch(&id, 4, &data.as_slice()[4..]).await;
    assert_eq!(finished.status, 200);
    assert_eq!(finished.text("state"), "complete");
    assert_eq!(finished.body["offset"], data.len());
    assert_eq!(member.cancel(&id).await.status, 409);
    let uploads = service.uploads().await.unwrap();
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].id, id);
    assert_eq!(uploads[0].capture_id, "resume");
    assert_eq!(uploads[0].device_name.as_deref(), Some("Sentetik telefon"));
    let file = uploads[0].file_id.clone();
    assert!(service.mark_bound(&file).await.unwrap());
    assert!(service.mark_bound(&file).await.unwrap());
    assert!(!service.mark_bound(&"a".repeat(32)).await.unwrap());
    assert!(service.uploads().await.unwrap()[0].bound);
    assert_eq!(member.status(&id).await.text("state"), "complete");
    assert!(service.delete_upload(&id).await.is_err());
    assert_eq!(member.status(&id).await.status, 200);
    service.shutdown().await;
    drop(service);

    let files = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    // İşe bağlanan yükleme ve dosyası masaüstü silme isteğinden sonra korunur.
    assert_eq!(files.read(&file).unwrap(), data.as_slice());
}

#[tokio::test]
async fn upload_ownership_idempotency_and_chunk_limits() {
    let (_directory, _clock, service) = start().await;
    let first = join(&service).await;
    let second = join(&service).await;
    let created = first.upload("ownership", PNG).await;
    let id = created.text("upload_id");
    assert_eq!(second.status(id).await.status, 404);
    assert_eq!(second.patch(id, 0, b"x").await.status, 404);
    assert_eq!(second.cancel(id).await.status, 404);
    assert_eq!(first.upload("ownership", PNG).await.text("upload_id"), id);
    let mut changed = upload_request("ownership", "photo", PNG.len() as u64, &Sha256::digest(PNG));
    changed["view"] = serde_json::json!("front");
    assert_eq!(first.create(&changed).await.status, 409);
    changed["view"] = Value::Null;
    changed["kind"] = serde_json::json!("video");
    assert_eq!(first.create(&changed).await.status, 409);
    assert_eq!(first.patch(id, 0, b"").await.status, 400);
    assert_eq!(
        first.patch(id, 0, &vec![0; PNG.len() + 1]).await.status,
        413
    );
    assert_eq!(
        first
            .patch(id, 0, &vec![0; 4 * 1024 * 1024 + 1])
            .await
            .status,
        413
    );
    assert_eq!(first.status(id).await.body["offset"], 0);
    assert_eq!(first.cancel(id).await.status, 204);
    assert_eq!(first.status(id).await.status, 404);
    service.shutdown().await;
}

#[tokio::test]
async fn wrong_digest_and_signature_fail_without_completed_files() {
    let (directory, _clock, service) = start().await;
    let member = join(&service).await;
    for (capture, bytes, digest) in [
        ("digest", PNG, [0; 32]),
        (
            "signature",
            b"not an image".as_slice(),
            Sha256::digest(b"not an image").into(),
        ),
    ] {
        let created = member
            .create(&upload_request(
                capture,
                "photo",
                bytes.len() as u64,
                &digest,
            ))
            .await;
        assert_eq!(created.status, 200);
        let id = created.text("upload_id");
        let finished = member.patch(id, 0, bytes).await;
        assert_eq!(finished.status, 200);
        assert_eq!(finished.text("state"), "failed");
        assert_eq!(member.status(id).await.text("state"), "failed");
        assert_eq!(member.patch(id, bytes.len() as u64, b"x").await.status, 409);
    }
    assert!(service.uploads().await.unwrap().is_empty());
    service.shutdown().await;
    drop(service);
    let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    for upload in store.uploads().unwrap() {
        assert!(upload.chunk_file_ids.is_empty());
        assert!(upload.file_id.is_none());
    }
    assert_eq!(
        std::fs::read_dir(directory.path().join("blobs"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn upload_quotas_are_reserved_at_creation_and_released_on_delete() {
    let (_directory, _clock, service) = start().await;
    let member = join(&service).await;
    let digest = Sha256::digest(PNG);
    assert_eq!(
        member
            .create(&upload_request("zero", "photo", 0, &digest))
            .await
            .status,
        400
    );
    assert_eq!(
        member
            .create(&upload_request("huge-photo", "photo", u64::MAX, &digest))
            .await
            .status,
        413
    );
    assert_eq!(
        member
            .create(&upload_request(
                "huge-video",
                "video",
                2 * 1024 * 1024 * 1024 + 1,
                &digest
            ))
            .await
            .status,
        413
    );
    let mut ids = Vec::new();
    for index in 0..15 {
        let reply = member.upload(&format!("quota-{index}"), PNG).await;
        assert_eq!(reply.status, 200);
        ids.push(reply.text("upload_id").to_owned());
    }
    let (left, right) = tokio::join!(
        member.upload("quota-left", PNG),
        member.upload("quota-right", PNG)
    );
    assert!(matches!(
        (left.status, right.status),
        (200, 429) | (429, 200)
    ));
    let accepted = if left.status == 200 { left } else { right };
    ids.push(accepted.text("upload_id").to_owned());
    assert_eq!(member.upload("too-many", PNG).await.status, 429);
    // Yeniden deneme, kota doluyken de aynı kaydı bulur.
    assert_eq!(
        member.upload("quota-0", PNG).await.text("upload_id"),
        ids[0]
    );
    for id in ids {
        assert_eq!(member.cancel(&id).await.status, 204);
    }
    for index in 0..10 {
        let reply = member
            .create(&upload_request(
                &format!("global-{index}"),
                "video",
                2 * 1024 * 1024 * 1024,
                &digest,
            ))
            .await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["offset"], 0);
        assert_eq!(reply.text("state"), "active");
    }
    assert_eq!(member.upload("global-full", PNG).await.status, 507);
    service.shutdown().await;
}

#[tokio::test]
async fn revocation_during_a_stalled_chunk_removes_partial_data() {
    let (directory, _clock, service) = start().await;
    let member = join(&service).await;
    let keep_alive = join(&service).await;
    let created = member.upload("revoked", PNG).await;
    let id = created.text("upload_id");
    assert_eq!(member.patch(id, 0, &PNG[..4]).await.status, 200);
    let mut stream = member.phone.connect().await.unwrap();
    // Aynı bağlantının önceki isteği yetkiliydi; ikinci isteğin gövdesi bekletilir.
    assert_eq!(
        exchange(
            &mut stream,
            "GET",
            ME,
            Some(&member.token),
            "application/json",
            ""
        )
        .await
        .unwrap()
        .status,
        200
    );
    let head = format!(
        "PATCH {UPLOADS}/{id} HTTP/1.1\r\nHost: nasoframe\r\nAuthorization: Bearer {}\r\nUpload-Offset: 4\r\nContent-Length: {}\r\n\r\n",
        member.token,
        PNG.len() - 4,
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    sleep(Duration::from_millis(50)).await;
    service.revoke(&member.id).await.unwrap();
    stream.write_all(&PNG[4..]).await.unwrap();
    stream.flush().await.unwrap();
    assert_eq!(read_reply(&mut stream).await.unwrap().status, 401);
    assert_eq!(keep_alive.status(id).await.status, 404);
    assert!(service.uploads().await.unwrap().is_empty());
    service.shutdown().await;
    drop(service);
    let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(store.upload(id).unwrap().is_none());
    assert_eq!(
        std::fs::read_dir(directory.path().join("blobs"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn stale_partial_and_unbound_completed_uploads_expire_but_bound_files_survive() {
    let (directory, clock, service) = start().await;
    let member = join(&service).await;
    let partial = member.upload("expires-partial", PNG).await;
    let partial_id = partial.text("upload_id");
    assert_eq!(member.patch(partial_id, 0, &PNG[..4]).await.status, 200);
    let completed = member.upload("expires-complete", PNG).await;
    let complete_id = completed.text("upload_id");
    assert_eq!(
        member.patch(complete_id, 0, PNG).await.text("state"),
        "complete"
    );
    let bound = member.upload("keeps-bound", PNG).await;
    let bound_id = bound.text("upload_id");
    assert_eq!(
        member.patch(bound_id, 0, PNG).await.text("state"),
        "complete"
    );
    let uploads = service.uploads().await.unwrap();
    let bound_file = uploads
        .iter()
        .find(|upload| upload.id == bound_id)
        .unwrap()
        .file_id
        .clone();
    let complete_file = uploads
        .iter()
        .find(|upload| upload.id == complete_id)
        .unwrap()
        .file_id
        .clone();
    assert!(service.mark_bound(&bound_file).await.unwrap());

    clock.advance(DAY - 1);
    assert_eq!(member.status(partial_id).await.status, 200);
    clock.advance(1);
    let started = Instant::now();
    while member.status(partial_id).await.status != 404 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "yarım yükleme temizlenmedi"
        );
        sleep(Duration::from_millis(50)).await;
    }
    clock.advance(29 * DAY - 1);
    assert_eq!(member.status(complete_id).await.status, 200);
    clock.advance(1);
    let started = Instant::now();
    while member.status(complete_id).await.status != 404 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "tamamlanmış yükleme temizlenmedi"
        );
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(member.status(bound_id).await.text("state"), "complete");
    service.shutdown().await;
    drop(service);
    let files = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(files.read(&bound_file).unwrap(), PNG);
    assert!(matches!(
        files.read(&complete_file),
        Err(naso_store::StoreError::NotFound)
    ));
    assert_eq!(
        std::fs::read_dir(directory.path().join("blobs"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn a_timed_out_chunk_never_advances_the_offset() {
    let directory = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let service = open(
        directory.path(),
        LinkConfig {
            chunk_timeout: Duration::from_millis(100),
            ..config(&clock)
        },
    )
    .await;
    let member = join(&service).await;
    let created = member.upload("timeout", PNG).await;
    let id = created.text("upload_id");
    let mut stream = member.phone.connect().await.unwrap();
    let head = format!(
        "PATCH {UPLOADS}/{id} HTTP/1.1\r\nHost: nasoframe\r\nAuthorization: Bearer {}\r\nUpload-Offset: 0\r\nContent-Length: {}\r\n\r\na",
        member.token,
        PNG.len(),
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    assert_eq!(read_reply(&mut stream).await.unwrap().status, 408);
    assert_eq!(member.status(id).await.body["offset"], 0);
    assert_eq!(member.patch(id, 0, PNG).await.text("state"), "complete");
    service.shutdown().await;
}

#[tokio::test]
async fn failed_records_are_bounded_and_oldest_is_evicted() {
    let (directory, clock, service) = start().await;
    let member = join(&service).await;
    let mut first = String::new();
    for index in 0..33 {
        let created = member.upload(&format!("failed-{index}"), b"invalid").await;
        assert_eq!(created.status, 200);
        let id = created.text("upload_id");
        if index == 0 {
            first = id.to_owned();
        }
        assert_eq!(
            member.patch(id, 0, b"invalid").await.text("state"),
            "failed"
        );
        clock.advance(1);
    }
    assert_eq!(member.status(&first).await.status, 404);
    service.shutdown().await;
    drop(service);
    let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.uploads().unwrap().len(), 32);
}

#[tokio::test]
async fn device_record_limit_rejects_when_no_failed_record_can_be_evicted() {
    let (_directory, _clock, service) = start().await;
    let member = join(&service).await;
    for index in 0..32 {
        let created = member.upload(&format!("complete-{index}"), PNG).await;
        assert_eq!(created.status, 200);
        assert_eq!(
            member
                .patch(created.text("upload_id"), 0, PNG)
                .await
                .text("state"),
            "complete"
        );
    }
    assert_eq!(member.upload("device-full", PNG).await.status, 429);
    assert_eq!(service.uploads().await.unwrap().len(), 32);
    service.shutdown().await;
}

#[tokio::test]
async fn global_record_limit_never_evicts_another_devices_failed_upload() {
    let (directory, clock, service) = start().await;
    let mut member = join(&service).await;
    let created = member.upload("seed", b"invalid").await;
    assert_eq!(
        member
            .patch(created.text("upload_id"), 0, b"invalid")
            .await
            .text("state"),
        "failed"
    );
    service.shutdown().await;
    drop(service);
    {
        let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
        let seed = store.upload(created.text("upload_id")).unwrap().unwrap();
        let device = store.device(&member.id).unwrap().unwrap();
        for index in 0..8 {
            let mut owner = device.clone();
            owner.id = format!("{:032x}", 1000 + index);
            owner.token_hash = [index as u8; 32];
            store.insert_device(&owner).unwrap();
        }
        for index in 0..255 {
            let mut record = seed.clone();
            record.id = format!("{:032x}", index + 1);
            record.device_id = format!("{:032x}", 1000 + index / 32);
            store.insert_upload(&record).unwrap();
        }
    }
    let service = open(directory.path(), config(&clock)).await;
    member.phone.address = service.local_addr().await.unwrap();
    assert_eq!(member.upload("evicts-own", PNG).await.status, 200);
    assert_eq!(member.status(created.text("upload_id")).await.status, 404);
    assert_eq!(member.upload("full", PNG).await.status, 429);
    service.shutdown().await;
}

#[tokio::test]
async fn reopening_removes_pending_chunk_and_assembly_files() {
    for final_chunk in [false, true] {
        let (directory, clock, service) = start().await;
        let member = join(&service).await;
        let created = member.upload("interrupted-write", PNG).await;
        let id = created.text("upload_id");
        service.shutdown().await;
        drop(service);
        let pending;
        {
            let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
            let files = FileStore::open_with_key(directory.path(), &KEY).unwrap();
            pending = files.allocate_id().unwrap();
            let mut record = store.upload(id).unwrap().unwrap();
            record.pending_file_ids.push(pending.clone());
            if final_chunk {
                record.offset = record.size;
            }
            store.update_upload(&record).unwrap();
            // put bitti, kayıt henüz tamamlanmadı: süreç kesintisinin kalıcı durumu.
            files.put_with_id(&pending, PNG).unwrap();
        }
        let service = open(directory.path(), config(&clock)).await;
        service.shutdown().await;
        drop(service);
        let files = FileStore::open_with_key(directory.path(), &KEY).unwrap();
        assert!(matches!(
            files.size(&pending),
            Err(naso_store::StoreError::NotFound)
        ));
        assert!(!directory.path().join("blobs").join(&pending).exists());
        let store = LinkStore::open_with_key(directory.path(), &KEY).unwrap();
        let record = store.upload(id).unwrap().unwrap();
        assert!(record.pending_file_ids.is_empty());
        assert_eq!(record.offset, if final_chunk { record.size } else { 0 });
        assert_eq!(
            record.state,
            if final_chunk {
                naso_store::UploadState::Failed
            } else {
                naso_store::UploadState::Active
            }
        );
    }
}

#[tokio::test]
async fn video_major_brand_must_be_allowlisted() {
    let (_directory, _clock, service) = start().await;
    let member = join(&service).await;
    for brand in [
        "isom", "iso2", "iso4", "iso5", "iso6", "mp41", "mp42", "avc1", "qt  ", "M4V ", "3gp4",
        "3gp5", "heic", "heix", "mif1", "msf1", "avif", "avis", "zzzz",
    ] {
        let mut data = b"\0\0\0\x18ftyp".to_vec();
        data.extend_from_slice(brand.as_bytes());
        let created = member
            .create(&upload_request(
                brand,
                "video",
                data.len() as u64,
                &Sha256::digest(&data),
            ))
            .await;
        assert_eq!(created.status, 200);
        let reply = member.patch(created.text("upload_id"), 0, &data).await;
        let rejected = ["heic", "heix", "mif1", "msf1", "avif", "avis", "zzzz"].contains(&brand);
        assert_eq!(
            reply.text("state"),
            if rejected { "failed" } else { "complete" },
            "{brand}"
        );
    }
    service.shutdown().await;
}
