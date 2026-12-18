//! 127.0.0.1 üzerinde gerçek TLS ile uçtan uca protokol testleri. Bütün veri sentetiktir;
//! sabit kapı ve mDNS kullanılmaz.

use std::{
    io,
    net::SocketAddr,
    path::Path,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, MatchedPath},
    http::{HeaderMap, Uri},
    routing::{any, get},
};
use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER};
use naso_link::{
    Clock, DeviceKind, LinkConfig, LinkService, SeatDevice, SessionGate, SessionVerdict,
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
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

const KEY: [u8; 32] = [5; 32];
const START: u64 = 1_800_000_000;
const ME: &str = "/link/v1/me";
const PAIR: &str = "/link/v1/pair";
const UPLOADS: &str = "/link/v1/uploads";

struct TestClock(AtomicU64);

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
    /// JSON yanıt gövdesi; metin yanıtlarında boş değer.
    body: Value,
    /// Yanıt gövdesinin metin olarak tam içeriği.
    raw_body: String,
}

impl Reply {
    fn parse(data: &[u8]) -> Option<Self> {
        let (head, body) = std::str::from_utf8(data).ok()?.split_once("\r\n\r\n")?;
        let status = head.split(' ').nth(1)?.parse().ok()?;
        let head = head.to_ascii_lowercase();
        if status == 204 {
            return Some(Self {
                status,
                body: Value::Null,
                raw_body: String::new(),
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
            raw_body: body.to_owned(),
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
}
/// QR URI'sinin içindeki JSON.
fn offer(uri: &str) -> Value {
    let data = uri.strip_prefix("nasoframe://pair?d=").unwrap();
    serde_json::from_slice(&BASE64URL_NOPAD.decode(data.as_bytes()).unwrap()).unwrap()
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

/// Host ve ek başlıklar ham HTTP olarak verilir; gövde ikili olabilir.
async fn exchange(
    phone: &Phone,
    method: &str,
    path: &str,
    token: Option<&str>,
    hosts: &[&str],
    extra: &str,
    body: &[u8],
) -> Reply {
    let mut stream = phone.connect().await.unwrap();
    let hosts: String = hosts
        .iter()
        .map(|host| format!("Host: {host}\r\n"))
        .collect();
    let authorization = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    let head = format!(
        "{method} {path} HTTP/1.1\r\n{hosts}{authorization}{extra}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    // İç gövde sınırı aşılırsa sunucu yazma tamamlanmadan yanıtlayabilir.
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
    read_reply(&mut stream).await.unwrap()
}

async fn enroll(service: &LinkService, kind: DeviceKind, active: bool) -> Member {
    let (phone, code) = invite_kind(service, kind, None).await;
    let (kind, platform) = match kind {
        DeviceKind::Phone => ("phone", "ios"),
        DeviceKind::Seat => ("seat", "windows"),
    };
    let body = serde_json::json!({
        "code": code, "device_name": "Sentetik cihaz", "kind": kind, "platform": platform,
    });
    let reply = exchange(
        &phone,
        "POST",
        PAIR,
        None,
        &["nasoframe"],
        "",
        body.to_string().as_bytes(),
    )
    .await;
    assert_eq!(reply.status, 200);
    let member = Member {
        phone,
        id: reply.text("device_id").to_owned(),
        token: reply.text("token").to_owned(),
    };
    if active {
        service.approve(&member.id, None).await.unwrap();
    }
    member
}

fn host(service: &LinkService) -> String {
    format!("nasoframe-{}.local", service.server_id().get(..8).unwrap())
}

async fn echo(
    Extension(device): Extension<SeatDevice>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Json<Value> {
    Json(serde_json::json!({
        "device": device.id(),
        "has_authorization": headers.contains_key("authorization"),
        "host": headers.get("host").unwrap().to_str().unwrap(),
        "uri": uri.path_and_query().unwrap().as_str(),
        "len": body.len(),
    }))
}

fn surface() -> Router {
    Router::new()
        .route("/v1/echo", any(echo))
        .route("/v1/echo/{*rest}", any(echo))
        .route(
            "/v1/probe/{id}",
            get(|path: MatchedPath| async move { path.as_str().to_owned() }),
        )
        .route(
            "/v1/param/{id}",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move { id }),
        )
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

#[tokio::test]
async fn gateway_preserves_inner_matched_path() {
    let (_directory, _clock, service) = start().await;
    assert!(service.attach_seat_surface(surface()));
    let seat = enroll(&service, DeviceKind::Seat, true).await;
    let host = host(&service);
    let reply = exchange(
        &seat.phone,
        "GET",
        "/v1/probe/abc",
        Some(&seat.token),
        &[&host],
        "",
        b"",
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.raw_body, "/v1/probe/{id}");
    service.shutdown().await;
}

/// Geçidin `/v1/{*rest}` joker parametresi iç yüzeye taşınmamalıdır: iç `Path<String>` iki
/// parametre görüp hasta, seans ve iş yollarını 400 ile reddederdi.
#[tokio::test]
async fn gateway_does_not_leak_its_wildcard_parameter_into_the_inner_surface() {
    let (_directory, _clock, service) = start().await;
    assert!(service.attach_seat_surface(surface()));
    let seat = enroll(&service, DeviceKind::Seat, true).await;
    let host = host(&service);
    let reply = exchange(
        &seat.phone,
        "GET",
        "/v1/param/abc",
        Some(&seat.token),
        &[&host],
        "",
        b"",
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.raw_body, "abc");
    service.shutdown().await;
}

#[tokio::test]
async fn gateway_preserves_request_and_inner_body_limit() {
    let (_directory, _clock, service) = start().await;
    let seat = enroll(&service, DeviceKind::Seat, true).await;
    let host = host(&service);
    let reply = exchange(
        &seat.phone,
        "GET",
        "/v1/echo",
        Some(&seat.token),
        &[&host],
        "",
        b"",
    )
    .await;
    assert_eq!(reply.status, 503);
    assert!(service.attach_seat_surface(surface()));
    assert!(!service.attach_seat_surface(Router::new()));
    for host in [host.clone(), format!("{host}:47821"), host.to_uppercase()] {
        let reply = exchange(
            &seat.phone,
            "POST",
            "/v1/echo/a?x=1&y=2",
            Some(&seat.token),
            &[&host],
            "",
            b"sentetik",
        )
        .await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.text("device"), seat.id);
        assert_eq!(reply.body["has_authorization"], false);
        assert_eq!(reply.text("host"), host);
        assert_eq!(reply.text("uri"), "/v1/echo/a?x=1&y=2");
        assert_eq!(reply.body["len"], 8);
    }
    for (length, expected) in [(200 * 1024, 200), (2 * 1024 * 1024, 413)] {
        let reply = exchange(
            &seat.phone,
            "PUT",
            "/v1/echo",
            Some(&seat.token),
            &[&host],
            "",
            &vec![b'x'; length],
        )
        .await;
        assert_eq!(reply.status, expected);
        if expected == 200 {
            assert_eq!(reply.body["len"], length);
        }
    }
    service.shutdown().await;
}

#[tokio::test]
async fn gateway_rejects_untrusted_hosts_origins_and_devices() {
    let (_directory, _clock, service) = start().await;
    assert!(service.attach_seat_surface(surface()));
    let seat = enroll(&service, DeviceKind::Seat, true).await;
    let host = host(&service);
    for hosts in [
        vec!["nasoframe"],
        vec![],
        vec![host.as_str(), host.as_str()],
    ] {
        let reply = exchange(
            &seat.phone,
            "GET",
            "/v1/echo",
            Some(&seat.token),
            &hosts,
            "",
            b"",
        )
        .await;
        assert_eq!(reply.status, 403);
    }
    for suffix in [":", ":123456", ":abc", ".", ":1:2"] {
        let invalid = format!("{host}{suffix}");
        assert_eq!(
            exchange(
                &seat.phone,
                "GET",
                "/v1/echo",
                Some(&seat.token),
                &[&invalid],
                "",
                b""
            )
            .await
            .status,
            403
        );
    }
    for origin in [
        "Origin: null\r\n",
        "Origin: \r\n",
        "Origin: a\r\nOrigin: b\r\n",
    ] {
        assert_eq!(
            exchange(
                &seat.phone,
                "GET",
                "/v1/echo",
                Some(&seat.token),
                &[&host],
                origin,
                b""
            )
            .await
            .status,
            403
        );
    }
    let phone = enroll(&service, DeviceKind::Phone, true).await;
    let pending = enroll(&service, DeviceKind::Seat, false).await;
    for (member, token, expected) in [
        (&phone, Some(phone.token.as_str()), 404),
        (&pending, Some(pending.token.as_str()), 403),
        (&seat, Some("bilinmeyen-belirtec"), 401),
        (&seat, None, 401),
    ] {
        assert_eq!(
            exchange(&member.phone, "GET", "/v1/echo", token, &[&host], "", b"")
                .await
                .status,
            expected
        );
    }
    service.shutdown().await;
}

struct Gate {
    verdict: SessionVerdict,
    seen: std::sync::Mutex<Vec<(String, Option<String>)>>,
}

impl SessionGate for Gate {
    fn permit<'a>(
        &'a self,
        device_id: &'a str,
        headers: &'a HeaderMap,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SessionVerdict> + Send + 'a>> {
        self.seen.lock().unwrap().push((
            device_id.to_owned(),
            headers
                .get("x-nasoframe-session")
                .map(|value| value.to_str().unwrap().to_owned()),
        ));
        Box::pin(async { self.verdict })
    }
}

fn upload_request() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "capture_id": "11111111111111111111111111111111",
        "kind": "photo", "view": null, "size": 8,
        "sha256": HEXLOWER.encode(&Sha256::digest(b"sentetik")),
    }))
    .unwrap()
}

#[tokio::test]
async fn uploads_require_seat_session_but_not_phone_session() {
    for verdict in [
        None,
        Some(SessionVerdict::NoSession),
        Some(SessionVerdict::Forbidden),
        Some(SessionVerdict::Allowed),
    ] {
        let (_directory, _clock, service) = start().await;
        let seat = enroll(&service, DeviceKind::Seat, true).await;
        assert_eq!(
            exchange(
                &seat.phone,
                "GET",
                ME,
                Some(&seat.token),
                &["nasoframe"],
                "",
                b""
            )
            .await
            .status,
            200
        );
        let gate = verdict.map(|verdict| {
            Arc::new(Gate {
                verdict,
                seen: std::sync::Mutex::new(Vec::new()),
            })
        });
        if let Some(gate) = &gate {
            assert!(service.set_session_gate(gate.clone()));
            assert!(!service.set_session_gate(Arc::new(Gate {
                verdict: if gate.verdict == SessionVerdict::Allowed {
                    SessionVerdict::Forbidden
                } else {
                    SessionVerdict::Allowed
                },
                seen: std::sync::Mutex::new(Vec::new()),
            })));
        }
        let expected = match verdict {
            None | Some(SessionVerdict::NoSession) => 401,
            Some(SessionVerdict::Forbidden) => 403,
            Some(SessionVerdict::Allowed) => 200,
        };
        let reply = exchange(
            &seat.phone,
            "POST",
            UPLOADS,
            Some(&seat.token),
            &["nasoframe"],
            "X-NasoFrame-Session: sentetik-oturum\r\n",
            &upload_request(),
        )
        .await;
        assert_eq!(reply.status, expected);
        if let Some(gate) = &gate {
            assert_eq!(
                *gate.seen.lock().unwrap(),
                vec![(seat.id.clone(), Some("sentetik-oturum".into()))]
            );
        }
        let phone = enroll(&service, DeviceKind::Phone, true).await;
        assert_eq!(
            exchange(
                &phone.phone,
                "POST",
                UPLOADS,
                Some(&phone.token),
                &["nasoframe"],
                "",
                &upload_request()
            )
            .await
            .status,
            200
        );
        if let Some(gate) = &gate {
            assert_eq!(gate.seen.lock().unwrap().len(), 1);
            assert_eq!(
                exchange(
                    &seat.phone,
                    "GET",
                    ME,
                    Some(&seat.token),
                    &["nasoframe"],
                    "",
                    b""
                )
                .await
                .status,
                200
            );
            assert_eq!(gate.seen.lock().unwrap().len(), 1);
        }
        service.shutdown().await;
    }
}

/// Her kare arasında bekleyen, bırakılması gözlenebilen sentetik yanıt gövdesi.
struct EndlessBody {
    ticks: tokio::time::Interval,
    live: Arc<AtomicUsize>,
}

impl hyper::body::Body for EndlessBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, io::Error>>> {
        match self.ticks.poll_tick(cx) {
            Poll::Ready(_) => Poll::Ready(Some(Ok(hyper::body::Frame::data(Bytes::from_static(
                b"sentetik\n",
            ))))),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for EndlessBody {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

fn streaming_surface(live: &Arc<AtomicUsize>) -> Router {
    let live = live.clone();
    let stream = move || {
        let live = live.clone();
        async move {
            live.fetch_add(1, Ordering::SeqCst);
            axum::body::Body::new(EndlessBody {
                ticks: tokio::time::interval(Duration::from_millis(50)),
                live,
            })
        }
    };
    Router::new()
        .route("/v1/stream", any(stream.clone()))
        .route("/v1/jobs/x/events", any(stream))
        .route("/v1/slow", any(|| async { "" }))
}

/// Başlıkları gövdeden fazla okumadan alır; akış bağlantısını açık bırakır.
async fn stream_request(member: &Member, host: &str, path: &str) -> (TlsStream<TcpStream>, String) {
    let mut stream = member.phone.connect().await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\n\r\n",
        member.token,
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let head = timeout(Duration::from_secs(2), async {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
            assert!(head.len() < 16 * 1024);
        }
        String::from_utf8(head).unwrap().to_ascii_lowercase()
    })
    .await
    .unwrap();
    (stream, head)
}

async fn wait_for_bodies(live: &AtomicUsize, expected: usize) {
    timeout(Duration::from_secs(2), async {
        while live.load(Ordering::SeqCst) != expected {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn assert_stream_closed(stream: &mut TlsStream<TcpStream>) {
    timeout(Duration::from_secs(2), async {
        let mut bytes = [0; 1024];
        while matches!(stream.read(&mut bytes).await, Ok(count) if count > 0) {}
    })
    .await
    .expect("iptal edilen akış iki saniyede kapanmalı");
}

#[tokio::test]
async fn revocation_and_expiry_interrupt_open_seat_streams() {
    for expire in [false, true] {
        let (_directory, clock, service) = start().await;
        // İptalden sonra da dinleyici açık kalmalı; 31 günde telefonun süresi dolmaz.
        let _phone = enroll(&service, DeviceKind::Phone, true).await;
        let seat = enroll(&service, DeviceKind::Seat, true).await;
        let live = Arc::new(AtomicUsize::new(0));
        assert!(service.attach_seat_surface(streaming_surface(&live)));
        let host = host(&service);
        let (mut stream, head) = stream_request(&seat, &host, "/v1/stream").await;
        assert!(head.starts_with("http/1.1 200 "));
        let mut first = [0; 1];
        timeout(Duration::from_secs(2), stream.read_exact(&mut first))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.load(Ordering::SeqCst), 1);
        if expire {
            clock.0.fetch_add(31 * 24 * 60 * 60, Ordering::SeqCst);
            // Normal gözetim turu bir saniyede süre dolumunu uygular.
        } else {
            service.revoke(&seat.id).await.unwrap();
        }
        assert_stream_closed(&mut stream).await;
        wait_for_bodies(&live, 0).await;
        assert_eq!(
            exchange(
                &seat.phone,
                "GET",
                "/v1/slow",
                Some(&seat.token),
                &[&host],
                "",
                b""
            )
            .await
            .status,
            401
        );
        service.shutdown().await;
    }
}

#[tokio::test]
async fn event_budget_is_per_seat_and_released_on_disconnect() {
    let (_directory, _clock, service) = start().await;
    let seat_a = enroll(&service, DeviceKind::Seat, true).await;
    let seat_b = enroll(&service, DeviceKind::Seat, true).await;
    let live = Arc::new(AtomicUsize::new(0));
    assert!(service.attach_seat_surface(streaming_surface(&live)));
    let host = host(&service);
    let mut streams = Vec::new();
    for _ in 0..4 {
        let (stream, head) = stream_request(&seat_a, &host, "/v1/jobs/x/events").await;
        assert!(head.starts_with("http/1.1 200 "));
        streams.push(stream);
    }
    let (rejected, head) = stream_request(&seat_a, &host, "/v1/jobs/x/events").await;
    assert!(head.starts_with("http/1.1 429 "));
    assert!(head.contains("\r\nretry-after: 1\r\n"));
    drop(rejected);
    assert_eq!(live.load(Ordering::SeqCst), 4);
    assert_eq!(
        exchange(
            &seat_a.phone,
            "GET",
            "/v1/slow",
            Some(&seat_a.token),
            &[&host],
            "",
            b""
        )
        .await
        .status,
        200
    );
    let (other, head) = stream_request(&seat_b, &host, "/v1/jobs/x/events").await;
    assert!(head.starts_with("http/1.1 200 "));
    drop(streams.pop());
    wait_for_bodies(&live, 4).await;
    let (replacement, head) = stream_request(&seat_a, &host, "/v1/jobs/x/events").await;
    assert!(head.starts_with("http/1.1 200 "));
    drop(replacement);
    drop(other);
    drop(streams);
    wait_for_bodies(&live, 0).await;
    service.shutdown().await;
}

/// Yüzey uygulama durumu üzerinden hizmeti tutar; kapanış yüzeyi bırakıp döngüyü kırmalıdır.
#[tokio::test]
async fn shutdown_releases_the_attached_surface() {
    let (_directory, _clock, service) = start().await;
    let marker = Arc::new(());
    let router = Router::new()
        .route(
            "/ping",
            get(|axum::extract::State(_): axum::extract::State<Arc<()>>| async { "pong" }),
        )
        .with_state(marker.clone());
    assert!(service.attach_seat_surface(router));
    // İşaretçiyi yönlendirici durumu tutar: yüzey bağlıyken sahipler iki.
    assert_eq!(Arc::strong_count(&marker), 2);
    service.shutdown().await;
    assert_eq!(Arc::strong_count(&marker), 1);
    // Kapanmış hizmete yüzey bağlanamaz.
    assert!(!service.attach_seat_surface(Router::new()));
}

async fn echo_reply(seat: &Member, host: &str) -> Reply {
    exchange(
        &seat.phone,
        "GET",
        "/v1/echo",
        Some(&seat.token),
        &[host],
        "",
        b"",
    )
    .await
}

#[tokio::test]
async fn detached_surface_answers_service_unavailable() {
    let (_directory, _clock, service) = start().await;
    assert!(service.attach_seat_surface(surface()));
    let seat = enroll(&service, DeviceKind::Seat, true).await;
    let host = host(&service);
    assert_eq!(echo_reply(&seat, &host).await.status, 200);
    service.detach_seat_surface();
    // İkinci çağrı da zararsızdır.
    service.detach_seat_surface();
    let reply = echo_reply(&seat, &host).await;
    assert_eq!(reply.status, 503);
    assert_eq!(reply.text("message"), "Koltuk yüzeyi hazır değil.");
    service.shutdown().await;
}
