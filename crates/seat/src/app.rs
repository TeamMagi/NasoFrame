//! Koltuk uygulamasının yaşam döngüsü ve ana bilgisayar durum yoklaması.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use axum::Router;
use naso_api::{SecurityPolicy, SessionToken};
use naso_store::{SeatStore, StoreError};
use serde::Serialize;
use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
};
use zeroize::Zeroize;

use crate::{
    Discoverer, Forwarder, MdnsDiscoverer, Me, SeatDeviceState, SeatError, SeatRecord, Timeouts,
    client, page, routes, upstream::PinnedUpstream,
};

/// Koltuk deposunun şifreleme anahtarı kaynağı.
pub enum SeatKey {
    /// İşletim sisteminin anahtar deposunu kullanır.
    Keychain,
    /// Çağıranın sağladığı sentetik test anahtarını kullanır.
    Fixed([u8; 32]),
}

/// Koltuk sunucusu ve ana bilgisayar bağlantısı ayarları.
pub struct SeatConfig {
    /// Şifreli eşleştirme kaydının tutulacağı dizin.
    pub data_dir: PathBuf,
    /// Şifreli depo anahtarının kaynağı.
    pub store_key: SeatKey,
    /// Ana bilgisayar bağlantılarının süre sınırları.
    pub timeouts: Timeouts,
    /// Yoklamalar arasındaki bekleme; varsayılan beş saniyedir.
    pub poll_interval: Duration,
    /// Ana bilgisayar taşındığında adreslerini yeniden bulur.
    pub discoverer: Arc<dyn Discoverer>,
}

impl SeatConfig {
    /// Varsayılan süreler ve mDNS keşfiyle yapılandırma oluşturur.
    pub fn new(data_dir: PathBuf, store_key: SeatKey) -> Self {
        Self {
            data_dir,
            store_key,
            timeouts: Timeouts::default(),
            poll_interval: Duration::from_secs(5),
            discoverer: Arc::new(MdnsDiscoverer::default()),
        }
    }
}

/// Yerel kabuğa bildirilen, gizli bağlantı bilgisi içermeyen durum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatStatus {
    /// Kalıcı eşleştirme kaydı bulunmuyor.
    Unpaired,
    /// Ana bilgisayarın yönetici onayı veya ilk yoklama bekleniyor.
    Pending,
    /// Cihaz onaylı ve sözleşme sürümleri uyumlu.
    Connected,
    /// Ana bilgisayara erişilemiyor; yeniden denenebilir.
    Unreachable,
    /// Sabitlenen kimlik uyuşmuyor; özgün kimlik geri gelmedikçe yeniden eşleştirme gerekir.
    IdentityChanged,
    /// Cihaz yetkisi kaldırıldı; yeniden eşleştirme gerekir.
    Revoked,
    /// Ana bilgisayarın API veya koltuk protokolü uyumsuz.
    VersionMismatch,
}

/// Ağ işlemleri ve yerel rotaların paylaştığı eşleştirme durumu.
pub(crate) struct Shared {
    /// Şifreli kayıt deposu.
    pub(crate) store: SeatStore,
    /// Eşleştirme ile adres güncellemelerinin ortak kısa kilidi.
    pub(crate) record: Mutex<Option<SeatRecord>>,
    /// Güncel durum ve değişiklik bildirimleri.
    pub(crate) status: watch::Sender<SeatStatus>,
    /// Eşleştirme değiştiğinde yoklamayı hemen uyandırır.
    pub(crate) wake: Notify,
    /// Eşleştirme ve kaldırma işlemlerini sıralar.
    pub(crate) pair_lock: tokio::sync::Mutex<()>,
    /// Ana bilgisayar bağlantılarının süre sınırları.
    pub(crate) timeouts: Timeouts,
    /// Kayıtlı adresler çalışmazsa kullanılacak keşif.
    pub(crate) discoverer: Arc<dyn Discoverer>,
    /// Yoklamalar arasındaki bekleme.
    pub(crate) poll_interval: Duration,
}

impl Shared {
    /// Kilidi yalnız eşzamanlı, kısa bellek/depo işlemleri için verir.
    pub(crate) fn record_guard(&self) -> MutexGuard<'_, Option<SeatRecord>> {
        self.record
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Bekleme noktalarından önce kaydın bağımsız kopyasını alır.
    pub(crate) fn snapshot(&self) -> Option<SeatRecord> {
        self.record_guard().clone()
    }

