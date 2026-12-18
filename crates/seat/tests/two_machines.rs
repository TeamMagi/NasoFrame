//! ADR 0022 kabul testi: "iki makineli" klinik.
//!
//! Ana bilgisayar ve koltuk(lar) aynı süreçte çalışır ama birbirinden bağımsızdır: her biri kendi
//! geçici veri dizinine, kendi şifreli depolarına ve kendi TLS kimliğine sahiptir; konuşmaları
//! gerçek TCP/TLS üzerindendir. Ana bilgisayarın cihaz dinleyicisi, varsa yerel ağ (LAN)
//! adresine bağlanır (yoksa loopback'e); koltuk yalnız QR'daki parmak iziyle güvenir.
//!
//! * Ana bilgisayar: `naso-host` bileşiminin aynısı (depolar, kimlik, `LinkService`, koltuk yüzeyi,
//!   oturum kapısı, yerel API); gerçek çalışan yerine sahte hat (`FakeRunner`) koşar.
//! * Koltuk: `SeatApp` (yerel vekil dahil). Ağ düzeyi denetimlerde sabitlenmiş TLS ile doğrudan
//!   konuşan ham bir cihaz kullanılır.
//!
//! Bütün veri sentetiktir. Belirteç, eşleştirme kodu ve parola hiçbir assert mesajına ya da
//! çıktıya yazılmaz; yanıt gövdeleri de basılmaz (yalnız sabit hata iletisi). Durum beklemeleri
//! sabit uyku yerine durum bildirimlerine bağlıdır ve her bekleme üst sınırlıdır.

use std::{
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER};
use http_body_util::{BodyExt, Full};
use hyper::{
    Request,
    body::{Bytes, Incoming},
    client::conn::http1,
    header::HeaderMap,
};
use hyper_util::rt::TokioIo;
use naso_api::{
    API_VERSION, AppState, FakeConfig, FakeRunner, LicenseControl, LicenseHandle, SEAT_PROTOCOL,
    SESSION_HEADER, SecurityPolicy, SessionToken,
};
use naso_auth::AuthService;
use naso_contracts::{JOB_SCHEMA_VERSION, JobRequest, MediaInput, MediaKind, QualityMode};
use naso_license::{LicenseClaims, LicenseKey, LicenseState, ManagerError};
use naso_link::{Clock, DeviceKind, LinkConfig, LinkService};
use naso_queue::{JobQueue, SqliteJobQueue};
use naso_seat::{
    NoDiscovery, Offer, SeatApp, SeatConfig, SeatDeviceState, SeatError, SeatKey, SeatPlatform,
    SeatRecord, SeatStatus, Target, Timeouts, connect, me, pair,
};
use naso_store::{ClinicStore, FileStore, JobStore, LinkStore, UserStore};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::{OnceCell, oneshot},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};
use zeroize::Zeroizing;

const HOST_KEY: [u8; 32] = [11; 32];
const SEAT_KEY: [u8; 32] = [22; 32];
/// Yerel API'nin sentetik kabuk belirteci (64 küçük onaltılık karakter).
const SHELL_TOKEN: &str = "5a17c0de5a17c0de5a17c0de5a17c0de5a17c0de5a17c0de5a17c0de5a17c0de";
const ADMIN: &str = "yonetici";
const PASSWORD: &str = "sentetik-yonetici-parolasi";
const LICENSE_KEY: &str = "NF-AAAAA-BBBBB-CCCCC-DDDDD";
const OFFER_PREFIX: &str = "nasoframe://pair?d=";
/// Bir durumun ya da olayın beklenebileceği en uzun süre.
const WAIT: Duration = Duration::from_secs(10);
/// Parola özeti hata ayıklama derlemesinde yavaştır; tek bir HTTP çağrısı için geniş üst sınır.
const HTTP_WAIT: Duration = Duration::from_secs(60);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("saat 1970'ten sonra olmalı")
        .as_secs()
}

fn timeouts() -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(3),
        handshake: Duration::from_secs(10),
        request: Duration::from_secs(30),
    }
}

/// Gerçek saatten başlayan, elle ilerletilen ana bilgisayar saati: bir dakikadaki eşleştirme
/// deneme sınırını beklemeden aşmak içindir. Başlangıç gerçek zamandır; çünkü teklifin `exp`
/// alanı koltuğun gerçek saatiyle karşılaştırılır.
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

/// Ana bilgisayarın dinleyeceği özel (LAN) adres; bulunamazsa loopback.
/// UDP `connect` paket göndermez, yalnız çıkış arayüzünü seçtirir.
fn lan_address() -> IpAddr {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("192.0.2.1:9")?;
            socket.local_addr()
        })
        .map(|address| address.ip())
        .ok()
        .filter(|ip| matches!(ip, IpAddr::V4(ip) if ip.is_private()))
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

// ---------------------------------------------------------------------------------------------
// HTTP istemcisi: taşıma katmanından bağımsız istek tarifi, yanıt ve olay akışı
// ---------------------------------------------------------------------------------------------

/// Bir HTTP isteğinin taşımadan bağımsız tarifi.
#[derive(Clone)]
struct Req {
    method: &'static str,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    anonymous: bool,
}

impl Req {
    fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            headers: Vec::new(),
            body: Vec::new(),
            anonymous: false,
        }
    }

    fn get(path: impl Into<String>) -> Self {
        Self::new("GET", path)
    }

    fn post(path: impl Into<String>) -> Self {
        Self::new("POST", path)
    }

    fn patch(path: impl Into<String>) -> Self {
        Self::new("PATCH", path)
    }

    fn delete(path: impl Into<String>) -> Self {
        Self::new("DELETE", path)
    }

    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    fn has(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
    }

    fn session(self, session: &str) -> Self {
        self.header(SESSION_HEADER, session)
    }

    fn json(mut self, value: &Value) -> Self {
        self.body = serde_json::to_vec(value).expect("JSON yazılabilmeli");
        self.header("content-type", "application/json")
    }

    fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    /// Cihaz ya da kabuk belirteci göndermez.
    fn anonymous(mut self) -> Self {
        self.anonymous = true;
        self
    }

    /// Hedefin `Host` başlığı ve belirteciyle gönderilebilir isteği kurar; istekte açıkça verilen
    /// `Host` ve `Authorization` başlıkları varsayılanların yerine geçer.
    fn build(&self, host: &str, bearer: &str) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(self.method)
            .uri(self.path.as_str())
            .header("connection", "close");
        if !self.has("host") {
            builder = builder.header("host", host);
        }
        if !self.anonymous && !self.has("authorization") {
            builder = builder.header("authorization", format!("Bearer {bearer}"));
        }
        for (name, value) in &self.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        builder
            .body(Full::new(Bytes::from(self.body.clone())))
            .expect("istek kurulabilmeli")
    }
}

/// Tamamı okunmuş yanıt. Hata ayıklama çıktısı yoktur: gövde (belirteç içerebilir) basılmaz.
struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("yanıt gövdesi JSON olmalı")
    }

    /// Sunucunun sabit hata iletisi (varsa); başarı gövdeleri `message` alanı taşımaz.
    fn note(&self) -> String {
        serde_json::from_slice::<Value>(&self.body)
            .ok()
            .and_then(|value| value["message"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    #[track_caller]
    fn must(self, status: u16, step: &str) -> Self {
        assert!(
            self.status == status,
            "{step}: beklenen HTTP {status}, gelen {} ({})",
            self.status,
            self.note()
        );
        self
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

type Sender = http1::SendRequest<Full<Bytes>>;

async fn handshake<S>(stream: S) -> (Sender, AbortOnDrop)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, connection) = http1::handshake::<_, Full<Bytes>>(TokioIo::new(stream))
        .await
        .expect("HTTP el sıkışması tamamlanmalı");
    let task = tokio::spawn(async move {
        let _ = connection.await;
    });
    (sender, AbortOnDrop(task))
}

/// Tek istek, tek bağlantı; yanıt gövdesi sonuna kadar okunur.
async fn exchange<S>(stream: S, request: Request<Full<Bytes>>) -> Reply
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    timeout(HTTP_WAIT, async move {
        let (mut sender, _task) = handshake(stream).await;
        let response = sender
            .send_request(request)
            .await
            .expect("istek gönderilebilmeli");
        let (parts, body) = response.into_parts();
        let body = body
            .collect()
            .await
            .expect("yanıt gövdesi okunabilmeli")
            .to_bytes();
        Reply {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: body.to_vec(),
        }
    })
    .await
    .expect("HTTP isteği zamanında tamamlanmalı")
}

/// Sunucu tarafı olayı (SSE): `id` ve `data` alanları; yorum satırları (canlılık) atlanır.
struct SseEvent {
    id: Option<String>,
    data: String,
}

enum Next {
    Event(SseEvent),
    /// Akış kapandı (uç uca ya da kesilerek).
    Closed,
    /// Süre içinde ne olay geldi ne de akış kapandı.
    Idle,
}

/// Açık bir olay akışı. Düşürülünce bağlantı kesilir.
struct EventStream {
    body: Incoming,
    buffer: Vec<u8>,
    ended: bool,
    _sender: Sender,
    _task: AbortOnDrop,
}

impl EventStream {
    async fn next(&mut self, wait: Duration) -> Next {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(event) = take_event(&mut self.buffer) {
                return Next::Event(event);
            }
            if self.ended {
                return Next::Closed;
            }
            let Ok(frame) = timeout_at(deadline, self.body.frame()).await else {
                return Next::Idle;
            };
            match frame {
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        self.buffer.extend_from_slice(&data);
                    }
                }
                Some(Err(_)) | None => self.ended = true,
            }
        }
    }

    /// Akışı sonuna kadar okur; en geç `limit` içinde bitmelidir.
    async fn drain(&mut self, limit: Duration, step: &str) -> Vec<SseEvent> {
        let deadline = Instant::now() + limit;
        let mut events = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.next(remaining).await {
                Next::Event(event) => events.push(event),
                Next::Closed => return events,
                Next::Idle => panic!("{step}: akış {limit:?} içinde bitmedi"),
            }
        }
    }

    /// Akışın en geç `limit` içinde kapandığını doğrular; kapanmadan gelen olaylar yutulur.
    async fn expect_closed(&mut self, limit: Duration, step: &str) {
        let deadline = Instant::now() + limit;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.next(remaining).await {
                Next::Closed => return,
                Next::Event(_) if Instant::now() < deadline => {}
                Next::Event(_) | Next::Idle => panic!("{step}: akış {limit:?} içinde kapanmadı"),
            }
        }
    }
}

