//! `SeatApp` bütünleşme testleri: eşleştirme, durum makinesi, yerel vekil ve yaşam döngüsü.
//!
//! Ana bilgisayar gerçek bir `naso_link::LinkService`'tir (geçici dizin, 127.0.0.1, mDNS kapalı,
//! elle ilerletilen saat); koltuk yüzeyi sahte bir yönlendiricidir. Bütün veri sentetiktir.
//! Belirteç ve eşleştirme kodu hiçbir ileti ya da çıktıya yazılmaz. Durum beklemeleri sabit uyku
//! yerine durum bildirimlerine ya da keşif sayacına bağlanır; yalnız "bir şey olmadı" denetimi
//! kısa bir zaman penceresi kullanır.

use std::{
    convert::Infallible,
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::State,
    response::IntoResponse,
    routing::{get, post},
};
use data_encoding::{BASE64, BASE64URL_NOPAD};
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    client::conn::http1,
    header::{self, HeaderMap},
};
use hyper_util::rt::TokioIo;
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_link::{Clock, DeviceKind, DeviceState, LinkConfig, LinkService, SeatDevice};
use naso_seat::{
    DiscoverFuture, Discoverer, Found, NoDiscovery, SeatApp, SeatConfig, SeatKey, SeatRecord,
    SeatStatus, Timeouts,
};
use naso_store::{FileStore, LinkStore, SeatStore};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, watch},
    task::JoinHandle,
    time::timeout,
};
use tokio_stream::wrappers::ReceiverStream;

const SEAT_KEY: [u8; 32] = [7; 32];
const HOST_KEY: [u8; 32] = [5; 32];
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const ANY_PORT: SocketAddr = SocketAddr::new(LOOPBACK, 0);
/// Bir durumun ya da yanıtın beklenebileceği en uzun süre.
const WAIT: Duration = Duration::from_secs(10);
/// Koltuk yoklamalarının aralığı.
const POLL: Duration = Duration::from_millis(50);
/// "Durum değişmedi" denetimlerinin penceresi: yaklaşık on iki yoklama turu.
const QUIET: Duration = Duration::from_millis(600);
/// Vekil üzerinden gönderilen sentetik yük.
const PROBE: &[u8] = b"sentetik yuk";

const PENDING_MESSAGE: &str = "Koltuk yönetici onayı bekliyor.";
const REVOKED_MESSAGE: &str = "Koltuk yetkisi kaldırıldı; yeniden eşleştirin.";
const IDENTITY_MESSAGE: &str = "Ana bilgisayarın kimliği değişti; yeniden eşleştirin.";
const MISMATCH_MESSAGE: &str = "Ana bilgisayarla uygulama sürümü uyumsuz.";

// ---------------------------------------------------------------------------------------------
// Ana bilgisayar: gerçek bağlantı servisi ve sahte koltuk yüzeyi
// ---------------------------------------------------------------------------------------------

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("saat 1970'ten sonra")
        .as_secs()
}

/// Gerçek saatten başlayan, elle ilerletilebilen ana bilgisayar saati. Teklifin `exp` alanı
/// koltuğun gerçek saatiyle karşılaştırıldığından başlangıç gerçek zamandır.
struct TestClock(AtomicU64);

impl TestClock {
    fn start() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(unix_now())))
    }

    fn advance(&self, seconds: u64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Sahte koltuk yüzeyinin, testin gözlediği ve değiştirdiği ortak durumu.
struct Surface {
    api_version: AtomicU32,
    seat_protocol: AtomicU32,
    /// Yalnız vekille gelen trafik (`/v1/echo`, `/v1/seen`, `/v1/stream`); koltuğun kendi
    /// sürüm yoklaması (`/v1/health`) sayılmaz.
    proxied: AtomicUsize,
    /// `/v1/stream` ikinci parçaya geçmek için bir izin bekler.
    release: Semaphore,
}

impl Surface {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            api_version: AtomicU32::new(naso_api::API_VERSION),
            seat_protocol: AtomicU32::new(naso_api::SEAT_PROTOCOL),
            proxied: AtomicUsize::new(0),
            release: Semaphore::new(0),
        })
    }

    fn proxied(&self) -> usize {
        self.proxied.load(Ordering::SeqCst)
    }

    /// `/v1/health` yanıtının tam gövdesi.
    fn health_body(&self) -> String {
        format!(
            r#"{{"status":"ok","api_version":{},"schema_version":1,"seat_protocol":{}}}"#,
            self.api_version.load(Ordering::SeqCst),
            self.seat_protocol.load(Ordering::SeqCst),
        )
    }
}

fn surface_router(surface: Arc<Surface>) -> Router {
    Router::new()
        .route("/v1/health", get(surface_health))
        .route("/v1/echo", post(surface_echo))
        .route("/v1/seen", get(surface_seen))
        .route("/v1/stream", get(surface_stream))
        .with_state(surface)
}

async fn surface_health(State(surface): State<Arc<Surface>>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        surface.health_body(),
    )
}

async fn surface_echo(State(surface): State<Arc<Surface>>, body: Bytes) -> impl IntoResponse {
    surface.proxied.fetch_add(1, Ordering::SeqCst);
    ([(header::CONTENT_TYPE, "application/octet-stream")], body)
}

/// Ana bilgisayarın isteği nasıl gördüğünü bildirir.
async fn surface_seen(
    State(surface): State<Arc<Surface>>,
    Extension(device): Extension<SeatDevice>,
    headers: HeaderMap,
) -> Json<Value> {
    surface.proxied.fetch_add(1, Ordering::SeqCst);
    let text = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    Json(json!({
        "device": device.id(),
        "host": text("host"),
        "session": text("x-nasoframe-session"),
        "has_authorization": headers.contains_key(header::AUTHORIZATION),
    }))
}

