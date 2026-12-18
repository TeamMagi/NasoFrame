//! Masaüstü kabuğunun şifreli depolarını, çalışanını ve yerel API'sini yönetir.

mod lazy_perceive;
mod license;
mod model_keys;
mod pipeline;
mod update_journal;

pub use model_keys::HostModelKeys;
pub use naso_api::LicenseHandle;
pub use update_journal::{UpdateEvent, UpdateJournal};

use std::{fmt, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use naso_api::{AppState, SecurityPolicy, SessionToken};
use naso_auth::{AuthError, AuthService};
use naso_link::{LinkConfig, LinkService};
use naso_queue::{GpuSemaphore, SqliteJobQueue};
use naso_store::{ClinicStore, FileStore, JobStore, LinkStore, StoreError, UserStore};
use naso_worker::{Worker, WorkerConfig, WorkerHandle};
use tokio::{sync::oneshot, task::JoinHandle};

/// Şifreli depoların anahtar kaynağı.
pub enum StoreKey {
    /// Üretimde işletim sisteminin anahtar deposunu kullanır.
    Keychain,
    /// Sentetik testlerde çağıranın sağladığı anahtarı kullanır.
    Fixed([u8; 32]),
}

impl fmt::Debug for StoreKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keychain => "StoreKey::Keychain",
            Self::Fixed(_) => "StoreKey::Fixed([gizli])",
        })
    }
}

/// Masaüstü ana sürecinin depolama ve imzalı model ayarları.
pub struct HostConfig {
    /// Lisans sunucusu ayarları; yoksa geliştirme denetimi kapalıdır.
    pub license: Option<LicenseConfig>,
    /// İş ve medya depolarının ortak üst dizini; kullanıcı deposu doğrudan buradadır.
    pub data_dir: PathBuf,
    /// Depolar açılırken kullanılacak anahtar kaynağı.
    pub store_key: StoreKey,
    /// ONNX Runtime kitaplığı; yoksa ORT_DYLIB_PATH kullanılır.
    pub ort_library: Option<PathBuf>,
    /// İmzalı algılama modellerinin kök dizini.
    pub models_root: Option<PathBuf>,
    /// Onaltılık kodlanmış güvenilen model imza açık anahtarları.
    pub trusted_model_keys: Vec<String>,
}

/// Ana süreç açılış hatası; belirteç veya hasta verisi içermez.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// Lisans sunucusu yapılandırması geçersiz veya hazırlanamadı.
    #[error("Lisans sunucusu yapılandırılamadı.")]
    License,
    /// Aynı depoyu başka bir ana süreç açık tutuyor.
    #[error("Uygulama zaten açık olabilir.")]
    AlreadyRunning,
    /// Şifreli depolardan biri açılamadı.
    #[error("Uygulama deposu açılamadı: {0}")]
    Store(StoreError),
    /// Güvenli oturum belirteci oluşturulamadı.
    #[error("Güvenli oturum belirteci oluşturulamadı.")]
    Token,
    /// Loopback dinleyicisi açılamadı veya adresi okunamadı.
    #[error("Yerel API başlatılamadı.")]
    Listener,
    /// İşleme hattının aşama sırası veya politikası geçersiz.
    #[error("İşleme hattı kurulamadı.")]
    Pipeline,
    /// Kullanıcı yönetimi servisi hazırlanamadı.
    #[error("Kullanıcı yönetimi başlatılamadı.")]
    Auth,
    /// Telefon bağlantısı servisi hazırlanamadı.
    #[error("Telefon bağlantısı başlatılamadı.")]
    Link,
}

/// Lisans sunucusunun adresi ve imza doğrulama anahtarı.
pub struct LicenseConfig {
    /// HTTPS sunucu kökü; HTTP yalnız açık loopback adreslerinde kabul edilir.
    pub server_url: String,
    /// Ed25519 sunucu açık anahtarının onaltılık kodlaması.
    pub server_public_key: String,
}

impl LicenseConfig {
    /// İki derleme ayarını birlikte çözümler; yarım yapılandırmayı reddeder.
    pub fn from_options(url: Option<&str>, key: Option<&str>) -> Result<Option<Self>, HostError> {
        match (
            url.filter(|value| !value.is_empty()),
            key.filter(|value| !value.is_empty()),
        ) {
            (None, None) => Ok(None),
            (Some(url), Some(key)) => Ok(Some(Self {
                server_url: url.into(),
                server_public_key: key.into(),
            })),
            _ => Err(HostError::License),
        }
    }
}

impl From<StoreError> for HostError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::InUse => Self::AlreadyRunning,
            error => Self::Store(error),
        }
    }
}

impl From<AuthError> for HostError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Store(error) => error.into(),
            _ => Self::Auth,
        }
    }
}

