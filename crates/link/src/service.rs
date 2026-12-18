//! Masaüstünün kullandığı arayüz ve dinleyici yaşam döngüsü.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use naso_store::{DeviceKind, DeviceState, FileStore, LinkStore};
use tokio::{
    sync::{Mutex, OwnedMutexGuard, Semaphore, oneshot, watch},
    task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::{
    DeviceInfo, LinkError, PairingTicket, SessionGate, UploadInfo,
    devices::Core,
    discovery::Discovery,
    identity::{self, Identity},
    pairing::{AuthFailures, Offer, Pairing},
    routes,
    seat::Budget,
    secret::random_hex,
    server,
    uploads::UploadLocks,
};

const SUPERVISE_INTERVAL: Duration = Duration::from_secs(1);

/// Testlerde değiştirilebilen Unix saniyesi kaynağı.
pub trait Clock: Send + Sync {
    /// Şimdiki Unix saniyesini verir.
    fn now(&self) -> u64;
}

/// İşletim sisteminin duvar saatini kullanır.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs())
    }
}

/// Telefon dinleyicisinin sınırları ve bağımlılıkları.
#[derive(Clone)]
pub struct LinkConfig {
    /// Dinlenecek adres; kapı kullanılamıyorsa ya da sıfırsa işletim sistemi seçer.
    pub bind_addr: SocketAddr,
    /// Yerel keşif ilanını etkinleştirir.
    pub mdns: bool,
    /// Koltuk yokken en çok eşzamanlı bağlantı sayısı.
    pub max_connections: usize,
    /// Bekleyen veya etkin koltuk varken toplam bağlantı sınırı.
    pub max_connections_with_seats: usize,
    /// Koltuk yokken kaynak adresi başına bağlantı sınırı.
    pub connections_per_source: usize,
    /// Bekleyen veya etkin koltuk varken kaynak adresi başına bağlantı sınırı.
    pub connections_per_source_with_seats: usize,
    /// Kaynak adresi başına bir dakikadaki kimlik doğrulama hatası sınırı.
    pub auth_failures_per_minute: u32,
    /// TLS el sıkışması için toplam süre.
    pub tls_timeout: Duration,
    /// HTTP başlıklarının okunması (ve boş bağlantının beklemesi) için süre.
    pub header_timeout: Duration,
    /// HTTP gövdesinin okunması için toplam süre.
    pub body_timeout: Duration,
    /// Bir yükleme parçasının okunması için toplam süre.
    pub chunk_timeout: Duration,
    /// HTTP başlık tamponunun üst sınırı; en az 8192 bayt.
    pub max_header_bytes: usize,
    /// HTTP gövdesinin üst sınırı.
    pub max_body_bytes: usize,
    /// Enjekte edilen saat.
    pub clock: Arc<dyn Clock>,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, 47821)),
            mdns: true,
            max_connections: 32,
            max_connections_with_seats: 64,
            connections_per_source: 8,
            connections_per_source_with_seats: 16,
            auth_failures_per_minute: 30,
            tls_timeout: Duration::from_secs(5),
            header_timeout: Duration::from_secs(5),
            body_timeout: Duration::from_secs(10),
            chunk_timeout: Duration::from_secs(60),
            max_header_bytes: 16 * 1024,
            max_body_bytes: 16 * 1024,
            clock: Arc::new(SystemClock),
        }
    }
}

impl LinkConfig {
    fn is_valid(&self) -> bool {
        (1..=Semaphore::MAX_PERMITS).contains(&self.max_connections)
            && [
                self.max_connections_with_seats,
                self.connections_per_source,
                self.connections_per_source_with_seats,
            ]
            .iter()
            .all(|limit| (1..=Semaphore::MAX_PERMITS).contains(limit))
            && self.max_connections_with_seats >= self.max_connections
            && self.connections_per_source_with_seats >= self.connections_per_source
            && self.auth_failures_per_minute > 0
            && self.max_header_bytes >= 8192
            && self.max_body_bytes > 0
            && ![
                self.tls_timeout,
                self.header_timeout,
                self.body_timeout,
                self.chunk_timeout,
            ]
            .iter()
            .any(Duration::is_zero)
    }
}

struct Running {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
    addr: SocketAddr,
    _discovery: Option<Discovery>,
}

#[derive(Default)]
struct BlockingJobs {
    closed: bool,
    tasks: Vec<JoinHandle<()>>,
}