fn take_event(buffer: &mut Vec<u8>) -> Option<SseEvent> {
    while let Some(end) = buffer.windows(2).position(|pair| pair == b"\n\n") {
        let block: Vec<u8> = buffer.drain(..end + 2).collect();
        let text = String::from_utf8_lossy(&block[..end]);
        let mut id = None;
        let mut data = String::new();
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("id:") {
                id = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("data:") {
                data.push_str(value.trim_start());
            }
        }
        if id.is_some() || !data.is_empty() {
            return Some(SseEvent { id, data });
        }
    }
    None
}

/// Bir olay akışı isteğinin sonucu: ya akış açıldı ya da istek reddedildi.
enum Opened {
    Stream(Box<EventStream>),
    Refused(Reply),
}

impl Opened {
    #[track_caller]
    fn stream(self, step: &str) -> EventStream {
        match self {
            Self::Stream(stream) => *stream,
            Self::Refused(reply) => panic!(
                "{step}: akış açılmadı (HTTP {}, {})",
                reply.status,
                reply.note()
            ),
        }
    }

    #[track_caller]
    fn refused(self, status: u16, step: &str) -> Reply {
        match self {
            Self::Refused(reply) => reply.must(status, step),
            Self::Stream(_) => panic!("{step}: akış reddedilmeliydi"),
        }
    }
}

async fn open_stream<S>(stream: S, request: Request<Full<Bytes>>) -> Opened
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    timeout(HTTP_WAIT, async move {
        let (mut sender, task) = handshake(stream).await;
        let response = sender
            .send_request(request)
            .await
            .expect("istek gönderilebilmeli");
        let (parts, body) = response.into_parts();
        let is_stream = parts.status.as_u16() == 200
            && parts
                .headers
                .get("content-type")
                .is_some_and(|value| value.as_bytes().starts_with(b"text/event-stream"));
        if is_stream {
            return Opened::Stream(Box::new(EventStream {
                body,
                buffer: Vec::new(),
                ended: false,
                _sender: sender,
                _task: task,
            }));
        }
        let bytes = body
            .collect()
            .await
            .expect("yanıt gövdesi okunabilmeli")
            .to_bytes();
        Opened::Refused(Reply {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: bytes.to_vec(),
        })
    })
    .await
    .expect("HTTP isteği zamanında tamamlanmalı")
}

/// İstek gönderilebilen uç: yerel vekil, ham cihaz ya da ana bilgisayarın yerel API'si.
trait Peer {
    async fn send(&self, request: Req) -> Reply;
}

// ---------------------------------------------------------------------------------------------
// Lisans yönetimi taklidi
// ---------------------------------------------------------------------------------------------

/// Testin değiştirdiği ve gözlediği sentetik lisans durumu.
struct LicenseProbe {
    state: Mutex<LicenseState>,
    calls: AtomicUsize,
}

impl LicenseProbe {
    fn new(state: LicenseState) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            calls: AtomicUsize::new(0),
        })
    }

    fn set(&self, state: LicenseState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// Etkinleştirme, yenileme ve bırakma çağrılarının toplamı.
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

/// Ağ kullanmayan lisans yöneticisi: durumu `LicenseProbe` verir, değiştiren çağrıları sayar.
struct LicenseStub(Arc<LicenseProbe>);

impl LicenseControl for LicenseStub {
    fn status(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        Ok(self
            .0
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    fn activate(&mut self, _key: LicenseKey, _now: i64) -> Result<LicenseState, ManagerError> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        Err(ManagerError::Missing)
    }

    fn refresh(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        Err(ManagerError::Missing)
    }

    fn deactivate(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        Err(ManagerError::Missing)
    }
}

fn valid_license(seats: u32) -> LicenseState {
    LicenseState::Valid(LicenseClaims {
        schema_version: 1,
        license_id: "sentetik-lisans".into(),
        install_public_key: "sentetik-kurulum".into(),
        clinic_name: "Sentetik Klinik".into(),
        seats,
        issued_at: 1,
        expires_at: 4_000_000_000,
        offline_until: 3_000_000_000,
    })
}

// ---------------------------------------------------------------------------------------------
// Ana bilgisayar
// ---------------------------------------------------------------------------------------------

struct HostOptions {
    fake: FakeConfig,
    clock: Option<Arc<TestClock>>,
    license: Option<Arc<LicenseProbe>>,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            fake: FakeConfig::instant(),
            clock: None,
            license: None,
        }
    }
}

/// Aşamaları uzun süren (yaklaşık 24 sn) bir hat: açık akışlar işin bitmesiyle kapanmasın.
fn long_job() -> HostOptions {
    HostOptions {
        fake: FakeConfig {
            steps_per_stage: 40,
            step_delay: Duration::from_millis(100),
        },
        ..HostOptions::default()
    }
}

/// Bir veri dizininde şifreli dosya ve bağlantı depolarını açar; dinleyici yerel ağ adresindedir.
async fn open_link(
    dir: &Path,
    clock: Option<Arc<TestClock>>,
) -> (Arc<LinkService>, Arc<FileStore>) {
    let files = Arc::new(FileStore::open_with_key(dir, &HOST_KEY).expect("dosya deposu açılmalı"));
    let store = LinkStore::open_with_key(dir, &HOST_KEY).expect("bağlantı deposu açılmalı");
    let mut config = LinkConfig {
        bind_addr: SocketAddr::new(lan_address(), 0),
        mdns: false,
        ..LinkConfig::default()
    };
    if let Some(clock) = clock {
        config.clock = clock;
    }
    let link = LinkService::open(store, files.clone(), config)
        .await
        .expect("bağlantı servisi açılmalı");
    (Arc::new(link), files)
}

/// `naso-host` bileşiminin test kopyası: depolar, kimlik, bağlantı, koltuk yüzeyi, yerel API.
struct HostNode {
    link: Arc<LinkService>,
    files: Arc<FileStore>,
    queue: Arc<SqliteJobQueue>,
    api: SocketAddr,
    created: OnceCell<()>,
    admin: OnceCell<String>,
    stop: Option<oneshot::Sender<()>>,
    server: Option<JoinHandle<std::io::Result<()>>>,
    runner: Option<FakeRunner>,
    dir: TempDir,
}

impl HostNode {
    async fn start(options: HostOptions) -> Self {
        let dir = tempfile::tempdir().expect("ana bilgisayar dizini");
        let jobs = JobStore::open_with_key(dir.path(), &HOST_KEY).expect("iş deposu açılmalı");
        let users =
            UserStore::open_with_key(dir.path(), &HOST_KEY).expect("kullanıcı deposu açılmalı");
        let clinic =
            ClinicStore::open_with_key(dir.path(), &HOST_KEY).expect("klinik deposu açılmalı");
        let (link, files) = open_link(dir.path(), options.clock.clone()).await;
        // Kurucu sahte bir parolayı özetler; engelleyici iş parçacığında çalıştırılır.
        let auth = tokio::task::spawn_blocking(move || AuthService::new(users))
            .await
            .expect("parola özeti görevi tamamlanmalı")
            .expect("kimlik servisi kurulmalı");
        let queue = Arc::new(SqliteJobQueue::new(jobs));
        let mut state = AppState::new(queue.clone())
            .with_token(SessionToken::new(SHELL_TOKEN).expect("kabuk belirteci geçerli olmalı"))
            .with_security(SecurityPolicy::local_default())
            .with_auth(auth)
            .with_clinic(Arc::new(clinic), files.clone())
            .with_link(link.clone());
        if let Some(probe) = &options.license {
            state = state.with_license(LicenseHandle::new(LicenseStub(probe.clone())));
        }
        let surface = naso_api::seat_router(state.clone()).expect("koltuk yüzeyi kurulmalı");
        assert!(link.attach_seat_surface(surface));
        let gate = state.seat_session_gate().expect("oturum kapısı olmalı");
        assert!(link.set_session_gate(gate));
        state.recover_clinic().await;
        let runner = FakeRunner::spawn(queue.clone(), options.fake);
        let listener = naso_api::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("loopback dinleyicisi açılmalı");
        let api = listener.local_addr().expect("dinleyici adresi");
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(naso_api::serve(listener, state, async move {
            let _ = stopped.await;
        }));
        Self {
            link,
            files,
            queue,
            api,
            created: OnceCell::new(),
            admin: OnceCell::new(),
            stop: Some(stop),
            server: Some(server),
            runner: Some(runner),
            dir,
        }
    }