    /// Yalnız değişen durumları izleyicilere bildirir.
    pub(crate) fn set_status(&self, next: SeatStatus) {
        self.status.send_if_modified(|status| {
            if *status == next {
                false
            } else {
                *status = next;
                true
            }
        });
    }

    /// Eski eşleştirmenin veya kalıcı hatanın yeni ağ sonucuyla ezilmesini önler.
    pub(crate) fn update_status(
        &self,
        record: &SeatRecord,
        next: SeatStatus,
        expected: Option<SeatStatus>,
    ) {
        let current = self.record_guard();
        if !same_pair(current.as_ref(), record) {
            return;
        }
        self.status.send_if_modified(|status| {
            if *status == SeatStatus::Revoked
                || expected.is_some_and(|expected| *status != expected)
                || *status == next
            {
                false
            } else {
                *status = next;
                true
            }
        });
    }

    /// Doğrulanmış adresi yalnız hâlâ aynı eşleştirme varsa kalıcılaştırır.
    pub(crate) fn note_address(&self, record: &SeatRecord, address: SocketAddr) {
        let mut current = self.record_guard();
        if !same_pair(current.as_ref(), record) {
            return;
        }
        let Some(current) = current.as_mut() else {
            return;
        };
        if current.addrs.first() == Some(&address.ip()) && current.port == address.port() {
            return;
        }
        current.note_working_address(address);
        if current.save(&self.store).is_err() {
            tracing::warn!("Koltuk bağlantı kaydı güncellenemedi.");
        }
    }
}

fn same_pair(current: Option<&SeatRecord>, record: &SeatRecord) -> bool {
    current.is_some_and(|current| {
        current.server_id == record.server_id
            && current.device_id == record.device_id
            && current.token() == record.token()
            && current.spki == record.spki
    })
}

/// Yerel vekil sunucusunun ve arka plan yoklamasının sahibi.
/// Depo kilidini bırakmadan önce [`Self::shutdown`] çağrılmalıdır.
pub struct SeatApp {
    base_url: String,
    token: String,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    server: Option<JoinHandle<std::io::Result<()>>>,
    poller: Option<JoinHandle<()>>,
}