impl Running {
    async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

pub(crate) struct Shared {
    pub(crate) core: Mutex<Core>,
    /// Bekleyen veya etkin en az bir koltuk bulunduğunu gösterir.
    pub(crate) seat_active: Arc<AtomicBool>,
    /// Çekirdek kilidinden bağımsız kimlik doğrulama hatası sayaçları.
    pub(crate) auth_failures: std::sync::Mutex<AuthFailures>,
    /// Koltuk başına açık yanıt ve olay akışı sayaçları.
    pub(crate) budgets: std::sync::Mutex<HashMap<String, Budget>>,
    pub(crate) files: Arc<FileStore>,
    pub(crate) config: LinkConfig,
    pub(crate) identity: Identity,
    pub(crate) locks: UploadLocks,
    /// Koltuk yüzeyi uygulama durumunu, o da bu hizmeti tutar; döngüyü kırmak için
    /// `shutdown` yüzeyi bırakır (bu yüzden `OnceLock` değil, boşaltılabilir bir yuva).
    seat_surface: RwLock<Option<axum::Router>>,
    pub(crate) session_gate: OnceLock<Arc<dyn SessionGate>>,
    tls: Arc<rustls::ServerConfig>,
    // Kilit sırası: `running` alındıktan sonra `core` alınabilir, tersi yapılmaz.
    running: Mutex<Option<Running>>,
    closed: AtomicBool,
    blocking_jobs: std::sync::Mutex<BlockingJobs>,
}

/// Kalıcı telefon kimliği, eşleştirme ve dinleyici yaşam döngüsünü yönetir.
pub struct LinkService {
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    shutdown: Mutex<()>,
}

/// İş kabul edilene ya da reddedilene kadar yükleme kilitlerini tutar.
/// Kabulde değer bırakılır; ret durumunda `unmark_bound` ile geri alınır.
pub struct UploadBinding {
    changed: Vec<String>,
    _locks: Vec<OwnedMutexGuard<()>>,
}

impl LinkService {
    /// Koltuk API yüzeyini bir kez bağlar; sonraki çağrılar (ve kapanıştan sonrakiler)
    /// değeri değiştirmeden `false` döner. `shutdown` yüzeyi bırakır.
    pub fn attach_seat_surface(&self, router: axum::Router) -> bool {
        let mut slot = self
            .shared
            .seat_surface
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() || self.shared.closed.load(Ordering::Acquire) {
            return false;
        }
        *slot = Some(router);
        true
    }

    /// Bağlı koltuk yüzeyini bırakır; yüzey uygulama durumu üzerinden bu hizmeti tuttuğu için
    /// `shutdown` çağrılmadan düşürülen sahipler de döngüyü bununla kırar. Sonrasında koltuk
    /// istekleri 503 alır.
    pub fn detach_seat_surface(&self) {
        self.shared.drop_seat_surface();
    }

    /// Koltuk yükleme oturum kapısını bir kez bağlar; sonraki çağrılar `false` döner.
    pub fn set_session_gate(&self, gate: Arc<dyn SessionGate>) -> bool {
        self.shared.session_gate.set(gate).is_ok()
    }

    /// Açılmış depolara bağlanır; kayıtlı cihaz varsa dinlemeyi başlatır.
    ///
    /// Tokio çalışma zamanı içinde çağrılmalıdır.
    pub async fn open(
        store: LinkStore,
        files: Arc<FileStore>,
        config: LinkConfig,
    ) -> Result<Self, LinkError> {
        if !config.is_valid() {
            return Err(LinkError::InvalidConfig);
        }
        let identity = identity::load(&store, config.clock.now())?;
        let tls = Arc::new(identity::tls(&identity)?);
        let shared = Arc::new(Shared {
            core: Mutex::new(Core::new(store)),
            seat_active: Arc::new(AtomicBool::new(false)),
            auth_failures: std::sync::Mutex::new(AuthFailures::default()),
            budgets: std::sync::Mutex::new(HashMap::new()),
            files,
            config,
            identity,
            locks: UploadLocks::default(),
            seat_surface: RwLock::new(None),
            session_gate: OnceLock::new(),
            tls,
            running: Mutex::new(None),
            closed: AtomicBool::new(false),
            blocking_jobs: std::sync::Mutex::new(BlockingJobs::default()),
        });
        shared.sweep().await?;
        shared.reconcile().await?;
        let (stop, mut receive) = watch::channel(false);
        let background = shared.clone();
        // Süre dolumlarını uygular ve gerekmeyen dinleyiciyi kapatır.
        let supervisor = tokio::spawn(async move {
            let mut failing = false;
            loop {
                tokio::select! {
                    _ = receive.changed() => break,
                    () = tokio::time::sleep(SUPERVISE_INTERVAL) => {
                        let result = async {
                            background.reconcile().await?;
                            background.sweep().await
                        }.await;
                        if let Err(error) = &result
                            && !failing
                        {
                            tracing::warn!(%error, "telefon dinleyicisi güncellenemedi");
                        }
                        failing = result.is_err();
                    }
                }
            }
            background.closed.store(true, Ordering::Release);
            background.stop_listener().await;
        });
        Ok(Self {
            shared,
            stop,
            supervisor: Mutex::new(Some(supervisor)),
            shutdown: Mutex::new(()),
        })
    }