    /// Yerel API'ye kabuk belirteciyle, oturum eklemeden gider.
    async fn send_plain(&self, request: Req) -> Reply {
        let stream = TcpStream::connect(self.api)
            .await
            .expect("yerel API'ye bağlanılmalı");
        let host = format!("127.0.0.1:{}", self.api.port());
        exchange(stream, request.build(&host, SHELL_TOKEN)).await
    }

    /// İlk kullanıcıyı (yönetici) kurar; bir parola özeti. Tekrar çağrılırsa bir şey yapmaz.
    async fn create_admin(&self) {
        self.created
            .get_or_init(|| async {
                let body = json!({
                    "username": ADMIN,
                    "display_name": "Sentetik Yönetici",
                    "password": PASSWORD,
                });
                self.send_plain(Req::post("/v1/auth/setup").json(&body))
                    .await
                    .must(201, "yönetici kurulumu");
            })
            .await;
    }

    /// Yönetici oturumu. İlk çağrıda kurulum ve giriş yapılır (iki parola özeti); kurulumdan
    /// sonra `send` bu oturumu kendiliğinden ekler.
    async fn admin(&self) -> &str {
        self.admin
            .get_or_init(|| async {
                self.create_admin().await;
                let body = json!({"username": ADMIN, "password": PASSWORD});
                let reply = self
                    .send_plain(Req::post("/v1/auth/login").json(&body))
                    .await
                    .must(200, "yönetici girişi");
                reply.json()["session"]
                    .as_str()
                    .expect("oturum belirteci")
                    .to_owned()
            })
            .await
    }

    /// Eşleştirme başlatma isteği (`phone` ya da `seat`); yanıt yorumlanmadan döner.
    async fn pairing_request(&self, kind: &str) -> Reply {
        let request = if kind == "phone" {
            Req::post("/v1/link/pairings")
        } else {
            Req::post("/v1/link/pairings").json(&json!({"kind": kind}))
        };
        self.send(request).await
    }

    /// Eşleştirme QR'ının metnini (`nasoframe://pair?d=…`) verir.
    async fn open_pairing(&self, kind: &str) -> String {
        let reply = self
            .pairing_request(kind)
            .await
            .must(200, "eşleştirme başlatma");
        reply.json()["uri"].as_str().expect("QR metni").to_owned()
    }

    async fn devices(&self) -> Vec<Value> {
        self.send(Req::get("/v1/link/devices"))
            .await
            .must(200, "cihaz listesi")
            .json()
            .as_array()
            .expect("cihaz dizisi")
            .clone()
    }

    async fn device_id(&self, name: &str) -> String {
        self.devices()
            .await
            .iter()
            .find(|device| device["name"] == name)
            .and_then(|device| device["id"].as_str())
            .expect("cihaz listede olmalı")
            .to_owned()
    }

    async fn try_approve(&self, id: &str) -> Reply {
        self.send(Req::post(format!("/v1/link/devices/{id}/approve")))
            .await
    }

    async fn approve(&self, id: &str) {
        self.try_approve(id).await.must(204, "cihaz onayı");
    }

    /// Kuyruğa doğrudan sentetik bir iş koyar (klinik akışı dışında akış denemeleri için).
    fn submit_job(&self) -> String {
        let status = self
            .queue
            .submit(JobRequest {
                schema_version: JOB_SCHEMA_VERSION,
                quality: QualityMode::Fast,
                media: vec![MediaInput {
                    file_id: "sentetik-dosya".into(),
                    kind: MediaKind::Photo,
                    view: None,
                }],
            })
            .expect("iş kabul edilmeli");
        status.job_id.0
    }

    async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        // Çalışan işi iptal eder.
        drop(self.runner.take());
        if let Some(mut server) = self.server.take()
            && timeout(Duration::from_secs(3), &mut server).await.is_err()
        {
            server.abort();
            let _ = server.await;
        }
        self.link.shutdown().await;
    }
}

impl Peer for HostNode {
    /// Yönetici kurulduysa oturumunu ekler (kurulumdan önce uçlar oturum istemez).
    async fn send(&self, request: Req) -> Reply {
        if self.created.initialized() && !request.has(SESSION_HEADER) {
            let session = self.admin().await.to_owned();
            return self.send_plain(request.session(&session)).await;
        }
        self.send_plain(request).await
    }
}

// ---------------------------------------------------------------------------------------------
// Koltuk: SeatApp ve ham cihaz
// ---------------------------------------------------------------------------------------------

/// `SeatApp` ve yerel vekili; kendi dizini ve kendi şifreli kaydı vardır.
struct SeatNode {
    app: SeatApp,
    authority: String,
    dir: TempDir,
}

impl SeatNode {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("koltuk dizini");
        let app = SeatApp::start(SeatConfig {
            timeouts: timeouts(),
            poll_interval: Duration::from_millis(100),
            discoverer: Arc::new(NoDiscovery),
            ..SeatConfig::new(dir.path().to_path_buf(), SeatKey::Fixed(SEAT_KEY))
        })
        .await
        .expect("koltuk uygulaması başlamalı");
        let authority = app
            .base_url()
            .strip_prefix("http://")
            .expect("yerel adres http olmalı")
            .to_owned();
        Self {
            app,
            authority,
            dir,
        }
    }

    async fn open(&self, request: Req) -> Opened {
        let stream = TcpStream::connect(self.authority.as_str())
            .await
            .expect("yerel vekile bağlanılmalı");
        open_stream(stream, request.build(&self.authority, self.app.token())).await
    }

    async fn pair(&self, uri: &str, name: &str) -> Reply {
        self.send(Req::post("/seat/v1/pair").json(&json!({"uri": uri, "device_name": name})))
            .await
    }

    async fn local_status(&self) -> Value {
        self.send(Req::get("/seat/v1/status"))
            .await
            .must(200, "yerel durum")
            .json()
    }

    /// Durum bildirimlerine bağlı, üst sınırlı bekleme.
    async fn wait_status(&self, wanted: SeatStatus) {
        let mut receiver = self.app.subscribe();
        let reached = timeout(WAIT, async {
            loop {
                if *receiver.borrow_and_update() == wanted {
                    return;
                }
                if receiver.changed().await.is_err() {
                    return;
                }
            }
        })
        .await;
        assert!(
            reached.is_ok() && self.app.status() == wanted,
            "koltuk {wanted:?} durumuna ulaşmadı; son durum {:?}",
            self.app.status()
        );
    }

    /// QR'dan eşleştirir, ana bilgisayarda onaylatır ve bağlı olmasını bekler; cihaz kimliğini verir.
    async fn enroll(&self, host: &HostNode, name: &str) -> String {
        let uri = host.open_pairing("seat").await;
        self.pair(&uri, name).await.must(200, "koltuk eşleştirme");
        assert_eq!(self.app.status(), SeatStatus::Pending);
        let id = host.device_id(name).await;
        host.approve(&id).await;
        self.wait_status(SeatStatus::Connected).await;
        id
    }

    async fn shutdown(self) {
        self.app.shutdown().await;
    }
}

impl Peer for SeatNode {
    async fn send(&self, request: Req) -> Reply {
        let stream = TcpStream::connect(self.authority.as_str())
            .await
            .expect("yerel vekile bağlanılmalı");
        exchange(stream, request.build(&self.authority, self.app.token())).await
    }
}

fn host_label(server_id: &str) -> String {
    format!("nasoframe-{}.local", &server_id[..8])
}

/// `SeatApp`'siz, sabitlenmiş TLS ile doğrudan konuşan cihaz (koltuk ya da telefon).
struct RawDevice {
    target: Target,
    label: String,
    token: String,
    device_id: String,
}

impl RawDevice {
    fn from_record(record: &SeatRecord) -> Self {
        Self {
            target: Target::from_record(record),
            label: host_label(&record.server_id),
            token: record.token().to_owned(),
            device_id: record.device_id.clone(),
        }
    }

    /// QR'dan eşleşir ama onaylanmaz (bekleyen cihaz).
    async fn pair_seat(host: &HostNode, name: &str) -> (Self, SeatRecord) {
        let uri = host.open_pairing("seat").await;
        let offer = Offer::parse(&uri, unix_now()).expect("koltuk teklifi geçerli olmalı");
        let paired = pair(&offer, name, SeatPlatform::Windows, timeouts())
            .await
            .expect("koltuk eşleşmeli");
        assert_eq!(paired.state, SeatDeviceState::Pending);
        (Self::from_record(&paired.record), paired.record)
    }