/// İlk parçayı hemen, ikincisini ve sonuncusunu test izin verince gönderir.
async fn surface_stream(State(surface): State<Arc<Surface>>) -> impl IntoResponse {
    surface.proxied.fetch_add(1, Ordering::SeqCst);
    let (sender, receiver) = mpsc::channel::<Result<Bytes, Infallible>>(4);
    tokio::spawn(async move {
        if sender
            .send(Ok(Bytes::from_static(b"data: ilk\n\n")))
            .await
            .is_err()
        {
            return;
        }
        tokio::select! {
            () = sender.closed() => return,
            permit = surface.release.acquire() => permit.expect("kapı açık").forget(),
        }
        for chunk in ["data: ikinci\n\n", "data: son\n\n"] {
            if sender
                .send(Ok(Bytes::from_static(chunk.as_bytes())))
                .await
                .is_err()
            {
                return;
            }
        }
    });
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(ReceiverStream::new(receiver)),
    )
}

/// Ana bilgisayar: gerçek `LinkService`, geçici depo dizini ve sahte koltuk yüzeyi.
struct Host {
    dir: tempfile::TempDir,
    clock: Arc<TestClock>,
    surface: Arc<Surface>,
    service: LinkService,
}

/// Kapatılmış bir ana bilgisayarın kalanı: aynı dizinle (aynı TLS kimliği) yeniden açılabilir.
struct Remains {
    dir: tempfile::TempDir,
    clock: Arc<TestClock>,
    surface: Arc<Surface>,
}

impl Host {
    async fn start() -> Self {
        Self::open(
            tempfile::tempdir().unwrap(),
            TestClock::start(),
            Surface::new(),
            ANY_PORT,
        )
        .await
    }

    async fn open(
        dir: tempfile::TempDir,
        clock: Arc<TestClock>,
        surface: Arc<Surface>,
        bind: SocketAddr,
    ) -> Self {
        let store = LinkStore::open_with_key(dir.path(), &HOST_KEY).unwrap();
        let files = Arc::new(FileStore::open_with_key(dir.path(), &HOST_KEY).unwrap());
        let config = LinkConfig {
            bind_addr: bind,
            mdns: false,
            clock: clock.clone(),
            ..LinkConfig::default()
        };
        let service = LinkService::open(store, files, config).await.unwrap();
        assert!(service.attach_seat_surface(surface_router(surface.clone())));
        Self {
            dir,
            clock,
            surface,
            service,
        }
    }

    /// Hizmeti kapatır ve depo kilitlerini bırakır.
    async fn stop(self) -> Remains {
        self.service.shutdown().await;
        drop(self.service);
        Remains {
            dir: self.dir,
            clock: self.clock,
            surface: self.surface,
        }
    }

    /// Dinleyicinin kapısı; dinlenmiyorsa test başarısız olur.
    async fn port(&self) -> u16 {
        self.service
            .local_addr()
            .await
            .expect("dinleyici açık olmalı")
            .port()
    }

    /// Yeni bir koltuk eşleştirme teklifi (URI) açar.
    async fn seat_offer(&self) -> String {
        self.service
            .start_pairing(DeviceKind::Seat, None)
            .await
            .unwrap()
            .payload_uri
    }
}

impl Remains {
    async fn reopen(self, bind: SocketAddr) -> Host {
        Host::open(self.dir, self.clock, self.surface, bind).await
    }
}

/// Sabit bir adreste dinleyip bağlantıları o an seçili ana bilgisayara aktaran TCP aktarıcı.
/// "Kayıtlı adres aynı kalır, arkasındaki makine değişir ya da kapanır" durumunu (yeniden
/// kullanılan adres, DHCP) kurar. Kapanan ana bilgisayarın kapısının boş kalacağına güvenmek
/// yerine kullanılır: yoğun bir makinede (paralel testler) boşalan kapıyı başka bir süreç
/// alabilir ve koltuğa yabancı bir kimlik gösterebilir. TLS uçtan uca kalır; aktarıcı içeriği
/// görmez.
struct Relay {
    port: u16,
    target: watch::Sender<Option<u16>>,
    task: JoinHandle<()>,
}