    /// Önceki kodu geçersiz kılar ve seçilen tür için beş dakikalık yeni bir QR üretir.
    /// Koltuk sınırı doluysa mevcut kod korunur; telefonlarda sınır yok sayılır.
    pub async fn start_pairing(
        &self,
        kind: DeviceKind,
        seat_limit: Option<usize>,
    ) -> Result<PairingTicket, LinkError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(LinkError::Closed);
        }
        let (code, expires_at) = self
            .shared
            .blocking(move |shared| {
                let mut core = shared.core.blocking_lock();
                if kind == DeviceKind::Seat {
                    let seats = shared
                        .prune(&mut core)?
                        .into_iter()
                        .filter(|device| device.kind == DeviceKind::Seat)
                        .count();
                    if seat_limit.is_some_and(|limit| seats >= limit) {
                        return Err(LinkError::SeatLimit);
                    }
                }
                let code = Zeroizing::new(random_hex::<16>()?);
                let pairing = Pairing::new(&code, shared.config.clock.now(), kind, seat_limit);
                let expires_at = pairing.expires_at;
                core.pairing = Some(pairing);
                Ok((code, expires_at))
            })
            .await?;
        self.shared.reconcile().await?;
        let port = self.local_addr().await.ok_or(LinkError::Closed)?.port();
        Offer {
            v: if kind == DeviceKind::Seat { 2 } else { 1 },
            kind: (kind == DeviceKind::Seat).then_some("seat"),
            id: &self.shared.identity.stored.server_id,
            port,
            addrs: &self.shared.advertised_addresses()?,
            spki: &self.shared.identity.spki,
            code: &code,
            exp: expires_at,
        }
        .ticket()
    }

    /// Süresi dolmamış cihazları gizli alanlar olmadan listeler.
    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, LinkError> {
        self.shared
            .blocking(|shared| {
                let mut core = shared.core.blocking_lock();
                let devices = shared.prune(&mut core)?;
                Ok(devices
                    .into_iter()
                    .map(|device| core.info(device))
                    .collect())
            })
            .await
    }

    /// Bekleyen cihazı personel adına etkinleştirir; koltuklarda etkin koltuk sınırını denetler.
    pub async fn approve(&self, id: &str, seat_limit: Option<usize>) -> Result<(), LinkError> {
        check_id(id)?;
        let id = id.to_owned();
        self.shared
            .blocking(move |shared| {
                let mut core = shared.core.blocking_lock();
                let devices = shared.prune(&mut core)?;
                let mut device = core.store.device(&id)?.ok_or(LinkError::NotFound)?;
                if device.kind == DeviceKind::Seat {
                    let active_seats = devices
                        .iter()
                        .filter(|other| {
                            other.id != id
                                && other.kind == DeviceKind::Seat
                                && other.state == DeviceState::Active
                        })
                        .count();
                    if seat_limit.is_some_and(|limit| active_seats >= limit) {
                        return Err(LinkError::SeatLimit);
                    }
                }
                device.state = DeviceState::Active;
                core.store.update_device(&device)?;
                Ok::<_, LinkError>(())
            })
            .await?;
        self.shared.reconcile().await
    }

    /// Cihazı reddeder ya da iptal eder: yetkiyi hemen kaldırır, yarım yüklemeleri siler.
    pub async fn revoke(&self, id: &str) -> Result<(), LinkError> {
        check_id(id)?;
        let device = id.to_owned();
        let removed = self
            .shared
            .blocking(move |shared| {
                let mut core = shared.core.blocking_lock();
                shared.remove_device(&mut core, &device)
            })
            .await;
        let purged = self.shared.purge_device(id).await;
        // Temizlik yarıda kalsa da cihaz silinmiştir; dinleyici yine güncellenir.
        let reconciled = self.shared.reconcile().await;
        if !removed? {
            return Err(LinkError::NotFound);
        }
        purged?;
        reconciled
    }

    /// Tamamlanmış ve işe bağlanmış yüklemeleri listeler; süresi dolanları temizler.
    pub async fn uploads(&self) -> Result<Vec<UploadInfo>, LinkError> {
        self.shared.sweep().await?;
        self.shared.blocking(Shared::completed_uploads).await
    }

    /// Yüklemeyi siler; işe bağlanmış yükleme için `Conflict` döner.
    pub async fn delete_upload(&self, id: &str) -> Result<(), LinkError> {
        check_id(id)?;
        let lock = self.shared.locks.lock(id).await;
        let id = id.to_owned();
        self.shared
            .blocking(move |shared| {
                let _lock = lock;
                shared.remove_upload(&id)
            })
            .await
    }

    /// Hasta imhasında dosyayı ve varsa ona ait telefon yüklemesini siler.
    /// Dosya veya kayıt önceden silindiyse işlem yine başarılıdır.
    pub async fn erase_file(&self, file_id: &str) -> Result<(), LinkError> {
        check_id(file_id)?;
        let file = file_id.to_owned();
        let upload = self
            .shared
            .blocking(move |shared| shared.upload_of_file(&file))
            .await?;
        let lock = match &upload {
            Some(id) => Some(self.shared.locks.lock(id).await),
            None => None,
        };
        let file = file_id.to_owned();
        self.shared
            .blocking(move |shared| {
                let _lock = lock;
                shared.erase_file(&file, upload.as_deref())
            })
            .await
    }

    /// Dosyanın yüklemesini işe bağlanmış olarak işaretleyip kotadan çıkarır.
    /// Bu dosyaya ait tamamlanmış yükleme yoksa `false` döner; tekrar çağrı güvenlidir.
    pub async fn mark_bound(&self, file_id: &str) -> Result<bool, LinkError> {
        check_id(file_id)?;
        let file = file_id.to_owned();
        let Some(id) = self
            .shared
            .blocking(move |shared| shared.upload_of_file(&file))
            .await?
        else {
            return Ok(false);
        };
        let lock = self.shared.locks.lock(&id).await;
        let file = file_id.to_owned();
        self.shared
            .blocking(move |shared| {
                let _lock = lock;
                shared.bind_upload(&id, &file)
            })
            .await
    }

    /// İş kuyruğuna yazılmadan önce dosyaları bağlar ve yükleme kilitlerini tutar.
    pub async fn bind_for_job(&self, file_ids: &[String]) -> Result<UploadBinding, LinkError> {
        let files = file_ids.to_vec();
        let mut uploads = self
            .shared
            .blocking(move |shared| {
                let mut uploads = Vec::new();
                for file in files {
                    check_id(&file)?;
                    if let Some(id) = shared.upload_of_file(&file)? {
                        uploads.push((id, file));
                    } else {
                        // Kayıt silindiyse dosya da silinmiştir; artık normal dosya sayılamaz.
                        shared.files.size(&file)?;
                    }
                }
                Ok::<_, LinkError>(uploads)
            })
            .await?;
        uploads.sort();
        uploads.dedup();
        let mut locks = Vec::new();
        for (id, _) in &uploads {
            locks.push(self.shared.locks.lock(id).await);
        }
        self.shared
            .blocking(move |shared| {
                let mut binding = UploadBinding {
                    changed: Vec::new(),
                    _locks: locks,
                };
                for (id, file) in uploads {
                    match shared.bind_for_job(&id, &file) {
                        Ok(true) => binding.changed.push(id),
                        Ok(false) => {}
                        Err(error) => {
                            for id in &binding.changed {
                                shared.unbind_upload(id)?;
                            }
                            return Err(error);
                        }
                    }
                }
                Ok(binding)
            })
            .await
    }

    /// Kuyruk reddinde yalnız bu kabul girişiminin yeni bağladığı yüklemeleri geri alır.
    pub async fn unmark_bound(&self, binding: UploadBinding) -> Result<(), LinkError> {
        self.shared
            .blocking(move |shared| {
                let mut failure = None;
                for id in &binding.changed {
                    if let Err(error) = shared.unbind_upload(id) {
                        failure = Some(error);
                    }
                }
                drop(binding);
                match failure {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            })
            .await
    }

    /// Güncel dinleme adresini verir; dinlenmiyorsa boş döner.
    pub async fn local_addr(&self) -> Option<SocketAddr> {
        let running = self.shared.running.lock().await;
        running.as_ref().map(|running| running.addr)
    }

    /// Kalıcı sunucu kimliğini verir.
    pub fn server_id(&self) -> &str {
        &self.shared.identity.stored.server_id
    }

    /// Base64 kodlu DER SPKI SHA-256 parmak izini verir.
    pub fn spki_fingerprint(&self) -> &str {
        &self.shared.identity.spki
    }

    /// Dinleyiciyi, açık bağlantıları ve keşif ilanını kapatıp görevleri bekler.
    pub async fn shutdown(&self) {
        let _shutdown = self.shutdown.lock().await;
        self.shared.closed.store(true, Ordering::Release);
        // Koltuk yüzeyi uygulama durumu üzerinden bu hizmeti tutar; bırakılmazsa depo
        // kilitleri kapanıştan sonra da açık kalır.
        self.shared.drop_seat_surface();
        let jobs = self.shared.close_blocking();
        let _ = self.stop.send(true);
        if let Some(task) = self.supervisor.lock().await.take() {
            let _ = task.await;
        }
        self.shared.stop_listener().await;
        for job in jobs {
            let _ = job.await;
        }
    }
}