    /// Koltuk olarak eşleşir, onaylanır ve `me` ile etkin olduğu görülür.
    async fn enroll_seat(host: &HostNode, name: &str) -> Self {
        let (device, record) = Self::pair_seat(host, name).await;
        host.approve(&device.device_id).await;
        let status = me(&record, timeouts()).await.expect("durum sorgusu");
        assert_eq!(status.state, SeatDeviceState::Active);
        device
    }

    /// Telefon olarak (ham protokolle) eşleşir ve onaylanır.
    async fn enroll_phone(host: &HostNode, name: &str) -> Self {
        let uri = host.open_pairing("phone").await;
        let offer = raw_offer(&uri);
        let reply = raw_pair(&offer, &offer.code, "phone", "android", name)
            .await
            .must(200, "telefon eşleştirme");
        let body = reply.json();
        let device = Self {
            target: offer.target(),
            label: host_label(&offer.server_id),
            token: body["token"].as_str().expect("belirteç").to_owned(),
            device_id: body["device_id"]
                .as_str()
                .expect("cihaz kimliği")
                .to_owned(),
        };
        host.approve(&device.device_id).await;
        device
    }

    async fn open(&self, request: Req) -> Opened {
        let (stream, _) = connect(&self.target, timeouts())
            .await
            .expect("sabitlenmiş TLS bağlantısı kurulmalı");
        open_stream(stream, request.build(&self.label, &self.token)).await
    }
}

impl Peer for RawDevice {
    async fn send(&self, request: Req) -> Reply {
        let (stream, _) = connect(&self.target, timeouts())
            .await
            .expect("sabitlenmiş TLS bağlantısı kurulmalı");
        exchange(stream, request.build(&self.label, &self.token)).await
    }
}

// ---------------------------------------------------------------------------------------------
// Ortak yardımcılar
// ---------------------------------------------------------------------------------------------

/// Teklifi parmak izi doğrulamadan, v1 (telefon) teklifleri de dahil okuyan ham ayrıştırıcı.
struct RawOffer {
    server_id: String,
    port: u16,
    addrs: Vec<IpAddr>,
    spki: String,
    code: String,
}

impl RawOffer {
    fn target(&self) -> Target {
        Target {
            server_id: self.server_id.clone(),
            port: self.port,
            addrs: self.addrs.clone(),
            spki: self.spki.clone(),
        }
    }
}

fn offer_json(uri: &str) -> Value {
    let data = uri.strip_prefix(OFFER_PREFIX).expect("QR öneki");
    let bytes = BASE64URL_NOPAD
        .decode(data.as_bytes())
        .expect("QR verisi base64url olmalı");
    serde_json::from_slice(&bytes).expect("QR verisi JSON olmalı")
}

fn raw_offer(uri: &str) -> RawOffer {
    let value = offer_json(uri);
    RawOffer {
        server_id: value["id"].as_str().expect("sunucu kimliği").to_owned(),
        port: u16::try_from(value["port"].as_u64().expect("kapı")).expect("kapı u16 olmalı"),
        addrs: value["addrs"]
            .as_array()
            .expect("adresler")
            .iter()
            .map(|address| address.as_str().expect("adres").parse().expect("IP"))
            .collect(),
        spki: value["spki"].as_str().expect("parmak izi").to_owned(),
        code: value["code"].as_str().expect("kod").to_owned(),
    }
}

/// QR yükünü değiştirip yeniden kodlar (bozuk parmak izi, eksik alan denemeleri için).
fn tamper_uri(uri: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut value = offer_json(uri);
    edit(&mut value);
    format!(
        "{OFFER_PREFIX}{}",
        BASE64URL_NOPAD.encode(&serde_json::to_vec(&value).expect("JSON yazılabilmeli"))
    )
}

/// Parmak izinin tek bir bitini çevirir.
fn flip_bit(spki: &str) -> String {
    let mut digest = BASE64.decode(spki.as_bytes()).expect("parmak izi base64");
    digest[0] ^= 1;
    BASE64.encode(&digest)
}

fn copy_offer(offer: &Offer, spki: &str) -> Offer {
    Offer {
        server_id: offer.server_id.clone(),
        port: offer.port,
        addrs: offer.addrs.clone(),
        spki: spki.to_owned(),
        code: Zeroizing::new(offer.code.as_str().to_owned()),
        expires_at: offer.expires_at,
    }
}

/// Eşleştirme isteğini sabitlenmiş TLS ile ham olarak gönderir (tür ve kod serbest).
async fn raw_pair(offer: &RawOffer, code: &str, kind: &str, platform: &str, name: &str) -> Reply {
    let (stream, _) = connect(&offer.target(), timeouts())
        .await
        .expect("sabitlenmiş TLS bağlantısı kurulmalı");
    let request = Req::post("/link/v1/pair").anonymous().json(&json!({
        "code": code,
        "device_name": name,
        "platform": platform,
        "kind": kind,
    }));
    exchange(stream, request.build(&host_label(&offer.server_id), "")).await
}

/// Koltuk kullanıcısı olarak girer; cihaza bağlı oturum belirtecini verir (bir parola özeti).
async fn login(peer: &impl Peer) -> String {
    let body = json!({"username": ADMIN, "password": PASSWORD});
    let reply = peer
        .send(Req::post("/v1/auth/login").json(&body))
        .await
        .must(200, "koltuk kullanıcı girişi");
    reply.json()["session"]
        .as_str()
        .expect("oturum belirteci")
        .to_owned()
}

/// PNG imzalı, deterministik sentetik "fotoğraf"; gerçek görüntü değildir.
fn synthetic_photo(length: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1A\n".to_vec();
    let rest = length.saturating_sub(bytes.len());
    bytes.extend((0..rest).map(|index| u8::try_from(index % 251).expect("251'den küçük")));
    bytes
}

fn upload_request(capture: &str, photo: &[u8]) -> Value {
    json!({
        "schema_version": 1,
        "capture_id": capture,
        "kind": "photo",
        "view": "front",
        "size": photo.len(),
        "sha256": HEXLOWER.encode(&Sha256::digest(photo)),
    })
}

/// Fotoğrafı iki parça halinde yükler; tamamlanan yüklemenin kimliğini verir.
async fn upload(peer: &impl Peer, session: Option<&str>, capture: &str, photo: &[u8]) -> String {
    let with = |request: Req| match session {
        Some(session) => request.session(session),
        None => request,
    };
    let created = peer
        .send(with(
            Req::post("/link/v1/uploads").json(&upload_request(capture, photo)),
        ))
        .await
        .must(200, "yükleme açma")
        .json();
    let id = created["upload_id"]
        .as_str()
        .expect("yükleme kimliği")
        .to_owned();
    assert_eq!(created["offset"], 0);
    let middle = photo.len() / 2;
    let chunk = |offset: usize, bytes: &[u8]| {
        with(
            Req::patch(format!("/link/v1/uploads/{id}"))
                .header("upload-offset", offset.to_string())
                .header("content-type", "application/octet-stream")
                .body(bytes.to_vec()),
        )
    };
    let first = peer
        .send(chunk(0, &photo[..middle]))
        .await
        .must(200, "ilk parça")
        .json();
    assert_eq!(first["state"], "active");
    assert_eq!(first["offset"], middle);
    let last = peer
        .send(chunk(middle, &photo[middle..]))
        .await
        .must(200, "son parça")
        .json();
    assert_eq!(last["state"], "complete");
    id
}

