//! Masaüstünün kullandığı arayüz ve dinleyici yaşam döngüsü.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use naso_store::{DeviceState, FileStore, LinkStore};
use tokio::{
    sync::{Mutex, Semaphore, watch},
    task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::{
    DeviceInfo, LinkError, PairingTicket,
    devices::Core,
    discovery::Discovery,
    identity::{self, Identity},
    pairing::{Offer, Pairing},
    routes,
    secret::random_hex,
    server,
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
    /// En çok eşzamanlı bağlantı sayısı.
    pub max_connections: usize,
    /// TLS el sıkışması için toplam süre.
    pub tls_timeout: Duration,
    /// HTTP başlıklarının okunması (ve boş bağlantının beklemesi) için süre.
    pub header_timeout: Duration,
    /// HTTP gövdesinin okunması için toplam süre.
    pub body_timeout: Duration,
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
            tls_timeout: Duration::from_secs(5),
            header_timeout: Duration::from_secs(5),
            body_timeout: Duration::from_secs(10),
            max_header_bytes: 16 * 1024,
            max_body_bytes: 16 * 1024,
            clock: Arc::new(SystemClock),
        }
    }
}

impl LinkConfig {
    fn is_valid(&self) -> bool {
        (1..=Semaphore::MAX_PERMITS).contains(&self.max_connections)
            && self.max_header_bytes >= 8192
            && self.max_body_bytes > 0
            && ![self.tls_timeout, self.header_timeout, self.body_timeout]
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

impl Running {
    async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

pub(crate) struct Shared {
    pub(crate) core: Mutex<Core>,
    pub(crate) files: Arc<FileStore>,
    pub(crate) config: LinkConfig,
    pub(crate) identity: Identity,
    tls: Arc<rustls::ServerConfig>,
    // Kilit sırası: `running` alındıktan sonra `core` alınabilir, tersi yapılmaz.
    running: Mutex<Option<Running>>,
    closed: AtomicBool,
}

/// Kalıcı telefon kimliği, eşleştirme ve dinleyici yaşam döngüsünü yönetir.
pub struct LinkService {
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
}

impl LinkService {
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
            files,
            config,
            identity,
            tls,
            running: Mutex::new(None),
            closed: AtomicBool::new(false),
        });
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
                        let result = background.reconcile().await;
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
        })
    }

    /// Önceki kodu geçersiz kılar ve beş dakikalık yeni bir QR üretir.
    pub async fn start_pairing(&self) -> Result<PairingTicket, LinkError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(LinkError::Closed);
        }
        let code = Zeroizing::new(random_hex::<16>()?);
        let pairing = Pairing::new(&code, self.shared.config.clock.now());
        let expires_at = pairing.expires_at;
        self.shared.core.lock().await.pairing = Some(pairing);
        self.shared.reconcile().await?;
        let port = self.local_addr().await.ok_or(LinkError::Closed)?.port();
        Offer {
            v: 1,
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
        let mut core = self.shared.core.lock().await;
        let devices = self.shared.prune(&mut core)?;
        Ok(devices
            .into_iter()
            .map(|device| core.info(device))
            .collect())
    }

    /// Bekleyen cihazı personel adına etkinleştirir.
    pub async fn approve(&self, id: &str) -> Result<(), LinkError> {
        check_id(id)?;
        {
            let mut core = self.shared.core.lock().await;
            self.shared.prune(&mut core)?;
            let mut device = core.store.device(id)?.ok_or(LinkError::NotFound)?;
            device.state = DeviceState::Active;
            core.store.update_device(&device)?;
        }
        self.shared.reconcile().await
    }

    /// Cihazı reddeder ya da iptal eder: yetkiyi hemen kaldırır, yarım yüklemeleri siler.
    pub async fn revoke(&self, id: &str) -> Result<(), LinkError> {
        check_id(id)?;
        let removed = {
            let mut core = self.shared.core.lock().await;
            self.shared.remove_device(&mut core, id)
        };
        // Temizlik yarıda kalsa da cihaz silinmiştir; dinleyici yine güncellenir.
        let reconciled = self.shared.reconcile().await;
        if !removed? {
            return Err(LinkError::NotFound);
        }
        reconciled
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
        self.shared.closed.store(true, Ordering::Release);
        let _ = self.stop.send(true);
        if let Some(task) = self.supervisor.lock().await.take() {
            let _ = task.await;
        }
        self.shared.stop_listener().await;
    }
}

impl Drop for LinkService {
    fn drop(&mut self) {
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
        let wanted = {
            let mut core = self.core.lock().await;
            let now = self.config.clock.now();
            core.pairing = core.pairing.take().filter(|pairing| pairing.is_open(now));
            let devices = self.prune(&mut core)?;
            !self.closed.load(Ordering::Acquire) && (core.pairing.is_some() || !devices.is_empty())
        };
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
            state,
            file_id: None,
            created_at: 1,
            updated_at: 1,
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
                service.approve(unknown).await,
                Err(LinkError::NotFound)
            ));
        }
        service.shutdown().await;
        assert!(matches!(
            service.start_pairing().await,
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
        ] {
            let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
            assert!(matches!(
                LinkService::open(store, files.clone(), config).await,
                Err(LinkError::InvalidConfig)
            ));
        }
    }
}