impl SeatApp {
    /// Şifreli kaydı açar, loopback sunucusunu ve hemen başlayan yoklamayı kurar.
    pub async fn start(config: SeatConfig) -> Result<Self, SeatError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let store = match open_store(&config) {
            Ok(store) => store,
            // Çözülemeyen kayıt (bozuk dosya, başka anahtarla yazılmış ya da anahtarı kaybolmuş)
            // kalıcı bir engel olmamalı: koltukta yalnız yeniden eşleştirilebilen bir kayıt vardır
            // (ADR 0022). Aksi hâlde uygulama açılmaz ve "eşleşmeyi kaldır" da yapılamazdı.
            Err(SeatError::Store(StoreError::InvalidRecord | StoreError::MissingKey)) => {
                set_aside_record(&config.data_dir)?;
                tracing::warn!(
                    "Koltuk eşleştirme kaydı çözülemedi; kenara alındı, yeniden eşleştirme gerekir."
                );
                open_store(&config)?
            }
            Err(error) => return Err(error),
        };
        let record = match SeatRecord::load(&store) {
            Ok(record) => record,
            Err(_) => {
                tracing::warn!("Koltuk eşleştirme kaydı okunamadı.");
                None
            }
        };
        let initial = if record.is_some() {
            SeatStatus::Pending
        } else {
            SeatStatus::Unpaired
        };
        let token = new_token()?;
        let session_token = SessionToken::new(&token).map_err(|_| SeatError::Token)?;
        let listener = naso_api::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(|_| SeatError::Listener)?;
        let address = listener.local_addr().map_err(|_| SeatError::Listener)?;
        let base_url = format!("http://127.0.0.1:{}", address.port());
        let policy = SecurityPolicy::local_default()
            .allow_origin(&base_url)
            .map_err(|_| SeatError::Listener)?;
        let (status, _) = watch::channel(initial);
        let shared = Arc::new(Shared {
            store,
            record: Mutex::new(record),
            status,
            wake: Notify::new(),
            pair_lock: tokio::sync::Mutex::new(()),
            timeouts: config.timeouts,
            discoverer: config.discoverer,
            poll_interval: config.poll_interval,
        });
        let forwarder = Forwarder::new(Arc::new(PinnedUpstream {
            shared: shared.clone(),
        }));
        let protected = forwarder
            .routes()
            .merge(routes::local(shared.clone()))
            .fallback(routes::not_found);
        let protected = naso_api::protect_local(protected, policy.clone(), session_token);
        let page = naso_api::guard_local(page::page_router(), policy);
        let app: Router = protected.merge(page);
        let (stop, stopped) = watch::channel(false);
        let server = tokio::spawn(naso_api::serve_router(
            listener,
            app,
            wait_stop(stopped.clone()),
        ));
        let poller = tokio::spawn(poll_loop(shared.clone(), stopped));
        Ok(Self {
            base_url,
            token,
            shared,
            stop,
            server: Some(server),
            poller: Some(poller),
        })
    }

    /// Yerel sunucunun port dahil HTTP kök adresini verir.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// 64 küçük onaltılık karakterli yerel kabuk belirtecini verir.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Güncel durumu ağa gitmeden verir.
    pub fn status(&self) -> SeatStatus {
        *self.shared.status.borrow()
    }

    /// Yalnız durum değişikliklerini bildiren alıcı oluşturur.
    pub fn subscribe(&self) -> watch::Receiver<SeatStatus> {
        self.shared.status.subscribe()
    }

    /// Yoklamayı durdurur; sunucu iki saniyede kapanmazsa iptal eder. Döndüğünde depo kilidi
    /// bırakılmıştır; yalnız yanıtı hâlâ akan bir bağlantı (örneğin açık bir SSE akışı) varsa kilit
    /// o bağlantı kapanana kadar tutulur ve günlüğe uyarı yazılır.
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        if let Some(mut server) = self.server.take() {
            match tokio::time::timeout(Duration::from_secs(2), &mut server).await {
                Ok(Ok(Ok(()))) => {}
                Ok(_) => tracing::warn!("Yerel koltuk sunucusu kapanırken hata oluştu."),
                Err(_) => {
                    server.abort();
                    let _ = server.await;
                }
            }
        }
        if let Some(poller) = self.poller.take() {
            let _ = poller.await;
        }
        // axum, bağlantı görevi `close_rx`'i bıraktıktan sonra router kopyasını (dolayısıyla
        // `Shared`'ı ve depo kilidini) birkaç mikrosaniye daha tutar; sunucu bitmiş görünürken
        // kilit hâlâ alınmış olabilir. Kilit `shutdown` dönmeden açılsın diye kalan sahipler
        // kısa süre beklenir. Akan yanıtı olan bir bağlantı (sunucu iptal edilmiştir) bu süreyi
        // doldurur; kilit o bağlantı kapanınca açılır.
        let released = tokio::time::timeout(Duration::from_millis(500), async {
            while Arc::strong_count(&self.shared) > 1 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
        if released.is_err() {
            tracing::warn!("Koltuk deposu kilidi kapanışta zamanında bırakılamadı.");
        }
    }
}

impl Drop for SeatApp {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Some(server) = self.server.take() {
            server.abort();
        }
        if let Some(poller) = self.poller.take() {
            poller.abort();
        }
        self.token.zeroize();
    }
}

async fn wait_stop(mut stopped: watch::Receiver<bool>) {
    loop {
        if *stopped.borrow_and_update() {
            return;
        }
        if stopped.changed().await.is_err() {
            return;
        }
    }
}

/// Şifreli kayıt deposunu seçilen anahtar kaynağıyla açar.
fn open_store(config: &SeatConfig) -> Result<SeatStore, SeatError> {
    Ok(match &config.store_key {
        SeatKey::Keychain => SeatStore::open(&config.data_dir)?,
        SeatKey::Fixed(key) => SeatStore::open_with_key(&config.data_dir, key)?,
    })
}

/// Çözülemeyen eşleştirme kaydını silmeden `seat.bin.invalid` adıyla kenara alır; böylece koltuk
/// eşleşmemiş açılır. Kayıt dosyası yoksa hiçbir şey yapmaz.
fn set_aside_record(directory: &Path) -> Result<(), SeatError> {
    let record = directory.join("seat.bin");
    if std::fs::symlink_metadata(&record).is_err() {
        return Ok(());
    }
    let aside = directory.join("seat.bin.invalid");
    match std::fs::remove_file(&aside) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    std::fs::rename(record, aside)?;
    Ok(())
}