/// Yerel API, iş çalışanı ve medya deposunun sahibi.
///
/// Depo kilitlerini bırakmadan önce [`Self::shutdown`] çağrılmalıdır.
pub struct Host {
    base_url: String,
    token: String,
    files: Arc<FileStore>,
    link: Arc<LinkService>,
    stop: Option<oneshot::Sender<()>>,
    server: Option<JoinHandle<std::io::Result<()>>>,
    worker: Option<WorkerHandle>,
    renewal: Option<JoinHandle<()>>,
    license: Option<naso_api::LicenseHandle>,
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Host {
    /// Tokio içinde depoları, gerçek işleme hattını ve kimlik denetimli API'yi açar.
    /// Algılama modeli yoksa API açılır, işler açık bir model hatasıyla sonlanır.
    pub async fn start(config: HostConfig) -> Result<Self, HostError> {
        Self::start_with_link_config(config, LinkConfig::default()).await
    }

    /// Telefon ağı ayarlarını enjekte ederek başlatır; testlerde mDNS kapatılıp port sıfır seçilir.
    pub async fn start_with_link_config(
        config: HostConfig,
        link_config: LinkConfig,
    ) -> Result<Self, HostError> {
        // Bütün depolar aynı dizindedir: yedek ve imha (naso-store) bunu varsayar.
        let license = license::open(&config)?;
        let dir = &config.data_dir;
        let (jobs, files, users, link_store, clinic) = match &config.store_key {
            StoreKey::Keychain => (
                JobStore::open(dir)?,
                FileStore::open(dir)?,
                UserStore::open(dir)?,
                LinkStore::open(dir)?,
                ClinicStore::open(dir)?,
            ),
            StoreKey::Fixed(key) => (
                JobStore::open_with_key(dir, key)?,
                FileStore::open_with_key(dir, key)?,
                UserStore::open_with_key(dir, key)?,
                LinkStore::open_with_key(dir, key)?,
                ClinicStore::open_with_key(dir, key)?,
            ),
        };
        let files = Arc::new(files);
        // Kullanıcı yokken API kurulum modundadır; oturum istenmez (ADR 0016).
        let auth = AuthService::new(users)?;
        let pipeline = Arc::new(pipeline::build(
            &config,
            Arc::clone(&files),
            license.clone(),
            tokio::runtime::Handle::current(),
        )?);
        let token = new_token()?;
        let session_token = SessionToken::new(&token).map_err(|_| HostError::Token)?;
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let listener = naso_api::bind(address)
            .await
            .map_err(|_| HostError::Listener)?;
        let address = listener.local_addr().map_err(|_| HostError::Listener)?;
        // Sonraki adımlar hatasız kurulur; açık servis başlangıç hatasında yetim kalmaz.
        let link = Arc::new(
            LinkService::open(link_store, Arc::clone(&files), link_config)
                .await
                .map_err(|_| HostError::Link)?,
        );
        let queue = Arc::new(SqliteJobQueue::new(jobs));
        let mut state = AppState::new(queue.clone())
            .with_token(session_token)
            .with_security(SecurityPolicy::local_default())
            .with_auth(auth)
            .with_clinic(Arc::new(clinic), files.clone())
            .with_link(Arc::clone(&link));
        if let Some(handle) = &license {
            state = state.with_license(handle.clone());
        }
        // Koltuk yüzeyi lisans dahil bütün servisler bağlandıktan sonra kurulur (ADR 0022).
        let seat_surface = naso_api::seat_router(state.clone()).map_err(|_| HostError::Link)?;
        link.attach_seat_surface(seat_surface);
        if let Some(gate) = state.seat_session_gate() {
            link.set_session_gate(gate);
        }
        state.recover_clinic().await;
        let renewal = license
            .as_ref()
            .map(|handle| license::renewal(handle.clone()));
        let worker = Worker::spawn(
            queue,
            pipeline,
            GpuSemaphore::default(),
            WorkerConfig::default(),
        );
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(naso_api::serve(listener, state, async move {
            let _ = stopped.await;
        }));
        Ok(Self {
            base_url: format!("http://{address}"),
            token,
            files,
            link,
            stop: Some(stop),
            server: Some(server),
            worker: Some(worker),
            renewal,
            license,
        })
    }

    /// Süreç içi lisans ve model anahtarı erişimi için ortak tutamacı klonlar.
    pub fn license_handle(&self) -> Option<naso_api::LicenseHandle> {
        self.license.clone()
    }

    /// Loopback API'nin port dahil kök adresini verir.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// 32 rastgele bayttan üretilen 64 onaltılık karakterli oturum belirtecini verir.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// İş girdilerinin yazılabileceği şifreli medya deposunu verir.
    pub fn files(&self) -> &Arc<FileStore> {
        &self.files
    }

    /// API'ye nazik kapanış bildirir, çalışanı durdurur ve depo sahipliğini bırakır.
    /// Açık kalan HTTP bağlantıları için en fazla beş saniye bekler.
    /// Çağıranın klonladığı medya deposu, son Arc bırakılana kadar açık kalır.
    pub async fn shutdown(mut self) {
        if let Some(renewal) = self.renewal.take() {
            renewal.abort();
            let _ = renewal.await;
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            worker.shutdown().await;
        }
        if let Some(mut server) = self.server.take() {
            match tokio::time::timeout(Duration::from_secs(5), &mut server).await {
                Ok(Ok(Ok(()))) => {}
                Ok(_) => tracing::warn!("Yerel API kapanırken hata oluştu."),
                Err(_) => {
                    tracing::warn!("Yerel API kapanış süresi doldu.");
                    server.abort();
                    let _ = server.await;
                }
            }
        }
        self.link.shutdown().await;
        // İptal edilen yenilemenin bloklayan çağrısı da tamamlanmış olmalıdır.
        if let Some(license) = self.license.take() {
            let _ = license.status().await;
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(renewal) = self.renewal.take() {
            renewal.abort();
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(server) = self.server.take() {
            server.abort();
        }
        // Koltuk yüzeyi uygulama durumu üzerinden link hizmetini tutar; bırakılmazsa
        // `shutdown` çağrılmadan düşürülen sunucunun depo kilitleri açık kalır.
        self.link.detach_seat_surface();
        // WorkerHandle bırakılınca yeni iş alımı durdurulur.
    }
}

fn new_token() -> Result<String, HostError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| HostError::Token)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::with_capacity(64);
    for byte in bytes {
        token.push(char::from(HEX[usize::from(byte >> 4)]));
        token.push(char::from(HEX[usize::from(byte & 15)]));
    }
    Ok(token)
}