impl Relay {
    async fn start() -> Self {
        let listener = TcpListener::bind(ANY_PORT).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (target, targets) = watch::channel(None);
        let task = tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                let backend = *targets.borrow();
                tokio::spawn(async move {
                    // Hedef yoksa ya da kapalıysa bağlantı kesilir: adres ulaşılamaz görünür.
                    let Some(backend) = backend else { return };
                    let Ok(mut outbound) = TcpStream::connect((LOOPBACK, backend)).await else {
                        return;
                    };
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                });
            }
        });
        Self { port, target, task }
    }

    /// Bundan sonraki bağlantıları verilen kapıya aktarır; `None` bağlantıları keser.
    fn point_at(&self, backend: Option<u16>) {
        self.target.send_replace(backend);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Ana bilgisayardaki tek bekleyen koltuğun kimliği.
async fn pending_seat(host: &Host) -> String {
    let pending: Vec<_> = host
        .service
        .devices()
        .await
        .unwrap()
        .into_iter()
        .filter(|device| device.kind == DeviceKind::Seat && device.state == DeviceState::Pending)
        .collect();
    assert_eq!(pending.len(), 1, "tam bir bekleyen koltuk olmalı");
    pending[0].id.clone()
}

async fn last_seen(host: &Host, id: &str) -> u64 {
    host.service
        .devices()
        .await
        .unwrap()
        .into_iter()
        .find(|device| device.id == id)
        .expect("cihaz kayıtlı olmalı")
        .last_seen_at
}

/// Teklif URI'sinin JSON yükünde bir alanı değiştirir.
fn tamper(uri: &str, field: &str, value: Value) -> String {
    let data = uri.strip_prefix("nasoframe://pair?d=").unwrap();
    let mut offer: Value =
        serde_json::from_slice(&BASE64URL_NOPAD.decode(data.as_bytes()).unwrap()).unwrap();
    offer[field] = value;
    format!(
        "nasoframe://pair?d={}",
        BASE64URL_NOPAD.encode(&serde_json::to_vec(&offer).unwrap())
    )
}

// ---------------------------------------------------------------------------------------------
// Koltuk: uygulama, keşif ve durum beklemeleri
// ---------------------------------------------------------------------------------------------

async fn start_seat(dir: &Path, discoverer: Arc<dyn Discoverer>) -> SeatApp {
    SeatApp::start(SeatConfig {
        timeouts: Timeouts {
            connect: Duration::from_millis(500),
            handshake: Duration::from_secs(2),
            request: Duration::from_secs(5),
        },
        poll_interval: POLL,
        discoverer,
        ..SeatConfig::new(dir.to_path_buf(), SeatKey::Fixed(SEAT_KEY))
    })
    .await
    .expect("koltuk uygulaması başlamalı")
}

/// Durum bildirimlerini izleyerek `limit` içinde `expected` durumunu bekler.
async fn wait_status_within(app: &SeatApp, expected: SeatStatus, limit: Duration) {
    let mut changes = app.subscribe();
    let reached = timeout(limit, changes.wait_for(|status| *status == expected))
        .await
        .is_ok_and(|result| result.is_ok());
    assert!(
        reached,
        "durum {expected:?} olmadı; son durum {:?}",
        app.status()
    );
}

async fn wait_status(app: &SeatApp, expected: SeatStatus) {
    wait_status_within(app, expected, WAIT).await;
}

/// `QUIET` boyunca durumun `expected` kaldığını doğrular. Olmayan bir şeyi beklemenin tek
/// yolu bir zaman penceresidir; pencere yaklaşık on iki yoklama turunu kapsar.
async fn stays(app: &SeatApp, expected: SeatStatus) {
    let mut changes = app.subscribe();
    assert_eq!(*changes.borrow_and_update(), expected);
    let changed = timeout(QUIET, changes.changed()).await;
    assert!(
        changed.is_err(),
        "durum {expected:?} iken değişti: {:?}",
        app.status()
    );
}

/// Betikli keşif: ne cevap vereceği testte belirlenir, çağrı sayısı gözlenebilir. Keşif,
/// kayıtlı adresler başarısız olunca turda bir kez çağrılır; sayaç yoklama turlarını sayar.
struct Scripted {
    answer: Mutex<Option<Found>>,
    calls: watch::Sender<usize>,
}

impl Scripted {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(None),
            calls: watch::channel(0).0,
        })
    }

    fn answer(&self, found: Option<Found>) {
        *self.answer.lock().unwrap() = found;
    }

    fn calls(&self) -> usize {
        *self.calls.borrow()
    }

    async fn wait_calls(&self, at_least: usize) {
        let mut calls = self.calls.subscribe();
        let reached = timeout(WAIT, calls.wait_for(|calls| *calls >= at_least))
            .await
            .is_ok_and(|result| result.is_ok());
        assert!(reached, "keşif {at_least} kez çağrılmadı: {}", self.calls());
    }
}

impl Discoverer for Scripted {
    fn find(&self, _server_id: String) -> DiscoverFuture {
        let found = self.answer.lock().unwrap().clone();
        self.calls.send_modify(|calls| *calls += 1);
        Box::pin(async move { found })
    }
}

/// Kapalı bir koltuğun kaydını okur, değiştirir ve geri yazar.
fn rewrite_record<T>(dir: &Path, change: impl FnOnce(&mut SeatRecord) -> T) -> T {
    let store = SeatStore::open_with_key(dir, &SEAT_KEY).unwrap();
    let mut record = SeatRecord::load(&store)
        .unwrap()
        .expect("eşleştirme kaydı olmalı");
    let result = change(&mut record);
    record.save(&store).unwrap();
    result
}

fn load_record(dir: &Path) -> SeatRecord {
    let store = SeatStore::open_with_key(dir, &SEAT_KEY).unwrap();
    SeatRecord::load(&store)
        .unwrap()
        .expect("eşleştirme kaydı olmalı")
}

// ---------------------------------------------------------------------------------------------
// Yerel vekile ham HTTP/1.1 istemcisi
// ---------------------------------------------------------------------------------------------

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Reply {
    /// Başarısızlıkta gövdenin başını (yerel yanıtlar gizli değer taşımaz) gösterir.
    fn preview(&self) -> String {
        String::from_utf8_lossy(&self.body)
            .chars()
            .take(300)
            .collect()
    }

    fn must_be(self, status: StatusCode) -> Self {
        assert!(
            self.status == status,
            "beklenen durum {status}, gelen {}: {}",
            self.status,
            self.preview()
        );
        self
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("yanıt JSON değil: {}", self.preview()))
    }

    fn error(&self) -> ErrorInfo {
        assert_eq!(self.headers[header::CONTENT_TYPE], "application/json");
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("yanıt ErrorInfo değil: {}", self.preview()))
    }
}

/// Bağlantı sürücüsünü ve istek göndericiyi sahiplenir; bırakılınca bağlantı kapanır.
struct Link {
    _sender: http1::SendRequest<Full<Bytes>>,
    task: JoinHandle<()>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Başlıkları gelmiş, gövdesi artımlı okunan yanıt.
struct Streaming {
    status: StatusCode,
    headers: HeaderMap,
    body: Incoming,
    seen: String,
    _link: Link,
}

impl Streaming {
    /// Aranan metin birikene kadar okur; o ana dek alınan tüm metni verir.
    async fn read_until(&mut self, needle: &str) -> &str {
        let found = timeout(WAIT, async {
            while !self.seen.contains(needle) {
                let Some(frame) = self.body.frame().await else {
                    return false;
                };
                if let Ok(data) = frame.expect("akış hatası").into_data() {
                    self.seen
                        .push_str(std::str::from_utf8(&data).expect("akış UTF-8 olmalı"));
                }
            }
            true
        })
        .await
        .expect("akış zamanında ilerlemedi");
        assert!(found, "akış {needle:?} gelmeden bitti");
        &self.seen
    }