/// Dizindeki bütün dosyalar (alt dizinler dahil).
fn tree(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).expect("dizin okunabilmeli") {
            let entry = entry.expect("dizin kaydı okunabilmeli");
            if entry.file_type().expect("dosya türü").is_dir() {
                pending.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Sahte ama biçimce geçerli bir oturum belirteci (ana bilgisayarda hiçbir oturuma karşılık gelmez).
fn bogus_session() -> String {
    "ab".repeat(32)
}

// ---------------------------------------------------------------------------------------------
// Senaryolar
// ---------------------------------------------------------------------------------------------

/// 1. Koltuk eşleşir, onaylanır ve klinik akışın tamamını ana bilgisayarda yürütür.
#[tokio::test(flavor = "multi_thread")]
async fn seat_pairs_and_runs_the_clinic_flow_end_to_end() {
    let host = HostNode::start(HostOptions {
        fake: FakeConfig {
            steps_per_stage: 3,
            step_delay: Duration::from_millis(40),
        },
        ..HostOptions::default()
    })
    .await;
    host.admin().await;
    let seat = SeatNode::start().await;

    // İki ayrı makine: ayrı dizinler; koltuk eşleşmemişken vekil hiçbir şeye aracılık etmez.
    assert!(naso_seat::host_data_exists(host.dir.path()));
    assert!(!naso_seat::host_data_exists(seat.dir.path()));
    assert_eq!(
        seat.local_status().await,
        json!({"status": "unpaired", "device_name": null, "server_id": null})
    );
    seat.send(Req::get("/v1/health"))
        .await
        .must(403, "eşleşmemiş vekil");

    // Yönetici koltuk QR'ı üretir; koltuk eşleşir ve yönetici onayını bekler.
    let uri = host.open_pairing("seat").await;
    let paired = seat
        .pair(&uri, "Sentetik Koltuk 1")
        .await
        .must(200, "koltuk eşleştirme")
        .json();
    assert_eq!(paired["status"], "pending");
    assert_eq!(paired["server_id"], host.link.server_id());
    seat.send(Req::get("/v1/health"))
        .await
        .must(403, "onaysız koltuk");
    let devices = host.devices().await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["kind"], "seat");
    assert_eq!(devices[0]["state"], "pending");
    assert_eq!(devices[0]["name"], "Sentetik Koltuk 1");
    let device_id = devices[0]["id"].as_str().expect("cihaz kimliği").to_owned();
    host.approve(&device_id).await;
    seat.wait_status(SeatStatus::Connected).await;
    assert_eq!(host.devices().await[0]["state"], "active");

    // Sürüm uyumu ve oturum: kullanıcı oturumu olmadan klinik uçları kapalıdır; bu bir cihaz
    // iptali sayılmaz (koltuk bağlı kalır).
    let health = seat
        .send(Req::get("/v1/health"))
        .await
        .must(200, "sağlık")
        .json();
    assert_eq!(health["api_version"], API_VERSION);
    assert_eq!(health["seat_protocol"], SEAT_PROTOCOL);
    seat.send(Req::get("/v1/patients"))
        .await
        .must(401, "oturumsuz hasta listesi");
    assert_eq!(seat.app.status(), SeatStatus::Connected);
    let session = login(&seat).await;
    let status = seat
        .send(Req::get("/v1/auth/status").session(&session))
        .await
        .must(200, "oturum durumu")
        .json();
    assert_eq!(status["user"]["username"], ADMIN);
    // Cihaza bağlı oturum yalnız o koltukta geçerlidir.
    host.send_plain(Req::get("/v1/auth/me").session(&session))
        .await
        .must(401, "koltuk oturumu ana bilgisayarın yerel API'sinde");

    // Hasta, rıza, seans.
    let patient = seat
        .send(Req::post("/v1/patients").session(&session).json(&json!({
            "full_name": "Sentetik Hasta",
            "file_number": "SYN-0001",
            "birth_year": 1990,
        })))
        .await
        .must(201, "hasta oluşturma")
        .json();
    let patient_id = patient["id"].as_str().expect("hasta kimliği").to_owned();
    seat.send(
        Req::post(format!("/v1/patients/{patient_id}/consent"))
            .session(&session)
            .json(&json!({"text_version": "v1"})),
    )
    .await
    .must(201, "rıza");
    let clinic_session = seat
        .send(
            Req::post(format!("/v1/patients/{patient_id}/sessions"))
                .session(&session)
                .json(&json!({"label": "Sentetik seans"})),
        )
        .await
        .must(201, "seans oluşturma")
        .json();
    let session_id = clinic_session["id"]
        .as_str()
        .expect("seans kimliği")
        .to_owned();

    // Fotoğraf koltuktan ana bilgisayara iki parça halinde yüklenir.
    let photo = synthetic_photo(2048);
    let upload_id = upload(&seat, Some(&session), "sentetik-cekim-1", &photo).await;
    let uploads = seat
        .send(Req::get("/v1/link/uploads").session(&session))
        .await
        .must(200, "yüklemeler")
        .json();
    let uploads = uploads.as_array().expect("yükleme dizisi");
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0]["id"], upload_id.as_str());
    assert_eq!(uploads[0]["bound"], false);
    assert_eq!(uploads[0]["device_name"], "Sentetik Koltuk 1");
    let file_id = uploads[0]["file_id"]
        .as_str()
        .expect("dosya kimliği")
        .to_owned();
    // Dosya ana bilgisayarın deposundadır ve baytı baytına aynıdır.
    assert_eq!(
        host.files.read(&file_id).expect("dosya okunabilmeli"),
        photo
    );

    // Medya seansa eklenir (yükleme işe bağlanır), iş gönderilir.
    seat.send(
        Req::post(format!("/v1/sessions/{session_id}/media"))
            .session(&session)
            .json(&json!({"file_id": file_id, "kind": "photo", "view": "front"})),
    )
    .await
    .must(200, "medya ekleme");
    let uploads = seat
        .send(Req::get("/v1/link/uploads").session(&session))
        .await
        .must(200, "yüklemeler")
        .json();
    assert_eq!(uploads[0]["bound"], true);
    let accepted = seat
        .send(
            Req::post(format!("/v1/sessions/{session_id}/jobs"))
                .session(&session)
                .json(&json!({"quality": "fast"})),
        )
        .await
        .must(202, "iş gönderme");
    let job = accepted.json()["job_id"]
        .as_str()
        .expect("iş kimliği")
        .to_owned();
    assert_eq!(
        accepted.header("location"),
        Some(format!("/v1/jobs/{job}").as_str())
    );

    // İlerleme olayları vekil üzerinden akar ve iş başarıyla biter.
    let mut stream = seat
        .open(
            Req::get(format!("/v1/jobs/{job}/events"))
                .session(&session)
                .header("accept", "text/event-stream"),
        )
        .await
        .stream("olay akışı");
    let events = stream.drain(Duration::from_secs(60), "iş akışı").await;
    assert!(!events.is_empty());
    let ids: Vec<u64> = events
        .iter()
        .map(|event| {
            event
                .id
                .as_deref()
                .expect("olay kimliği")
                .parse()
                .expect("olay kimliği sayı olmalı")
        })
        .collect();
    let count = u64::try_from(events.len()).expect("olay sayısı");
    assert_eq!(ids, (1..=count).collect::<Vec<_>>());
    let last: Value = serde_json::from_str(&events[events.len() - 1].data).expect("olay JSON");
    assert_eq!(last["state"], "succeeded");
    let glb = seat
        .send(Req::get(format!("/v1/jobs/{job}/glb")).session(&session))
        .await
        .must(200, "GLB");
    assert_eq!(glb.header("content-type"), Some("model/gltf-binary"));
    assert!(glb.body.starts_with(b"glTF"));

    // Sonuçlar ana bilgisayardadır.
    let job_status = host
        .send(Req::get(format!("/v1/jobs/{job}")))
        .await
        .must(200, "ana bilgisayarda iş")
        .json();
    assert_eq!(job_status["state"], "succeeded");
    let stored = host
        .send(Req::get(format!("/v1/patients/{patient_id}")))
        .await
        .must(200, "ana bilgisayarda hasta")
        .json();
    assert_eq!(stored["full_name"], "Sentetik Hasta");

    // Hasta verisi koltuğun diskine yazılmaz: yalnız şifreli eşleştirme kaydı ve kilidi vardır.
    drop(stream);
    let on_disk = tree(seat.dir.path());
    assert!(on_disk.iter().any(|path| path.ends_with("seat.bin")));
    for path in &on_disk {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("dosya adı");
        assert!(
            name.starts_with("seat."),
            "koltuk dizininde beklenmeyen dosya: {name}"
        );
        let bytes = fs::read(path).expect("dosya okunabilmeli");
        for needle in [
            b"Sentetik Hasta".as_slice(),
            b"SYN-0001",
            b"glTF",
            &photo[8..64],
        ] {
            assert!(
                !contains(&bytes, needle),
                "koltuk diskinde hasta verisi: {name}"
            );
        }
    }

    seat.shutdown().await;
    host.shutdown().await;
}

/// 2. Tür uyuşmazlığı ve yanlış kod eşleştirme kodunu tüketmez; doğru kod bir kez kullanılır.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_kind_and_wrong_code_do_not_consume_the_seat_code() {
    // Kaynak başına dakikada beş eşleştirme denemesi sınırı vardır; saat elle ilerletilir.
    let clock = TestClock::start();
    let host = HostNode::start(HostOptions {
        clock: Some(clock.clone()),
        ..HostOptions::default()
    })
    .await;
    let seat = SeatNode::start().await;

    // A. Telefon QR'ı (v1, tür yok): koltuk istemcisi onu ağa çıkmadan reddeder.
    let phone_uri = host.open_pairing("phone").await;
    assert!(matches!(
        Offer::parse(&phone_uri, unix_now()),
        Err(SeatError::WrongOfferKind)
    ));
    seat.pair(&phone_uri, "Sentetik Koltuk")
        .await
        .must(400, "telefon QR'ı koltukta");
    assert_eq!(seat.app.status(), SeatStatus::Unpaired);
    // Ham istemci koltuk gibi davransa da ana bilgisayar reddeder ve kodu tüketmez.
    let phone_offer = raw_offer(&phone_uri);
    raw_pair(
        &phone_offer,
        &phone_offer.code,
        "seat",
        "windows",
        "Sentetik cihaz",
    )
    .await
    .must(401, "telefon kodu koltuk olarak");
    let phone = raw_pair(
        &phone_offer,
        &phone_offer.code,
        "phone",
        "android",
        "Sentetik telefon",
    )
    .await
    .must(200, "telefon kodu telefon olarak");
    assert_eq!(phone.json()["kind"], "phone");
    clock.advance(61);

    // B. Koltuk kodu: tür ya da kod yanlışsa aynı ve ayırt edilemez ret; kod tüketilmez.
    let seat_uri = host.open_pairing("seat").await;
    let offer = Offer::parse(&seat_uri, unix_now()).expect("koltuk teklifi geçerli olmalı");
    let raw = raw_offer(&seat_uri);
    let wrong_kind = raw_pair(&raw, &raw.code, "phone", "android", "Sentetik cihaz")
        .await
        .must(401, "koltuk kodu telefon olarak");
    let wrong_code = raw_pair(&raw, &"0".repeat(32), "seat", "windows", "Sentetik cihaz")
        .await
        .must(401, "yanlış kod");
    assert_eq!(wrong_kind.body, wrong_code.body);
    // Reddedilen denemeler cihaz oluşturmadı: yalnız önceki telefon var.
    let devices = host.link.devices().await.expect("cihaz listesi");
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].kind, DeviceKind::Phone);

    // Doğru tür ve kodla koltuk eşleşir...
    let paired = pair(&offer, "Sentetik Koltuk", SeatPlatform::Windows, timeouts())
        .await
        .expect("doğru kodla eşleşmeli");
    assert_eq!(paired.state, SeatDeviceState::Pending);
    assert_eq!(paired.record.server_id, host.link.server_id());
    clock.advance(61);
    // ... ve kod tek kullanımlıktır.
    assert!(matches!(
        pair(
            &offer,
            "Sentetik Koltuk 2",
            SeatPlatform::Windows,
            timeouts()
        )
        .await,
        Err(SeatError::CodeRejected)
    ));
    let kinds: Vec<DeviceKind> = host
        .link
        .devices()
        .await
        .expect("cihaz listesi")
        .into_iter()
        .map(|device| device.kind)
        .collect();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&DeviceKind::Phone) && kinds.contains(&DeviceKind::Seat));

    seat.shutdown().await;
    host.shutdown().await;
}