impl Drop for LinkService {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        let _ = self.shared.close_blocking();
        let _ = self.stop.send(true);
    }
}

/// Biçimi bozuk kimlik hiçbir cihaza ait olamaz.
fn check_id(id: &str) -> Result<(), LinkError> {
    if id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(LinkError::NotFound)
    }
}

impl Shared {
    /// Bağlı koltuk yüzeyinin ucuz bir kopyasını verir; bağlı değilse ya da kapandıysa boş.
    pub(crate) fn seat_router(&self) -> Option<axum::Router> {
        self.seat_surface
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Koltuk yüzeyini bırakarak hizmet ↔ uygulama durumu döngüsünü kırar.
    fn drop_seat_surface(&self) {
        *self
            .seat_surface
            .write()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Zehirlenmiş kilitte de kimlik doğrulama sayaçlarını korur.
    pub(crate) fn auth_failures(&self) -> std::sync::MutexGuard<'_, AuthFailures> {
        match self.auth_failures.lock() {
            Ok(failures) => failures,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Şifreleme ve SQLite işlemleri Tokio iş parçacığını bloke etmez.
    pub(crate) async fn blocking<T, E, F>(self: &Arc<Self>, operation: F) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<LinkError> + Send + 'static,
        F: FnOnce(&Self) -> Result<T, E> + Send + 'static,
    {
        let shared = self.clone();
        let (send, receive) = oneshot::channel();
        {
            let mut jobs = self.blocking_jobs();
            if jobs.closed {
                return Err(E::from(LinkError::Closed));
            }
            jobs.tasks.retain(|task| !task.is_finished());
            jobs.tasks.push(tokio::task::spawn_blocking(move || {
                let result = operation(&shared);
                let _ = send.send(result);
            }));
        }
        receive.await.map_err(|_| E::from(LinkError::Closed))?
    }

    fn blocking_jobs(&self) -> std::sync::MutexGuard<'_, BlockingJobs> {
        match self.blocking_jobs.lock() {
            Ok(jobs) => jobs,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Yeni iş kabulü ile kapanış aynı kilit altında sıralanır.
    fn close_blocking(&self) -> Vec<JoinHandle<()>> {
        let mut jobs = self.blocking_jobs();
        jobs.closed = true;
        std::mem::take(&mut jobs.tasks)
    }

    fn advertised_addresses(&self) -> Result<Vec<IpAddr>, LinkError> {
        let bind = self.config.bind_addr.ip();
        if !bind.is_unspecified() {
            return Ok(vec![bind]);
        }
        let mut addresses: Vec<_> = if_addrs::get_if_addrs()?
            .into_iter()
            .filter(|interface| interface.is_oper_up())
            .map(|interface| interface.ip())
            .filter(|ip| {
                server::is_local_peer(*ip) && !ip.is_loopback() && ip.is_ipv4() == bind.is_ipv4()
            })
            .collect();
        addresses.sort();
        addresses.dedup();
        Ok(addresses)
    }

    /// Dinleyiciyi yalnız eşleştirme açıkken ya da kayıtlı cihaz varken çalışır tutar.
    ///
    /// Onay bekleyen cihaz da sayılır: eşleştirme onayla biter ve telefon o ana kadar
    /// durumunu sorabilmelidir.
    async fn reconcile(self: &Arc<Self>) -> Result<(), LinkError> {
        let mut running = self.running.lock().await;
        let wanted = self
            .blocking(|shared| {
                let mut core = shared.core.blocking_lock();
                let now = shared.config.clock.now();
                core.pairing = core.pairing.take().filter(|pairing| pairing.is_open(now));
                let devices = shared.prune(&mut core)?;
                shared.seat_active.store(
                    devices.iter().any(|device| device.kind == DeviceKind::Seat),
                    Ordering::Release,
                );
                Ok::<_, LinkError>(
                    !shared.closed.load(Ordering::Acquire)
                        && (core.pairing.is_some() || !devices.is_empty()),
                )
            })
            .await?;
        if wanted
            && running
                .as_ref()
                .is_some_and(|running| !running.task.is_finished())
        {
            return Ok(());
        }
        if let Some(old) = running.take() {
            old.stop().await;
        }
        if wanted {
            let listener = server::bind(self.config.bind_addr).await?;
            let addr = listener.local_addr()?;
            let discovery = self.announce(addr.port());
            let (stop, receive) = watch::channel(false);
            let task = tokio::spawn(server::run(
                listener,
                self.tls.clone(),
                routes::router(self.clone()),
                self.config.clone(),
                self.seat_active.clone(),
                receive,
            ));
            *running = Some(Running {
                stop,
                task,
                addr,
                _discovery: discovery,
            });
        }
        Ok(())
    }

    /// Keşif başlatılamazsa dinleme sürer: telefon QR'daki adreslerle bağlanabilir.
    fn announce(&self, port: u16) -> Option<Discovery> {
        if !self.config.mdns {
            return None;
        }
        Discovery::start(
            &self.identity.stored.server_id,
            self.config.bind_addr.ip(),
            port,
        )
        .inspect_err(|error| tracing::warn!(%error, "yerel keşif ilanı başlatılamadı"))
        .ok()
    }

    async fn stop_listener(&self) {
        if let Some(old) = self.running.lock().await.take() {
            old.stop().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use naso_store::{DevicePlatform, LinkDevice, LinkUpload, StoreError, UploadState};

    use super::*;

    const DEVICE: &str = "11111111111111111111111111111111";
    const HALF: &str = "22222222222222222222222222222222";
    const DONE: &str = "33333333333333333333333333333333";

    #[tokio::test]
    async fn seat_presence_is_loaded_for_active_and_pending_seats_and_cleared_on_revoke() {
        for (kind, state) in [
            (DeviceKind::Seat, DeviceState::Active),
            (DeviceKind::Seat, DeviceState::Pending),
            (DeviceKind::Phone, DeviceState::Active),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
            let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
            let now = SystemClock.now();
            store
                .insert_device(&LinkDevice {
                    id: DEVICE.into(),
                    name: "Sentetik cihaz".into(),
                    platform: if kind == DeviceKind::Seat {
                        DevicePlatform::Windows
                    } else {
                        DevicePlatform::Android
                    },
                    kind,
                    token_hash: [2; 32],
                    state,
                    created_at: now,
                    last_seen_at: now,
                })
                .unwrap();
            let service = LinkService::open(
                store,
                files,
                LinkConfig {
                    bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                    mdns: false,
                    ..LinkConfig::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(
                service.shared.seat_active.load(Ordering::Acquire),
                kind == DeviceKind::Seat
            );
            service.revoke(DEVICE).await.unwrap();
            assert!(!service.shared.seat_active.load(Ordering::Acquire));
            service.shutdown().await;
        }
    }

    #[test]
    fn dynamic_limits_validate_ranges_and_monotonicity() {
        assert!(LinkConfig::default().is_valid());
        for config in [
            LinkConfig {
                max_connections_with_seats: 0,
                ..LinkConfig::default()
            },
            LinkConfig {
                connections_per_source: 0,
                ..LinkConfig::default()
            },
            LinkConfig {
                connections_per_source_with_seats: 0,
                ..LinkConfig::default()
            },
            LinkConfig {
                auth_failures_per_minute: 0,
                ..LinkConfig::default()
            },
            LinkConfig {
                max_connections_with_seats: 31,
                ..LinkConfig::default()
            },
            LinkConfig {
                connections_per_source_with_seats: 7,
                ..LinkConfig::default()
            },
            LinkConfig {
                max_connections: Semaphore::MAX_PERMITS + 1,
                ..LinkConfig::default()
            },
            LinkConfig {
                max_connections_with_seats: Semaphore::MAX_PERMITS + 1,
                ..LinkConfig::default()
            },
            LinkConfig {
                connections_per_source: Semaphore::MAX_PERMITS + 1,
                ..LinkConfig::default()
            },
            LinkConfig {
                connections_per_source_with_seats: Semaphore::MAX_PERMITS + 1,
                ..LinkConfig::default()
            },
        ] {
            assert!(!config.is_valid());
        }
    }

    #[tokio::test]
    async fn pair_rechecks_seat_limit_without_consuming_code() {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        let config = LinkConfig {
            bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            mdns: false,
            ..LinkConfig::default()
        };
        let service = LinkService::open(store, files, config).await.unwrap();
        service
            .shared
            .blocking(|shared| {
                let code = "sentetik-koltuk-kodu";
                shared.core.blocking_lock().pairing = Some(Pairing::new(
                    code,
                    shared.config.clock.now(),
                    DeviceKind::Seat,
                    Some(0),
                ));
                let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
                assert!(!shared.seat_active.load(Ordering::Acquire));
                assert!(matches!(
                    shared.pair(
                        code,
                        "Sentetik koltuk".into(),
                        DevicePlatform::Windows,
                        DeviceKind::Seat,
                        peer,
                    ),
                    Err(LinkError::SeatLimit)
                ));
                {
                    let mut core = shared.core.blocking_lock();
                    assert!(core.store.devices()?.is_empty());
                    let pairing = core.pairing.as_mut().unwrap();
                    assert!(pairing.accepts(code, shared.config.clock.now()));
                    pairing.seat_limit = Some(1);
                }
                assert!(
                    shared
                        .pair(
                            code,
                            "Sentetik koltuk".into(),
                            DevicePlatform::Windows,
                            DeviceKind::Seat,
                            peer,
                        )?
                        .is_some()
                );
                assert!(shared.core.blocking_lock().pairing.is_none());
                assert!(shared.seat_active.load(Ordering::Acquire));
                Ok::<_, LinkError>(())
            })
            .await
            .unwrap();
        service.shutdown().await;
    }

    fn upload(id: &str, state: UploadState, chunks: Vec<String>) -> LinkUpload {
        LinkUpload {
            id: id.into(),
            device_id: DEVICE.into(),
            capture_id: "sentetik".into(),
            kind: naso_contracts::MediaKind::Photo,
            view: None,
            size: 8,
            sha256: [1; 32],
            offset: 4,
            chunk_file_ids: chunks,
            pending_file_ids: vec![],
            state,
            file_id: None,
            created_at: SystemClock.now(),
            updated_at: SystemClock.now(),
        }
    }

    #[tokio::test]
    async fn revoke_removes_unfinished_uploads_and_their_chunks() {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        let config = LinkConfig {
            bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            mdns: false,
            ..LinkConfig::default()
        };
        let now = config.clock.now();
        let chunk = files.put(&b"sentetik"[..]).unwrap();
        store
            .insert_device(&LinkDevice {
                id: DEVICE.into(),
                name: "sentetik".into(),
                platform: DevicePlatform::Android,
                kind: DeviceKind::Phone,
                token_hash: [2; 32],
                state: DeviceState::Active,
                created_at: now,
                last_seen_at: now,
            })
            .unwrap();
        store
            .insert_upload(&upload(HALF, UploadState::Active, vec![chunk.clone()]))
            .unwrap();
        store
            .insert_upload(&upload(DONE, UploadState::Complete, vec![]))
            .unwrap();
        let service = LinkService::open(store, files.clone(), config)
            .await
            .unwrap();
        assert!(service.local_addr().await.is_some());

        service.revoke(DEVICE).await.unwrap();

        assert!(service.local_addr().await.is_none());
        assert!(matches!(files.read(&chunk), Err(StoreError::NotFound)));
        {
            let core = service.shared.core.lock().await;
            assert!(core.store.device(DEVICE).unwrap().is_none());
            assert!(core.store.upload(HALF).unwrap().is_none());
            assert!(core.store.upload(DONE).unwrap().is_some());
        }
        for unknown in [DEVICE, "bozuk"] {
            assert!(matches!(
                service.revoke(unknown).await,
                Err(LinkError::NotFound)
            ));
            assert!(matches!(
                service.approve(unknown, None).await,
                Err(LinkError::NotFound)
            ));
        }
        service.shutdown().await;
        assert!(matches!(
            service.start_pairing(DeviceKind::Phone, None).await,
            Err(LinkError::Closed)
        ));
    }

    #[tokio::test]
    async fn qr_addresses_of_a_wildcard_bind_are_local_and_not_loopback() {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        // Kayıtlı cihaz ve açık eşleştirme olmadığından ağda hiçbir şey açılmaz.
        let service = LinkService::open(store, files, LinkConfig::default())
            .await
            .unwrap();
        assert!(service.local_addr().await.is_none());
        for address in service.shared.advertised_addresses().unwrap() {
            assert!(address.is_ipv4() && !address.is_loopback());
            assert!(server::is_local_peer(address));
        }
        service.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_waits_for_disk_jobs_before_reopening_the_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        let service = LinkService::open(store, files, LinkConfig::default())
            .await
            .unwrap();
        let (started, ready) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let shared = service.shared.clone();
        let job = tokio::spawn(async move {
            shared
                .blocking(move |shared| {
                    started.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok::<_, LinkError>(shared.files.put(&b"sentetik"[..])?)
                })
                .await
        });
        ready.await.unwrap();
        {
            let shutdown = service.shutdown();
            tokio::pin!(shutdown);
            assert!(
                tokio::time::timeout(Duration::from_millis(50), &mut shutdown)
                    .await
                    .is_err()
            );
            release.send(()).unwrap();
            shutdown.await;
        }
        let file = job.await.unwrap().unwrap();
        assert!(matches!(service.uploads().await, Err(LinkError::Closed)));
        drop(service);
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        assert_eq!(files.read(&file).unwrap(), b"sentetik");
        let reopened = LinkService::open(store, files, LinkConfig::default())
            .await
            .unwrap();
        reopened.shutdown().await;
    }

    #[tokio::test]
    async fn invalid_limits_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        for config in [
            LinkConfig {
                max_connections: 0,
                ..LinkConfig::default()
            },
            LinkConfig {
                max_header_bytes: 1024,
                ..LinkConfig::default()
            },
            LinkConfig {
                body_timeout: Duration::ZERO,
                ..LinkConfig::default()
            },
            LinkConfig {
                chunk_timeout: Duration::ZERO,
                ..LinkConfig::default()
            },
        ] {
            let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
            assert!(matches!(
                LinkService::open(store, files.clone(), config).await,
                Err(LinkError::InvalidConfig)
            ));
        }
    }
}

#[cfg(test)]
mod seat_budget_tests {
    use super::*;
    use crate::{
        error::HttpError,
        seat::{MAX_SEAT_REQUESTS, MAX_SEAT_STREAMS},
    };
    use axum::{http::header, response::IntoResponse};

    #[tokio::test]
    async fn request_budgets_are_independent_and_release_the_last_entry() {
        let directory = tempfile::tempdir().unwrap();
        let key = [7; 32];
        let store = LinkStore::open_with_key(directory.path(), &key).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &key).unwrap());
        let service = LinkService::open(
            store,
            files,
            LinkConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                mdns: false,
                ..LinkConfig::default()
            },
        )
        .await
        .unwrap();
        let shared = &service.shared;
        let mut permits = Vec::new();
        for _ in 0..MAX_SEAT_REQUESTS {
            permits.push(shared.acquire_seat_request("koltuk-a", false).unwrap());
        }
        assert!(shared.acquire_seat_request("koltuk-a", false).is_none());
        assert!(shared.acquire_seat_request("koltuk-a", true).is_none());
        let other = shared.acquire_seat_request("koltuk-b", true).unwrap();
        drop(permits.pop());
        let replacement = shared.acquire_seat_request("koltuk-a", true).unwrap();
        drop(replacement);
        drop(permits);
        drop(other);
        assert!(shared.budgets.lock().unwrap().is_empty());
        let streams: Vec<_> = (0..MAX_SEAT_STREAMS)
            .map(|_| shared.acquire_seat_request("koltuk-a", true).unwrap())
            .collect();
        assert!(shared.acquire_seat_request("koltuk-a", true).is_none());
        let ordinary = shared.acquire_seat_request("koltuk-a", false).unwrap();
        drop(streams);
        drop(ordinary);
        assert!(shared.budgets.lock().unwrap().is_empty());
        let busy = HttpError::BUSY.into_response();
        assert_eq!(busy.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(busy.headers()[header::RETRY_AFTER], "1");
        assert_eq!(
            HttpError::RATE_LIMITED.into_response().headers()[header::RETRY_AFTER],
            "60"
        );
        assert_eq!(
            HttpError::new(axum::http::StatusCode::TOO_MANY_REQUESTS, "Kota doldu.")
                .into_response()
                .headers()[header::RETRY_AFTER],
            "60"
        );
        service.shutdown().await;
    }
}