    /// Akış bitene kadar okur; bütün metni verir.
    async fn finish(&mut self) -> &str {
        timeout(WAIT, async {
            while let Some(frame) = self.body.frame().await {
                if let Ok(data) = frame.expect("akış hatası").into_data() {
                    self.seen
                        .push_str(std::str::from_utf8(&data).expect("akış UTF-8 olmalı"));
                }
            }
        })
        .await
        .expect("akış zamanında bitmedi");
        &self.seen
    }
}

fn port_of(app: &SeatApp) -> u16 {
    app.base_url()
        .rsplit(':')
        .next()
        .and_then(|port| port.parse().ok())
        .expect("base_url kapı içermeli")
}

/// Yerel vekile gönderilecek tek istek. Varsayılanlar geçerli kabuk başlıklarıdır:
/// `Host: 127.0.0.1:<kapı>` ve `Authorization: Bearer <kabuk belirteci>`.
struct Call<'a> {
    app: &'a SeatApp,
    method: Method,
    path: String,
    host: Option<String>,
    bearer: bool,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl<'a> Call<'a> {
    fn new(app: &'a SeatApp, method: Method, path: &str) -> Self {
        Self {
            app,
            method,
            path: path.to_owned(),
            host: None,
            bearer: true,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn get(app: &'a SeatApp, path: &str) -> Self {
        Self::new(app, Method::GET, path)
    }

    fn post(app: &'a SeatApp, path: &str) -> Self {
        Self::new(app, Method::POST, path)
    }

    fn host(mut self, host: &str) -> Self {
        self.host = Some(host.to_owned());
        self
    }

    fn anonymous(mut self) -> Self {
        self.bearer = false;
        self
    }

    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_owned()));
        self
    }

    fn bytes(self, content_type: &str, body: Vec<u8>) -> Self {
        let mut call = self.header("content-type", content_type);
        call.body = body;
        call
    }

    fn json(self, value: &Value) -> Self {
        self.bytes("application/json", serde_json::to_vec(value).unwrap())
    }

    /// Bağlanır, isteği gönderir ve yanıt başlıklarını bekler.
    async fn open(self) -> (Response<Incoming>, Link) {
        let port = port_of(self.app);
        let stream = TcpStream::connect((LOOPBACK, port))
            .await
            .expect("yerel vekile bağlanılamadı");
        let (mut sender, connection) = http1::handshake::<_, Full<Bytes>>(TokioIo::new(stream))
            .await
            .expect("HTTP el sıkışması başarısız");
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        let host = self.host.unwrap_or_else(|| format!("127.0.0.1:{port}"));
        let mut request = Request::builder()
            .method(self.method)
            .uri(self.path)
            .header(header::HOST, host)
            .header(header::CONNECTION, "close");
        if self.bearer {
            request = request.header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.app.token()),
            );
        }
        for (name, value) in self.headers {
            request = request.header(name, value);
        }
        let request = request.body(Full::new(Bytes::from(self.body))).unwrap();
        let response = timeout(WAIT, sender.send_request(request))
            .await
            .expect("yanıt başlıkları zamanında gelmedi")
            .expect("istek gönderilemedi");
        (
            response,
            Link {
                _sender: sender,
                task,
            },
        )
    }

    async fn send(self) -> Reply {
        let (response, _link) = self.open().await;
        let (parts, body) = response.into_parts();
        let body = timeout(WAIT, body.collect())
            .await
            .expect("yanıt gövdesi zamanında gelmedi")
            .expect("yanıt gövdesi okunamadı")
            .to_bytes();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body,
        }
    }

    async fn stream(self) -> Streaming {
        let (response, link) = self.open().await;
        let (parts, body) = response.into_parts();
        Streaming {
            status: parts.status,
            headers: parts.headers,
            body,
            seen: String::new(),
            _link: link,
        }
    }
}

async fn local_status(app: &SeatApp) -> Value {
    Call::get(app, "/seat/v1/status")
        .send()
        .await
        .must_be(StatusCode::OK)
        .json()
}

async fn post_pair(app: &SeatApp, uri: &str, name: &str) -> Reply {
    Call::post(app, "/seat/v1/pair")
        .json(&json!({"uri": uri, "device_name": name}))
        .send()
        .await
}

async fn forget(app: &SeatApp) {
    let reply = Call::post(app, "/seat/v1/forget").send().await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.preview());
    assert!(reply.body.is_empty());
}

/// Vekil üzerinden ana bilgisayarın yankı ucuna sentetik yük gönderir.
async fn probe(app: &SeatApp) -> Reply {
    Call::post(app, "/v1/echo")
        .bytes("application/octet-stream", PROBE.to_vec())
        .send()
        .await
}

fn assert_forwarded(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.preview());
    assert_eq!(reply.body.as_ref(), PROBE);
}

/// Yanıtın ana bilgisayardan değil, vekilin yerel hatasından geldiğini doğrular.
fn assert_local_error(reply: &Reply, status: StatusCode, code: ErrorCode, message: &str) {
    assert_eq!(reply.status, status, "{}", reply.preview());
    let info = reply.error();
    assert_eq!(info.code, code);
    assert_eq!(info.message, message);
}

/// Eşleştirir ve ana bilgisayardaki bekleyen koltuğun kimliğini verir.
async fn pair(host: &Host, app: &SeatApp) -> String {
    let uri = host.seat_offer().await;
    pair_with(host, app, &uri).await
}

/// Verilen teklifle (elle değiştirilmiş olabilir) eşleştirir; bekleyen koltuğun kimliğini verir.
async fn pair_with(host: &Host, app: &SeatApp, uri: &str) -> String {
    let reply = post_pair(app, uri, "Sentetik koltuk")
        .await
        .must_be(StatusCode::OK);
    assert_eq!(
        reply.json(),
        json!({
            "status": "pending",
            "device_name": "Sentetik koltuk",
            "server_id": host.service.server_id(),
        })
    );
    assert_eq!(app.status(), SeatStatus::Pending);
    pending_seat(host).await
}

/// Eşleştirir, ana bilgisayarda onaylar ve `expected` durumuna gelmesini bekler.
async fn pair_and_wait(host: &Host, app: &SeatApp, expected: SeatStatus) -> String {
    let id = pair(host, app).await;
    host.service.approve(&id, None).await.unwrap();
    wait_status(app, expected).await;
    id
}

/// Eşleştirir, ana bilgisayarda onaylar ve bağlı duruma gelmesini bekler.
async fn pair_and_connect(host: &Host, app: &SeatApp) -> String {
    pair_and_wait(host, app, SeatStatus::Connected).await
}