/// 3. Parmak izi tutmayan sunucuya kod hiç gönderilmez.
#[tokio::test(flavor = "multi_thread")]
async fn tampered_fingerprint_never_sends_the_code() {
    let host = HostNode::start(HostOptions::default()).await;
    let seat = SeatNode::start().await;
    let uri = host.open_pairing("seat").await;
    let good = Offer::parse(&uri, unix_now()).expect("koltuk teklifi geçerli olmalı");

    // Bozuk parmak izi: her deneme kimlik uyuşmazlığıyla biter. Altı deneme, bir dakikadaki
    // beş deneme sınırını aşar; ana bilgisayara tek bir istek bile ulaşsaydı ya kod tüketilir
    // ya da sınır dolardı.
    let bad = copy_offer(&good, &flip_bit(&good.spki));
    for _ in 0..6 {
        assert!(matches!(
            pair(&bad, "Sentetik Koltuk", SeatPlatform::Windows, timeouts()).await,
            Err(SeatError::IdentityChanged)
        ));
    }
    assert!(host.link.devices().await.expect("cihaz listesi").is_empty());

    // Sahte sunucu: kendi (geçerli) kodunu taşıyan, ama gerçek ana bilgisayarın parmak iziyle
    // sabitlenmiş bir teklif. Kod sızsaydı sahte sunucuda bekleyen bir cihaz oluşurdu.
    let impostor_dir = tempfile::tempdir().expect("sahte sunucu dizini");
    let (impostor, _files) = open_link(impostor_dir.path(), None).await;
    let ticket = impostor
        .start_pairing(DeviceKind::Seat, None)
        .await
        .expect("sahte sunucu teklifi");
    let rogue = Offer::parse(&ticket.payload_uri, unix_now()).expect("sahte teklif geçerli olmalı");
    let aimed = copy_offer(&rogue, &good.spki);
    assert!(matches!(
        pair(&aimed, "Sentetik Koltuk", SeatPlatform::Windows, timeouts()).await,
        Err(SeatError::IdentityChanged)
    ));
    assert!(impostor.devices().await.expect("cihaz listesi").is_empty());
    // Kontrol: kodun kendisi geçerliydi (kendi parmak iziyle eşleşme sahte sunucuda cihaz açar).
    pair(&rogue, "Sentetik Koltuk", SeatPlatform::Windows, timeouts())
        .await
        .expect("sahte sunucuya kendi parmak iziyle eşleşilebilmeli");
    assert_eq!(impostor.devices().await.expect("cihaz listesi").len(), 1);
    impostor.shutdown().await;

    // Parmak izsiz ya da bozuk teklif ağa hiç çıkmaz; koltuk uygulaması da eşleşmez.
    let without_pin = tamper_uri(&uri, |value| {
        value.as_object_mut().expect("QR nesnesi").remove("spki");
    });
    assert!(matches!(
        Offer::parse(&without_pin, unix_now()),
        Err(SeatError::InvalidOffer)
    ));
    seat.pair(&without_pin, "Sentetik Koltuk")
        .await
        .must(400, "parmak izsiz teklif");
    let flipped = flip_bit(&good.spki);
    let wrong_pin = tamper_uri(&uri, |value| value["spki"] = json!(flipped));
    seat.pair(&wrong_pin, "Sentetik Koltuk")
        .await
        .must(403, "bozuk parmak izli teklif");
    assert_eq!(seat.app.status(), SeatStatus::Unpaired);
    assert!(host.link.devices().await.expect("cihaz listesi").is_empty());

    // Doğru teklif hâlâ geçerlidir: kod hiç tüketilmedi, hız sınırına da takılmadı.
    let paired = pair(&good, "Sentetik Koltuk", SeatPlatform::Windows, timeouts())
        .await
        .expect("doğru parmak iziyle eşleşmeli");
    assert_eq!(paired.state, SeatDeviceState::Pending);
    assert_eq!(host.link.devices().await.expect("cihaz listesi").len(), 1);

    seat.shutdown().await;
    host.shutdown().await;
}

/// 4. Telefon belirteci klinik API'ye ulaşamaz; telefon yolları ise çalışmaya devam eder.
#[tokio::test(flavor = "multi_thread")]
async fn phone_token_cannot_reach_the_clinic_api() {
    let host = HostNode::start(HostOptions::default()).await;
    let seat = RawDevice::enroll_seat(&host, "Sentetik Koltuk").await;
    let phone = RawDevice::enroll_phone(&host, "Sentetik Telefon").await;

    // Telefonun kendi yolları: kimlik ve oturumsuz yükleme.
    let identity = phone
        .send(Req::get("/link/v1/me"))
        .await
        .must(200, "telefon kimliği")
        .json();
    assert_eq!(identity["kind"], "phone");
    upload(&phone, None, "sentetik-telefon-1", &synthetic_photo(1024)).await;
    let uploads = host
        .send(Req::get("/v1/link/uploads"))
        .await
        .must(200, "ana bilgisayarda yüklemeler")
        .json();
    assert_eq!(uploads.as_array().expect("yükleme dizisi").len(), 1);

    // Kontrol: aynı istekler (doğru Host ile) etkin koltukta çalışır.
    seat.send(Req::get("/v1/health"))
        .await
        .must(200, "koltuk için sağlık");
    // Telefon belirteci: kimliği doğrulanır ama klinik yüzey yoktur; oturum başlığı fark etmez.
    let probes = [
        ("GET", "/v1/health"),
        ("GET", "/v1/auth/status"),
        ("POST", "/v1/auth/login"),
        ("GET", "/v1/patients"),
        ("POST", "/v1/patients"),
        ("GET", "/v1/jobs/sentetik/events"),
        ("GET", "/v1/link/uploads"),
        ("GET", "/v1/link/devices"),
        ("POST", "/v1/link/pairings"),
        ("GET", "/v1/users"),
    ];
    for (method, path) in probes {
        let mut request = Req::new(method, path).session(&bogus_session());
        if method == "POST" {
            request = request.json(&json!({}));
        }
        phone.send(request).await.must(404, path);
    }
    // Belirteçsiz istek ise kimlik doğrulamasında kalır.
    let anonymous = phone
        .send(Req::get("/v1/health").anonymous())
        .await
        .must(401, "belirteçsiz istek");
    assert_eq!(anonymous.header("www-authenticate"), Some("Bearer"));
    // Hiçbir ret telefonu kilitlemedi.
    phone
        .send(Req::get("/link/v1/me"))
        .await
        .must(200, "telefon kimliği");

    host.shutdown().await;
}