async fn poll_loop(shared: Arc<Shared>, stopped: watch::Receiver<bool>) {
    loop {
        // Kapanış, devam eden bağlantı veya keşfi de iptal eder.
        tokio::select! {
            biased;
            () = wait_stop(stopped.clone()) => return,
            () = poll_once(&shared) => {}
        }
        tokio::select! {
            biased;
            () = wait_stop(stopped.clone()) => return,
            () = shared.wake.notified() => {},
            () = tokio::time::sleep(shared.poll_interval) => {},
        }
    }
}

async fn poll_once(shared: &Shared) {
    let Some(mut record) = shared.snapshot() else {
        // Eşleştirme bu arada tamamlandıysa Pending durumunu ezme.
        let current = shared.record_guard();
        if current.is_none() {
            shared.set_status(SeatStatus::Unpaired);
        }
        return;
    };
    if *shared.status.borrow() == SeatStatus::Revoked {
        return;
    }
    let me = match locate(shared, &mut record).await {
        Ok(me) => me,
        Err(error) => {
            if !apply_terminal_error(shared, &record, &error) {
                shared.update_status(&record, SeatStatus::Unreachable, None);
            }
            return;
        }
    };
    shared.note_address(&record, me.address);
    record.note_working_address(me.address);
    if me.state == SeatDeviceState::Pending {
        shared.update_status(&record, SeatStatus::Pending, None);
        return;
    }
    let connected = *shared.status.borrow() == SeatStatus::Connected;
    if connected {
        shared.update_status(&record, SeatStatus::Connected, None);
        return;
    }
    match client::health(&record, shared.timeouts).await {
        Ok(health) => {
            let next = if health.api_version == naso_api::API_VERSION
                && health.seat_protocol == naso_api::SEAT_PROTOCOL
            {
                SeatStatus::Connected
            } else {
                SeatStatus::VersionMismatch
            };
            shared.update_status(&record, next, None);
        }
        Err(error) => {
            if !apply_terminal_error(shared, &record, &error) {
                shared.update_status(&record, SeatStatus::Unreachable, None);
            }
        }
    }
}

/// Kayıtlı adreslerde, olmazsa mDNS ile bulunan adreste sabitlenmiş TLS ile `me` sorgular.
///
/// mDNS ilanı güvenilmezdir: bulunan adreste parmak izi tutmaması ana bilgisayarın kimliğinin
/// değiştiği anlamına gelmez (sahte ilan, yeniden kullanılan adres); o adres yok sayılır ve
/// kayıtlı adreslerden gelen hata bildirilir.
async fn locate(shared: &Shared, record: &mut SeatRecord) -> Result<Me, SeatError> {
    let first = match client::me(record, shared.timeouts).await {
        Ok(me) => return Ok(me),
        Err(error @ (SeatError::Revoked | SeatError::RateLimited)) => return Err(error),
        Err(error) => error,
    };
    let Some(found) = shared.discoverer.find(record.server_id.clone()).await else {
        return Err(first);
    };
    if found.port == 0 || !crate::offer::valid_addresses(&found.addrs) {
        return Err(first);
    }
    record.addrs = found.addrs;
    record.port = found.port;
    match client::me(record, shared.timeouts).await {
        Ok(me) => Ok(me),
        Err(error @ (SeatError::Revoked | SeatError::RateLimited)) => Err(error),
        Err(_) => Err(first),
    }
}

fn apply_terminal_error(shared: &Shared, record: &SeatRecord, error: &SeatError) -> bool {
    match error {
        SeatError::IdentityChanged => {
            shared.update_status(record, SeatStatus::IdentityChanged, None);
            true
        }
        SeatError::Revoked => {
            shared.update_status(record, SeatStatus::Revoked, None);
            true
        }
        SeatError::RateLimited => true,
        _ => false,
    }
}

fn new_token() -> Result<String, SeatError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| SeatError::Token)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::with_capacity(64);
    for &byte in &bytes {
        token.push(char::from(HEX[usize::from(byte >> 4)]));
        token.push(char::from(HEX[usize::from(byte & 15)]));
    }
    bytes.zeroize();
    Ok(token)
}