/// Koltuğu ana bilgisayarla sabit aktarıcı adresi üzerinden eşleştirir ve bağlanmasını bekler.
/// Kayıtlı adres böylece ana bilgisayarın kapısından bağımsız olur: ana bilgisayar kapansa ya da
/// kapısı değişse de adres test boyunca aktarıcının elindedir; başka bir süreç onu alıp koltuğa
/// yabancı bir kimlik gösteremez.
async fn pair_via(relay: &Relay, host: &Host, app: &SeatApp) -> String {
    let offer = host.seat_offer().await;
    relay.point_at(Some(host.port().await));
    let id = pair_with(host, app, &tamper(&offer, "port", json!(relay.port))).await;
    host.service.approve(&id, None).await.unwrap();
    wait_status(app, SeatStatus::Connected).await;
    id
}

// ---------------------------------------------------------------------------------------------
// Senaryolar
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn starts_unpaired_and_protects_local_surface() {
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    assert_eq!(app.status(), SeatStatus::Unpaired);
    assert_eq!(app.token().len(), 64);
    assert!(
        app.token()
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
    assert!(app.base_url().starts_with("http://127.0.0.1:"));
    assert!(!dir.path().join("seat.bin").exists());

    // Eşleştirme sayfası belirteçsiz açılır ve sıkı bir içerik güvenliği ilkesi taşır.
    let page = Call::get(&app, "/seat/pairing")
        .anonymous()
        .send()
        .await
        .must_be(StatusCode::OK);
    let policy = page.headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(policy.contains("default-src 'none'"));
    assert!(policy.contains("frame-ancestors 'none'"));
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");

    // Durum ucu belirteç ister; eksik ve yanlış belirteç reddedilir.
    let missing = Call::get(&app, "/seat/v1/status").anonymous().send().await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.headers[header::WWW_AUTHENTICATE], "Bearer");
    let _ = missing.error();
    let wrong = Call::get(&app, "/seat/v1/status")
        .anonymous()
        .header("authorization", &format!("Bearer {}", "0".repeat(64)))
        .send()
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        local_status(&app).await,
        json!({"status": "unpaired", "device_name": null, "server_id": null})
    );

    // Yanlış Host (ana bilgisayar adı dahil) ve yabancı Origin hiçbir yerel yola geçmez.
    for path in ["/seat/v1/status", "/seat/pairing", "/v1/health"] {
        for host in ["evil.example", "nasoframe-01234567.local"] {
            let reply = Call::get(&app, path).host(host).send().await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path} Host: {host}");
        }
        let reply = Call::get(&app, path)
            .header("origin", "http://evil.example")
            .send()
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path} yabancı Origin");
    }
    let reply = Call::post(&app, "/seat/v1/forget")
        .header("origin", "http://evil.example")
        .send()
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    // Kendi kaynağı (arayüzün sayfa kaynağı) kabul edilir.
    Call::get(&app, "/seat/v1/status")
        .header("origin", app.base_url())
        .send()
        .await
        .must_be(StatusCode::OK);

    // Eşleşmemişken vekil yerel bir ErrorInfo döner; ağa çıkacak bir hedef zaten yoktur.
    let health = Call::get(&app, "/v1/health").send().await;
    assert_local_error(
        &health,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        REVOKED_MESSAGE,
    );
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        REVOKED_MESSAGE,
    );
    // Vekil de kabuk belirteci ister.
    let reply = Call::get(&app, "/v1/health").anonymous().send().await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    // Ana bilgisayarın eşleştirme ve kimlik uçları yerelde yoktur.
    for path in ["/link/v1/me", "/link/v1/pair", "/seat/v1/unknown"] {
        let reply = Call::get(&app, path).send().await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.error().code, ErrorCode::NotFound);
    }
    assert!(!dir.path().join("seat.bin").exists());
    assert_eq!(app.status(), SeatStatus::Unpaired);
    app.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_approval_and_forwarding() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;

    let id = pair(&host, &app).await;
    assert!(dir.path().join("seat.bin").is_file());
    assert_eq!(local_status(&app).await["status"], "pending");
    // Onaydan önce vekil istekleri yerel hata verir ve ana bilgisayara ulaşmaz.
    assert_local_error(
        &Call::get(&app, "/v1/health").send().await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        PENDING_MESSAGE,
    );
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        PENDING_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), 0);

    host.service.approve(&id, None).await.unwrap();
    wait_status(&app, SeatStatus::Connected).await;
    assert_eq!(local_status(&app).await["status"], "connected");

    // Ana bilgisayarın gövdesi aynen gelir.
    let health = Call::get(&app, "/v1/health")
        .send()
        .await
        .must_be(StatusCode::OK);
    assert_eq!(health.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(health.body.as_ref(), host.surface.health_body().as_bytes());

    // Gövde iletilir: telefon yolunun 16 KiB sınırı /v1 yüzeyine uygulanmaz.
    let payload: Vec<u8> = (0..200_000_u32)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect();
    let echoed = Call::post(&app, "/v1/echo")
        .bytes("application/octet-stream", payload.clone())
        .send()
        .await
        .must_be(StatusCode::OK);
    assert_eq!(
        echoed.headers[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert_eq!(echoed.body.as_ref(), payload.as_slice());

    // Ana bilgisayar isteği sabit Host ile ve cihaz belirteci olmadan (ağ geçidi siler) görür;
    // izinli başlıklar geçer.
    let seen = Call::get(&app, "/v1/seen")
        .header("x-nasoframe-session", "sentetik-oturum")
        .send()
        .await
        .must_be(StatusCode::OK)
        .json();
    assert_eq!(
        seen["host"],
        format!("nasoframe-{}.local", &host.service.server_id()[..8]).as_str()
    );
    assert_eq!(seen["session"], "sentetik-oturum");
    assert_eq!(seen["device"], id.as_str());
    assert_eq!(seen["has_authorization"], Value::Bool(false));

    // SSE parçaları artımlıdır: ilk parça, akış bitmeden okunur.
    let mut stream = Call::get(&app, "/v1/stream")
        .header("accept", "text/event-stream")
        .stream()
        .await;
    assert_eq!(stream.status, StatusCode::OK);
    assert_eq!(stream.headers[header::CONTENT_TYPE], "text/event-stream");
    let first = stream.read_until("data: ilk\n\n").await.to_owned();
    assert_eq!(first, "data: ilk\n\n", "ana bilgisayar henüz bekliyor");
    host.surface.release.add_permits(1);
    assert_eq!(
        stream.finish().await,
        "data: ilk\n\ndata: ikinci\n\ndata: son\n\n"
    );
    assert_eq!(host.surface.proxied(), 3);

    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_errors_are_mapped() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;

    // Yerelde reddedilenler ağa çıkmadan 400 olur: bozuk URI, telefon teklifi, geçmiş süre.
    let phone = host
        .service
        .start_pairing(DeviceKind::Phone, None)
        .await
        .unwrap()
        .payload_uri;
    let offer = host.seat_offer().await;
    let expired = tamper(&offer, "exp", json!(1));
    for uri in [
        "bu bir bağlantı değil",
        "https://example.invalid/pair",
        "nasoframe://pair?d=!",
        phone.as_str(),
        expired.as_str(),
    ] {
        let reply = post_pair(&app, uri, "Koltuk").await;
        assert_local_error(
            &reply,
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Eşleştirme bağlantısı geçersiz ya da süresi dolmuş.",
        );
    }
    // Geçersiz cihaz adı da ağa çıkmadan reddedilir ve kodu tüketmez.
    let too_long = "a".repeat(65);
    for name in ["", too_long.as_str(), "ad\nsatır"] {
        let reply = post_pair(&app, &offer, name).await;
        assert_local_error(
            &reply,
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Cihaz adı 1–64 karakter olmalı.",
        );
    }
    // Yanlış alanlı, eksik, bozuk ya da yanlış türde gövde: 400.
    let bodies: [(&str, Vec<u8>); 6] = [
        (
            "application/json",
            serde_json::to_vec(&json!({"uri": offer, "device_name": "Koltuk", "fazla": 1}))
                .unwrap(),
        ),
        (
            "application/json",
            serde_json::to_vec(&json!({"uri": offer})).unwrap(),
        ),
        (
            "application/json",
            serde_json::to_vec(&json!({"uri": 5, "device_name": "Koltuk"})).unwrap(),
        ),
        ("application/json", b"{ bozuk".to_vec()),
        ("application/json", Vec::new()),
        (
            "text/plain",
            serde_json::to_vec(&json!({"uri": offer, "device_name": "Koltuk"})).unwrap(),
        ),
    ];
    for (content_type, body) in bodies {
        let reply = Call::post(&app, "/seat/v1/pair")
            .bytes(content_type, body)
            .send()
            .await;
        assert_local_error(
            &reply,
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "İstek gövdesi geçersiz.",
        );
    }
    // 16 KiB'tan büyük gövde: 413.
    let oversized = format!(r#"{{"uri":"{}","device_name":"x"}}"#, "a".repeat(20 * 1024));
    let reply = Call::post(&app, "/seat/v1/pair")
        .bytes("application/json", oversized.into_bytes())
        .send()
        .await;
    assert_local_error(
        &reply,
        StatusCode::PAYLOAD_TOO_LARGE,
        ErrorCode::InvalidInput,
        "İstek gövdesi geçersiz.",
    );
    assert_eq!(app.status(), SeatStatus::Unpaired);
    assert!(!dir.path().join("seat.bin").exists());

    // Yanlış kod ana bilgisayarda reddedilir (403); gerçek teklif ise kullanılabilir kalır.
    let wrong = tamper(&offer, "code", json!("0".repeat(32)));
    assert_local_error(
        &post_pair(&app, &wrong, "Koltuk").await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "Eşleştirme kodu kabul edilmedi; ana bilgisayarda yeni bir koltuk eşleştirmesi başlatın.",
    );
    assert_eq!(app.status(), SeatStatus::Unpaired);
    assert!(!dir.path().join("seat.bin").exists());
    post_pair(&app, &offer, "Koltuk")
        .await
        .must_be(StatusCode::OK);
    assert_eq!(app.status(), SeatStatus::Pending);
    pending_seat(&host).await;

    // Zaten eşleşmişken ikinci eşleştirme: 409.
    let second = post_pair(&app, &host.seat_offer().await, "Koltuk 2").await;
    assert_local_error(
        &second,
        StatusCode::CONFLICT,
        ErrorCode::Conflict,
        "Koltuk zaten eşleşmiş; önce eşleşmeyi kaldırın.",
    );
    assert_eq!(app.status(), SeatStatus::Pending);

    // Ana bilgisayarda süresi dolan teklif de aynı 403'ü verir. Teklifteki süre koltuğun
    // gerçek saatiyle hâlâ geçerlidir; yalnız ana bilgisayarın saati ilerler.
    forget(&app).await;
    let late = host.seat_offer().await;
    host.clock.advance(301);
    assert_local_error(
        &post_pair(&app, &late, "Koltuk").await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        "Eşleştirme kodu kabul edilmedi; ana bilgisayarda yeni bir koltuk eşleştirmesi başlatın.",
    );
    assert_eq!(app.status(), SeatStatus::Unpaired);

    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forget_returns_to_unpaired_and_allows_repairing() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    pair_and_connect(&host, &app).await;
    assert_forwarded(&probe(&app).await);
    assert_eq!(host.surface.proxied(), 1);
    assert!(dir.path().join("seat.bin").is_file());

    forget(&app).await;
    assert_eq!(app.status(), SeatStatus::Unpaired);
    assert_eq!(
        local_status(&app).await,
        json!({"status": "unpaired", "device_name": null, "server_id": null})
    );
    assert!(!dir.path().join("seat.bin").exists());
    // Ana bilgisayar açık ve eski cihaz kayıtlı olsa da vekil ağa çıkmaz.
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        REVOKED_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), 1);
    // Unutmak yinelenebilir.
    forget(&app).await;
    assert_eq!(app.status(), SeatStatus::Unpaired);

    // Yeni teklifle yeniden eşleşme çalışır.
    pair_and_connect(&host, &app).await;
    assert_forwarded(&probe(&app).await);
    assert_eq!(host.surface.proxied(), 2);
    assert!(dir.path().join("seat.bin").is_file());

    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revocation_is_sticky_and_blocks_forwarding() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    let id = pair_and_connect(&host, &app).await;
    assert_forwarded(&probe(&app).await);

    // Açık bir telefon eşleştirmesi dinleyiciyi açık tutar. Başka cihaz kalmayınca dinleyici
    // kapanır ve koltuk "iptal" yerine "ulaşılamıyor" görür.
    host.service
        .start_pairing(DeviceKind::Phone, None)
        .await
        .unwrap();
    host.service.revoke(&id).await.unwrap();
    wait_status_within(&app, SeatStatus::Revoked, Duration::from_secs(3)).await;
    assert_eq!(local_status(&app).await["status"], "revoked");

    // Yetkisi kaldırılan koltuğun istekleri ağa çıkmaz; durum kendiliğinden düzelmez.
    let before = host.surface.proxied();
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        REVOKED_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), before);
    stays(&app, SeatStatus::Revoked).await;
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        REVOKED_MESSAGE,
    );

    // Yalnız eşleşmeyi kaldırmak durumu temizler; ardından yeniden eşleşmek çalışır.
    forget(&app).await;
    assert_eq!(app.status(), SeatStatus::Unpaired);
    pair_and_connect(&host, &app).await;
    assert_forwarded(&probe(&app).await);

    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn identity_mismatch_is_reported_and_recovers() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    // Keşif yalnız sayaç işi görür: her başarısız tur bir kez çağrılır.
    let discovery = Scripted::new();
    let app = start_seat(dir.path(), discovery.clone()).await;
    let id = pair_and_connect(&host, &app).await;
    let before = last_seen(&host, &id).await;
    app.shutdown().await;

    // Kayıttaki parmak izi bozulur: ana bilgisayar "kimliği değişmiş" görünür.
    let genuine = rewrite_record(dir.path(), |record| {
        let genuine = record.spki.clone();
        let mut digest = BASE64.decode(genuine.as_bytes()).unwrap();
        digest[0] ^= 1;
        record.spki = BASE64.encode(&digest);
        genuine
    });
    // Saat ilerler: belirteç sunulsaydı `last_seen_at` değişirdi.
    host.clock.advance(10);

    let app = start_seat(dir.path(), discovery.clone()).await;
    wait_status(&app, SeatStatus::IdentityChanged).await;
    let rounds = discovery.calls();
    discovery.wait_calls(rounds + 3).await;
    assert_eq!(app.status(), SeatStatus::IdentityChanged);
    assert_eq!(local_status(&app).await["status"], "identity_changed");
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        IDENTITY_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), 0);
    // Cihaz belirteci doğrulanmamış kimliğe hiç gönderilmedi.
    assert_eq!(last_seen(&host, &id).await, before);
    app.shutdown().await;

    // Doğru parmak izi geri yazılınca koltuk yeniden bağlanır; durum yapışkan değildir.
    rewrite_record(dir.path(), |record| record.spki = genuine);
    let app = start_seat(dir.path(), discovery.clone()).await;
    wait_status(&app, SeatStatus::Connected).await;
    assert!(last_seen(&host, &id).await > before);
    assert_forwarded(&probe(&app).await);
    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn identity_recovers_when_the_original_host_returns() {
    // Koltuğun kayıtlı adresi sabit bir aktarıcıdır; arkasındaki makine değişir.
    let relay = Relay::start().await;
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    pair_via(&relay, &host, &app).await;
    assert_forwarded(&probe(&app).await);
    // Hedef önce bırakılır: boşalan kapıyı başka bir süreç alırsa aktarıcı ona bağlanmasın.
    relay.point_at(None);
    let remains = host.stop().await;
    wait_status(&app, SeatStatus::Unreachable).await;

    // Kayıtlı adrese başka bir makine geçer (DHCP ya da sahte ilan): kimliği farklıdır.
    let impostor = Host::start().await;
    impostor
        .service
        .start_pairing(DeviceKind::Seat, None)
        .await
        .unwrap();
    relay.point_at(Some(impostor.port().await));
    wait_status(&app, SeatStatus::IdentityChanged).await;
    assert_local_error(
        &probe(&app).await,
        StatusCode::FORBIDDEN,
        ErrorCode::Forbidden,
        IDENTITY_MESSAGE,
    );
    assert_eq!(impostor.surface.proxied(), 0);
    assert_eq!(remains.surface.proxied(), 1);

    // Sahte makine gider, aktarıcı hedefsiz kalır: kimlik uyuşmazlığı kalkmaz, ulaşılamaz olur.
    relay.point_at(None);
    impostor.stop().await;
    wait_status(&app, SeatStatus::Unreachable).await;

    // Özgün ana bilgisayar geri gelir: güven yenilenmeden, doğrulanan kimlikle durum düzelir.
    let host = remains.reopen(ANY_PORT).await;
    relay.point_at(Some(host.port().await));
    wait_status(&app, SeatStatus::Connected).await;
    assert_forwarded(&probe(&app).await);
    assert_eq!(host.surface.proxied(), 2);

    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rediscovery_follows_host_restart() {
    // Kayıtlı adres sabit bir aktarıcıdır; ana bilgisayarın kendi kapısı yeniden açılışta değişir.
    let relay = Relay::start().await;
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let discovery = Scripted::new();
    let app = start_seat(dir.path(), discovery.clone()).await;
    pair_via(&relay, &host, &app).await;
    let server_id = host.service.server_id().to_owned();
    let spki = host.service.spki_fingerprint().to_owned();

    // Ana bilgisayar kapanır; keşif bir şey bulamazken koltuk ulaşılamaz görür.
    relay.point_at(None);
    let remains = host.stop().await;
    wait_status(&app, SeatStatus::Unreachable).await;
    assert_local_error(
        &probe(&app).await,
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal,
        "Ana bilgisayara ulaşılamıyor.",
    );

    // Aynı dizin ve anahtarla yeniden açılır: aynı TLS kimliği, kayıtlı adresten başka bir kapı.
    let host = remains.reopen(ANY_PORT).await;
    let second_port = host.port().await;
    assert_ne!(second_port, relay.port);
    assert_eq!(host.service.server_id(), server_id);
    assert_eq!(host.service.spki_fingerprint(), spki);
    discovery.answer(Some(Found {
        addrs: vec![LOOPBACK],
        port: second_port,
    }));
    wait_status(&app, SeatStatus::Connected).await;
    assert_forwarded(&probe(&app).await);
    app.shutdown().await;

    // Doğrulanan adres kalıcı kayda yazıldı; güven parmak izinde kaldı.
    let record = load_record(dir.path());
    assert_eq!(record.port, second_port);
    assert_ne!(record.port, relay.port);
    assert_eq!(record.addrs.first(), Some(&LOOPBACK));
    assert_eq!(record.server_id, server_id);
    assert_eq!(record.spki, spki);
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn discovered_address_with_other_identity_is_ignored() {
    // Kayıtlı adres sabit bir aktarıcıdır; ana bilgisayar kapanınca kapısı başkasına geçemez.
    let relay = Relay::start().await;
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let discovery = Scripted::new();
    let app = start_seat(dir.path(), discovery.clone()).await;
    pair_via(&relay, &host, &app).await;
    relay.point_at(None);
    let remains = host.stop().await;
    wait_status(&app, SeatStatus::Unreachable).await;

    // Keşif, başka kimlikli bir makinenin adresini bildirir (sahte ilan).
    let impostor = Host::start().await;
    impostor
        .service
        .start_pairing(DeviceKind::Seat, None)
        .await
        .unwrap();
    let changes = app.subscribe();
    discovery.answer(Some(Found {
        addrs: vec![LOOPBACK],
        port: impostor.port().await,
    }));
    // Bildirilen adres her turda denenir; en az dört tam tur geçsin.
    let rounds = discovery.calls();
    discovery.wait_calls(rounds + 5).await;
    assert_eq!(app.status(), SeatStatus::Unreachable);
    assert!(
        !changes.has_changed().unwrap(),
        "durum hiç değişmemeli (özellikle identity_changed olmamalı)"
    );
    assert_local_error(
        &probe(&app).await,
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal,
        "Ana bilgisayara ulaşılamıyor.",
    );
    assert_eq!(impostor.surface.proxied(), 0);
    app.shutdown().await;

    // Kayıtlı adres ve kapı değişmedi.
    let record = load_record(dir.path());
    assert_eq!(record.port, relay.port);
    assert_eq!(record.addrs, vec![LOOPBACK]);
    impostor.stop().await;
    drop(remains);
}

#[tokio::test(flavor = "multi_thread")]
async fn version_mismatch_blocks_forwarding() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    host.surface
        .seat_protocol
        .store(naso_api::SEAT_PROTOCOL + 1, Ordering::SeqCst);
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    pair_and_wait(&host, &app, SeatStatus::VersionMismatch).await;
    assert_eq!(local_status(&app).await["status"], "version_mismatch");
    assert_local_error(
        &probe(&app).await,
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal,
        MISMATCH_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), 0);

    // Ana bilgisayar uyumlu sürüme gelince koltuk kendiliğinden bağlanır.
    host.surface
        .seat_protocol
        .store(naso_api::SEAT_PROTOCOL, Ordering::SeqCst);
    wait_status(&app, SeatStatus::Connected).await;
    assert_forwarded(&probe(&app).await);
    app.shutdown().await;

    // API sürümü uyuşmazsa da aynı: bağlanırken denetlenir.
    host.surface
        .api_version
        .store(naso_api::API_VERSION + 1, Ordering::SeqCst);
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    wait_status(&app, SeatStatus::VersionMismatch).await;
    assert_local_error(
        &probe(&app).await,
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal,
        MISMATCH_MESSAGE,
    );
    assert_eq!(host.surface.proxied(), 1);
    app.shutdown().await;
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_releases_port_and_store() {
    let host = Host::start().await;
    let dir = tempfile::tempdir().unwrap();
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    pair_and_connect(&host, &app).await;
    assert_forwarded(&probe(&app).await);
    let address = SocketAddr::new(LOOPBACK, port_of(&app));
    assert!(TcpStream::connect(address).await.is_ok());

    app.shutdown().await;
    let refused = TcpStream::connect(address).await;
    assert_eq!(
        refused.expect_err("kapı kapanmalı").kind(),
        ErrorKind::ConnectionRefused
    );

    // Depo kilidi bırakıldı: aynı dizin yeniden açılır ve eşleşme kaydı korunur.
    let record = load_record(dir.path());
    assert_eq!(record.server_id, host.service.server_id());

    // Yeniden başlayan koltuk kayıtlı eşleşmeyle bağlanır; kapı yenidir.
    let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
    wait_status(&app, SeatStatus::Connected).await;
    assert_forwarded(&probe(&app).await);
    app.shutdown().await;
    host.stop().await;
}

/// Bozuk ya da başka anahtarla yazılmış `seat.bin` açılışı engellememeli (ADR 0022): kayıt
/// silinmeden kenara alınır ve koltuk eşleşmemiş açılır.
#[tokio::test(flavor = "multi_thread")]
async fn unreadable_record_starts_unpaired_and_is_set_aside() {
    for foreign_key in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        if foreign_key {
            let store = SeatStore::open_with_key(dir.path(), &[8; 32]).unwrap();
            store.save(b"sentetik kayit").unwrap();
        } else {
            std::fs::write(dir.path().join("seat.bin"), b"bozuk").unwrap();
        }
        let app = start_seat(dir.path(), Arc::new(NoDiscovery)).await;
        assert_eq!(app.status(), SeatStatus::Unpaired);
        assert_eq!(local_status(&app).await["status"], "unpaired");
        assert!(!dir.path().join("seat.bin").exists());
        assert!(dir.path().join("seat.bin.invalid").exists());
        app.shutdown().await;
    }
}