/// 5. Koltuk yüklemeleri bu cihaza bağlı bir kullanıcı oturumu ister; eksik oturum cihaz iptali değildir.
#[tokio::test(flavor = "multi_thread")]
async fn seat_uploads_need_a_device_bound_session() {
    let host = HostNode::start(HostOptions::default()).await;
    let seat_a = SeatNode::start().await;
    let seat_b = SeatNode::start().await;
    let raw = RawDevice::enroll_seat(&host, "Sentetik Koltuk C").await;
    seat_a.enroll(&host, "Sentetik Koltuk A").await;
    seat_b.enroll(&host, "Sentetik Koltuk B").await;
    host.create_admin().await;
    let session_a = login(&seat_a).await;
    let session_b = login(&seat_b).await;
    let photo = synthetic_photo(1024);
    let create = |session: Option<&str>| {
        let request = Req::post("/link/v1/uploads").json(&upload_request("sentetik-cekim", &photo));
        match session {
            Some(session) => request.session(session),
            None => request,
        }
    };

    // Oturum yoksa: ham cihaz cihaz belirteci değil, kullanıcı oturumu istendiğini görür.
    let reply = raw
        .send(create(None))
        .await
        .must(401, "oturumsuz yükleme (ham)");
    assert_eq!(reply.header("www-authenticate"), Some("NasoFrame-Session"));

    // Eksik, başka koltuğa ait ve bilinmeyen oturumlar reddedilir; koltuk bağlı kalır.
    let bogus = bogus_session();
    for (session, step) in [
        (None, "oturumsuz yükleme"),
        (Some(session_b.as_str()), "başka koltuğun oturumu"),
        (Some(bogus.as_str()), "bilinmeyen oturum"),
    ] {
        seat_a.send(create(session)).await.must(401, step);
        assert_eq!(seat_a.app.status(), SeatStatus::Connected, "{step}");
        seat_a
            .send(Req::get("/v1/health"))
            .await
            .must(200, "koltuk iptal edilmemiş olmalı");
    }

    // Kendi cihazına bağlı oturumla yükleme tamamlanır.
    let id = upload(&seat_a, Some(&session_a), "sentetik-cekim", &photo).await;
    // Parçalar ve durum sorgusu da aynı kapıdan geçer.
    let chunk = Req::patch(format!("/link/v1/uploads/{id}"))
        .header("upload-offset", "0")
        .header("content-type", "application/octet-stream")
        .body(vec![0; 16]);
    seat_a.send(chunk).await.must(401, "oturumsuz parça");
    seat_a
        .send(Req::get(format!("/link/v1/uploads/{id}")))
        .await
        .must(401, "oturumsuz durum sorgusu");
    // Başka koltuk (geçerli kendi oturumuyla bile) bu yüklemeyi göremez.
    seat_b
        .send(Req::get(format!("/link/v1/uploads/{id}")).session(&session_b))
        .await
        .must(404, "başka koltuğun yüklemesi");
    assert_eq!(seat_a.app.status(), SeatStatus::Connected);
    assert_eq!(seat_b.app.status(), SeatStatus::Connected);

    seat_a.shutdown().await;
    seat_b.shutdown().await;
    host.shutdown().await;
}

/// 6. Kullanıcı, cihaz, lisans ve imha uçları koltuklardan gizlidir; ana bilgisayarda çalışır.
#[tokio::test(flavor = "multi_thread")]
async fn forbidden_endpoints_are_hidden_from_seats() {
    let probe = LicenseProbe::new(LicenseState::Disabled);
    let host = HostNode::start(HostOptions {
        license: Some(probe.clone()),
        ..HostOptions::default()
    })
    .await;
    let seat = SeatNode::start().await;
    let device_id = seat.enroll(&host, "Sentetik Koltuk").await;
    let admin = host.admin().await.to_owned();
    let session = login(&seat).await;
    let patient = seat
        .send(
            Req::post("/v1/patients")
                .session(&session)
                .json(&json!({"full_name": "Sentetik Hasta"})),
        )
        .await
        .must(201, "hasta oluşturma")
        .json();
    let patient_id = patient["id"].as_str().expect("hasta kimliği").to_owned();
    let users = host
        .send(Req::get("/v1/users"))
        .await
        .must(200, "ana bilgisayarda kullanıcılar")
        .json();
    let admin_id = users[0]["id"]
        .as_str()
        .expect("kullanıcı kimliği")
        .to_owned();

    // Ana bilgisayarın yerel API'sinde olan, koltukta olmaması gereken işlemler.
    let new_user = json!({
        "username": "yeni",
        "display_name": "Yeni Kullanıcı",
        "role": "admin",
        "password": "yeni-sentetik-parola",
    });
    let hidden: Vec<(&str, String, Option<Value>)> = vec![
        ("POST", "/v1/auth/setup".into(), Some(new_user.clone())),
        ("GET", "/v1/users".into(), None),
        ("POST", "/v1/users".into(), Some(new_user)),
        (
            "PATCH",
            format!("/v1/users/{admin_id}"),
            Some(json!({"role": "assistant"})),
        ),
        ("DELETE", format!("/v1/users/{admin_id}"), None),
        (
            "POST",
            format!("/v1/users/{admin_id}/password"),
            Some(json!({"new_password": "yeni-sentetik-parola"})),
        ),
        ("POST", format!("/v1/users/{admin_id}/totp/reset"), None),
        ("DELETE", format!("/v1/patients/{patient_id}"), None),
        ("GET", format!("/v1/patients/{patient_id}/export"), None),
        (
            "POST",
            "/v1/link/pairings".into(),
            Some(json!({"kind": "seat"})),
        ),
        ("GET", "/v1/link/devices".into(), None),
        (
            "POST",
            format!("/v1/link/devices/{device_id}/approve"),
            None,
        ),
        ("DELETE", format!("/v1/link/devices/{device_id}"), None),
        ("DELETE", format!("/v1/link/uploads/{device_id}"), None),
        (
            "POST",
            "/v1/license/activate".into(),
            Some(json!({"license_key": LICENSE_KEY})),
        ),
        ("POST", "/v1/license/refresh".into(), None),
        ("POST", "/v1/license/deactivate".into(), None),
    ];
    // Var olmayan bir yolun yanıtı: gizli bir yol bundan ayırt edilemez.
    let missing = seat
        .send(Req::get("/v1/hic-yok").session(&session))
        .await
        .must(404, "var olmayan yol");
    for (method, path, body) in hidden {
        let mut request = Req::new(method, path.as_str()).session(&session);
        if let Some(body) = &body {
            request = request.json(body);
        }
        let reply = seat
            .send(request)
            .await
            .must(404, &format!("{method} {path}"));
        assert_eq!(reply.body, missing.body, "{method} {path}");
    }
    // Ana bilgisayarın yönetici oturumu (cihaza bağlı değil) koltukta hiçbir şey açmaz.
    seat.send(Req::get("/v1/patients").session(&admin))
        .await
        .must(401, "yönetici oturumu koltukta");
    // Eşleştirme ve cihaz yolları vekilden de geçmez (yerel ret).
    seat.send(Req::post("/link/v1/pair").json(&json!({})))
        .await
        .must(404, "eşleştirme yolu vekilde");
    seat.send(Req::get("/link/v1/me"))
        .await
        .must(404, "kimlik yolu vekilde");

    // Hiçbiri etki etmedi; koltuk bağlı, hasta ve cihaz yerinde, lisans çağrılmadı.
    assert_eq!(seat.app.status(), SeatStatus::Connected);
    assert_eq!(probe.calls(), 0);
    seat.send(Req::get(format!("/v1/patients/{patient_id}")).session(&session))
        .await
        .must(200, "hasta silinmemiş olmalı");
    let devices = host.devices().await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["state"], "active");
    let users = host
        .send(Req::get("/v1/users"))
        .await
        .must(200, "ana bilgisayarda kullanıcılar")
        .json();
    assert_eq!(users.as_array().expect("kullanıcı dizisi").len(), 1);
    assert_eq!(users[0]["role"], "admin");

    // Kontrol: aynı işlemler ana bilgisayarın yerel API'sinde vardır.
    host.send(Req::post("/v1/auth/setup").json(&json!({
        "username": "ikinci",
        "display_name": "İkinci",
        "password": "ikinci-sentetik-parola",
    })))
    .await
    .must(409, "kurulum zaten yapılmış");
    host.send(Req::get(format!("/v1/patients/{patient_id}/export")))
        .await
        .must(200, "ana bilgisayarda dışa aktarma");
    host.send(Req::post("/v1/license/activate").json(&json!({"license_key": LICENSE_KEY})))
        .await
        .must(409, "ana bilgisayarda lisans etkinleştirme");
    assert_eq!(probe.calls(), 1);
    host.pairing_request("seat")
        .await
        .must(200, "ana bilgisayarda eşleştirme");

    seat.shutdown().await;
    host.shutdown().await;
}

/// 7. İptal açık akışları 5 sn içinde keser, koltuğu `revoked` yapar; diğer koltuk etkilenmez.
#[tokio::test(flavor = "multi_thread")]
async fn revocation_cuts_open_streams_and_marks_the_seat_revoked() {
    let host = HostNode::start(long_job()).await;
    let seat_a = SeatNode::start().await;
    let seat_b = SeatNode::start().await;
    // İkinci koltuk, ilki iptal edilince de dinleyicinin açık kalmasını sağlar.
    let id_a = seat_a.enroll(&host, "Sentetik Koltuk A").await;
    seat_b.enroll(&host, "Sentetik Koltuk B").await;
    host.create_admin().await;
    let session = login(&seat_a).await;
    let job = host.submit_job();

    let mut stream = seat_a
        .open(
            Req::get(format!("/v1/jobs/{job}/events"))
                .session(&session)
                .header("accept", "text/event-stream"),
        )
        .await
        .stream("olay akışı");
    assert!(
        matches!(stream.next(WAIT).await, Next::Event(_)),
        "akış canlı olmalı"
    );

    // Yönetici koltuğu iptal eder: açık akış kesilir, koltuk iptal edildiğini öğrenir.
    host.send(Req::delete(format!("/v1/link/devices/{id_a}")))
        .await
        .must(204, "koltuk iptali");
    stream
        .expect_closed(Duration::from_secs(5), "iptal edilen koltuğun akışı")
        .await;
    seat_a.wait_status(SeatStatus::Revoked).await;
    assert_eq!(seat_a.local_status().await["status"], "revoked");
    seat_a
        .send(Req::get("/v1/health"))
        .await
        .must(403, "iptal edilen koltuk");
    seat_a
        .send(Req::get("/v1/patients").session(&session))
        .await
        .must(403, "iptal edilen koltukta oturum");

    // Diğer koltuk etkilenmez; ana bilgisayarda yalnız o kalır.
    assert_eq!(seat_b.app.status(), SeatStatus::Connected);
    seat_b
        .send(Req::get("/v1/health"))
        .await
        .must(200, "diğer koltuk");
    let devices = host.devices().await;
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["name"], "Sentetik Koltuk B");

    drop(stream);
    seat_a.shutdown().await;
    seat_b.shutdown().await;
    host.shutdown().await;
}

/// 8. Koltuk başına dört olay akışı sınırı: beşincisi 429 ve `Retry-After: 1` alır.
#[tokio::test(flavor = "multi_thread")]
async fn per_device_stream_budget_returns_429() {
    let host = HostNode::start(long_job()).await;
    let seat_x = RawDevice::enroll_seat(&host, "Sentetik Koltuk X").await;
    let seat_y = RawDevice::enroll_seat(&host, "Sentetik Koltuk Y").await;
    host.create_admin().await;
    let session_x = login(&seat_x).await;
    let session_y = login(&seat_y).await;
    let job = host.submit_job();
    let events = |session: &str| {
        Req::get(format!("/v1/jobs/{job}/events"))
            .session(session)
            .header("accept", "text/event-stream")
    };

    let mut open = Vec::new();
    for index in 0..4 {
        let step = format!("akış {index}");
        open.push(seat_x.open(events(&session_x)).await.stream(&step));
    }
    for stream in &mut open {
        assert!(
            matches!(stream.next(WAIT).await, Next::Event(_)),
            "akışlar canlı olmalı"
        );
    }
    // Beşinci akış reddedilir; toplam istek bütçesi ayrıdır, olay olmayan istekler geçer.
    let refused = seat_x
        .open(events(&session_x))
        .await
        .refused(429, "beşinci akış");
    assert_eq!(refused.header("retry-after"), Some("1"));
    seat_x
        .send(Req::get("/v1/health"))
        .await
        .must(200, "akış dışı istek");
    // Bütçe koltuk başınadır: diğer koltuk kendi akışını açabilir.
    let mut other = seat_y
        .open(events(&session_y))
        .await
        .stream("diğer koltuğun akışı");
    assert!(matches!(other.next(WAIT).await, Next::Event(_)));

    // Bir akış kapanınca yer açılır (sunucu bırakmayı eşzamansız fark eder; sınırlı yoklama).
    drop(open.pop());
    let deadline = Instant::now() + WAIT;
    loop {
        match seat_x.open(events(&session_x)).await {
            Opened::Stream(stream) => {
                open.push(*stream);
                break;
            }
            Opened::Refused(reply) => {
                assert_eq!(reply.status, 429, "yer açılırken yalnız 429 beklenir");
                assert!(
                    Instant::now() < deadline,
                    "bütçe kapanan akıştan sonra boşalmadı"
                );
                tokio::task::yield_now().await;
            }
        }
    }
    assert_eq!(open.len(), 4);

    drop(other);
    drop(open);
    host.shutdown().await;
}

/// 9. Tarayıcı kaynağı (`Origin`) ve yanlış `Host` ana bilgisayarda reddedilir.
#[tokio::test(flavor = "multi_thread")]
async fn browser_origin_and_wrong_host_are_rejected_by_the_host() {
    let host = HostNode::start(HostOptions::default()).await;
    let seat = RawDevice::enroll_seat(&host, "Sentetik Koltuk").await;
    let label = seat.label.clone();
    let port = seat.target.port;

    // Geçerli adlar: ilan edilen ad, isteğe bağlı rakamlı kapıyla; büyük/küçük harf fark etmez.
    for valid in [
        label.clone(),
        format!("{label}:{port}"),
        label.to_uppercase(),
    ] {
        seat.send(Req::get("/v1/health").header("host", valid))
            .await
            .must(200, "geçerli Host");
    }
    // Geçersizler: tarayıcı kaynağı, loopback ve yabancı adlar, bozuk kapı, çift Host başlığı.
    let rejected = [
        (
            "yabancı Origin",
            Req::get("/v1/health").header("origin", "https://kotu.example"),
        ),
        (
            "null Origin",
            Req::get("/v1/health").header("origin", "null"),
        ),
        (
            "ana bilgisayarın kendi Origin'i",
            Req::get("/v1/health").header("origin", format!("https://{label}")),
        ),
        (
            "loopback Host",
            Req::get("/v1/health").header("host", "127.0.0.1"),
        ),
        (
            "loopback Host, kapılı",
            Req::get("/v1/health").header("host", "127.0.0.1:48080"),
        ),
        (
            "localhost",
            Req::get("/v1/health").header("host", "localhost"),
        ),
        (
            "başka sunucu kimliği",
            Req::get("/v1/health").header("host", "nasoframe-ffffffff.local"),
        ),
        (
            "ek etiketli ad",
            Req::get("/v1/health").header("host", format!("{label}.kotu.example")),
        ),
        (
            "sayısal olmayan kapı",
            Req::get("/v1/health").header("host", format!("{label}:abc")),
        ),
        (
            "altı haneli kapı",
            Req::get("/v1/health").header("host", format!("{label}:123456")),
        ),
        (
            "çift Host",
            Req::get("/v1/health")
                .header("host", label.clone())
                .header("host", "kotu.example"),
        ),
    ];
    for (step, request) in rejected {
        seat.send(request).await.must(403, step);
    }
    // Kimlik doğrulaması kaynak denetiminden önce gelir.
    seat.send(
        Req::get("/v1/health")
            .anonymous()
            .header("origin", "https://kotu.example"),
    )
    .await
    .must(401, "belirteçsiz ve yabancı Origin");
    // Hiçbir ret koltuğu kilitlemedi.
    seat.send(Req::get("/v1/health"))
        .await
        .must(200, "koltuk çalışmaya devam eder");

    host.shutdown().await;
}

/// 10. Koltuk sayısı lisansın `seats − 1` sınırını aşamaz; mevcut erişim korunur.
#[tokio::test(flavor = "multi_thread")]
async fn seat_limit_is_enforced() {
    let probe = LicenseProbe::new(valid_license(1));
    let host = HostNode::start(HostOptions {
        license: Some(probe.clone()),
        ..HostOptions::default()
    })
    .await;

    // Tek koltuklu lisansta ana bilgisayar koltuğu kullanır: ek koltuk yok; telefonlar sınırsız.
    host.pairing_request("seat")
        .await
        .must(409, "tek koltuklu lisansta koltuk eşleştirme");
    host.pairing_request("phone")
        .await
        .must(200, "telefon eşleştirme");

    // İki koltuklu lisansta bir koltuk: bekleyen cihaz da sayılır, onay sonrası da.
    probe.set(valid_license(2));
    let (first, _) = RawDevice::pair_seat(&host, "Sentetik Koltuk 1").await;
    host.pairing_request("seat")
        .await
        .must(409, "bekleyen koltuk sınırı doldurur");
    host.approve(&first.device_id).await;
    host.pairing_request("seat")
        .await
        .must(409, "etkin koltuk sınırı doldurur");

    // Üç koltuklu lisansta ikinci koltuk eşleşir ama onay beklerken lisans küçülür.
    probe.set(valid_license(3));
    let (second, _) = RawDevice::pair_seat(&host, "Sentetik Koltuk 2").await;
    probe.set(valid_license(2));
    host.try_approve(&second.device_id)
        .await
        .must(409, "küçülen lisansta onay");
    // Geçersiz lisans yeni koltuğu engeller; mevcut erişim ve telefonlar etkilenmez.
    probe.set(LicenseState::Expired);
    host.pairing_request("seat")
        .await
        .must(409, "süresi dolan lisansta koltuk eşleştirme");
    host.try_approve(&second.device_id)
        .await
        .must(409, "süresi dolan lisansta onay");
    first
        .send(Req::get("/v1/health"))
        .await
        .must(200, "mevcut koltuğun erişimi korunur");
    host.pairing_request("phone")
        .await
        .must(200, "süresi dolan lisansta telefon eşleştirme");

    // Yer açılınca bekleyen koltuk onaylanır.
    probe.set(valid_license(2));
    host.send(Req::delete(format!("/v1/link/devices/{}", first.device_id)))
        .await
        .must(204, "ilk koltuğun iptali");
    host.approve(&second.device_id).await;
    second
        .send(Req::get("/v1/health"))
        .await
        .must(200, "ikinci koltuk etkin");

    // Lisans denetimi kapalıysa (geliştirme) sınır yoktur.
    probe.set(LicenseState::Disabled);
    host.pairing_request("seat")
        .await
        .must(200, "lisanssız kurulumda koltuk eşleştirme");

    host.shutdown().await;
}
