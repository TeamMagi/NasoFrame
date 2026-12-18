use crate::{ErrorCode, GeometryResult, JobId, JobRequest, MediaInput, PhotoInfo, StageError};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

/// İşleme zincirinin aşaması.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    /// Girdi alımı.
    Ingest,
    /// Algılama.
    Perceive,
    /// Model oturtma.
    Fit,
    /// Geometri iyileştirme.
    Refine,
    /// Doku üretimi.
    Texture,
    /// Çıktı paketleme.
    Package,
}

/// Paketleme aşamasının kuyruğa teslim edilecek son çıktısı.
#[derive(Clone)]
pub struct PackagedOutput {
    /// Paketlenmiş GLB baytları.
    pub glb: Vec<u8>,
    /// Geometri sonucu.
    pub result: GeometryResult,
}

/// Yönü düzeltilmiş, serileştirilmeyen fotoğraf çıktısı.
#[derive(Clone)]
pub struct IngestedPhoto {
    /// Düzeltilmiş boyutlar ve yalnız gerekli kamera bilgileri.
    pub info: PhotoInfo,
    /// Satır sıralı RGB8; uzunluğu genişlik × yükseklik × 3 bayttır.
    pub rgb: Vec<u8>,
}

impl std::fmt::Debug for IngestedPhoto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IngestedPhoto")
            .field("info", &self.info)
            .field("rgb_bayt_sayisi", &self.rgb.len())
            .finish()
    }
}

/// Ingest aşamasının serileştirilmeyen ara çıktısı.
#[derive(Debug, Clone)]
pub struct IngestedPhotos {
    /// Girdi sırasını koruyan, çözülmüş fotoğraflar.
    pub photos: Vec<IngestedPhoto>,
    /// Kare seçimi aşamasına bırakılan, çözülmemiş videolar.
    pub videos: Vec<MediaInput>,
}

/// Algılamada bir görünümü tamamlamak üzere seçilen video karesi.
pub struct SelectedVideoFrame {
    /// Kaynak klibin başlangıcına göre zaman, milisaniye.
    pub timestamp_ms: u64,
    /// Kaynak video kimliğini ve seçilen görünümü taşıyan yönü düzeltilmiş kare.
    pub photo: IngestedPhoto,
}

/// Algılama çıktısında fotoğraflardan sonra aynı sırayla yer alan seçilmiş kareler.
pub struct SelectedVideoFrames {
    /// Her seçilen görünüm için en fazla bir kare.
    pub frames: Vec<SelectedVideoFrame>,
}

/// Türe göre saklanan aşama çıktıları.
///
/// İki aşama aynı temel türü üretecekse ayrı newtype türleri kullanmalıdır.
#[derive(Default)]
pub struct Artifacts {
    values: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}
impl Artifacts {
    /// Boş bir çıktı deposu oluşturur.
    pub fn new() -> Self {
        Self::default()
    }

    /// Tür yoksa ekler; çakışmada eski değer korunur.
    pub fn insert<T: Any + Send + Sync>(&mut self, value: T) -> Result<(), StageError> {
        match self.values.entry(TypeId::of::<T>()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Box::new(value));
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                Err(StageError::internal("Çıktı türü zaten var."))
            }
        }
    }

    /// Türün değerini salt okunur getirir.
    pub fn get<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.values.get(&TypeId::of::<T>())?.downcast_ref()
    }

    /// Zorunlu çıktıyı getirir; yoksa aşama hatası döndürür.
    pub fn require<T: Any + Send + Sync>(&self) -> Result<&T, StageError> {
        self.get()
            .ok_or_else(|| StageError::internal("Zorunlu çıktı bulunamadı."))
    }

    /// Çıktıları atomik olarak birleştirir; tür çakışırsa depo hiç değişmez.
    ///
    /// Diğer depo sahipliğiyle alınır ve hata durumunda tüketilir.
    pub fn merge(&mut self, other: Self) -> Result<(), StageError> {
        if other.values.keys().any(|key| self.values.contains_key(key)) {
            return Err(StageError::internal("Birleştirmede çıktı türü çakıştı."));
        }
        self.values.extend(other.values);
        Ok(())
    }
}

/// İşbirlikli durdurma belirtecinin durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelState {
    /// Çalışma sürebilir.
    Running,
    /// İptal istendi.
    Cancelled,
    /// Süre doldu.
    TimedOut,
}

/// Kopyalar arasında paylaşılan durdurma belirteci; ilk geçiş kazanır.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    state: Arc<AtomicU8>,
}
impl CancelToken {
    /// Çalışıyor durumunda belirteç oluşturur.
    pub fn new() -> Self {
        Self::default()
    }
    /// Hâlâ çalışıyorsa iptal durumuna geçirir.
    pub fn cancel(&self) {
        let _ = self
            .state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
    }
    /// Hâlâ çalışıyorsa zaman aşımı durumuna geçirir.
    pub fn time_out(&self) {
        let _ = self
            .state
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire);
    }
    /// Güncel durumu okur.
    pub fn state(&self) -> CancelState {
        match self.state.load(Ordering::Acquire) {
            0 => CancelState::Running,
            1 => CancelState::Cancelled,
            _ => CancelState::TimedOut,
        }
    }
    /// İptal veya zaman aşımı olup olmadığını bildirir.
    pub fn is_stopped(&self) -> bool {
        self.state() != CancelState::Running
    }
    /// Durdurma isteğini uygun hata koduna çevirir.
    pub fn check(&self) -> Result<(), StageError> {
        let (code, message) = match self.state() {
            CancelState::Running => return Ok(()),
            CancelState::Cancelled => (ErrorCode::Cancelled, "İş iptal edildi."),
            CancelState::TimedOut => (ErrorCode::Timeout, "İşin süresi doldu."),
        };
        let mut error = StageError::internal(message);
        error.info.code = code;
        Err(error)
    }
}

/// Aşamaya salt okunur sunulan iş bağlamı.
pub struct StageContext {
    job_id: JobId,
    request: JobRequest,
    artifacts: Artifacts,
    cancel: CancelToken,
    progress: Arc<dyn Fn(f32) + Send + Sync>,
}
impl StageContext {
    /// İş bağlamını başlangıç çıktıları ve ilerleme geri çağrımıyla kurar.
    pub fn new(
        job_id: JobId,
        request: JobRequest,
        artifacts: Artifacts,
        cancel: CancelToken,
        progress: Arc<dyn Fn(f32) + Send + Sync>,
    ) -> Self {
        Self {
            job_id,
            request,
            artifacts,
            cancel,
            progress,
        }
    }
    /// İş kimliğini getirir.
    pub fn job_id(&self) -> &JobId {
        &self.job_id
    }
    /// İsteği salt okunur getirir.
    pub fn request(&self) -> &JobRequest {
        &self.request
    }
    /// Önceki aşamaların çıktılarını salt okunur getirir.
    pub fn artifacts(&self) -> &Artifacts {
        &self.artifacts
    }
    /// Worker'ın başarılı aşama çıktısını birleştirmesi için değiştirilebilir erişim sağlar.
    ///
    /// Aşama yalnız &StageContext aldığından bu metodu çağıramaz.
    pub fn artifacts_mut(&mut self) -> &mut Artifacts {
        &mut self.artifacts
    }
    /// İşbirlikli iptal ve zaman aşımı belirtecini getirir.
    pub fn cancel(&self) -> &CancelToken {
        &self.cancel
    }
    /// NaN değerini yok sayar; diğer değerleri 0..=1 aralığına kırpar.
    pub fn report_progress(&self, progress: f32) {
        if !progress.is_nan() {
            (self.progress)(progress.clamp(0.0, 1.0));
        }
    }
}

/// Senkron, nesne güvenli işleme aşaması.
///
/// Worker yalnız başarılı çıktıyı birleştirir. Zaman aşımı işbirliklidir:
/// uygulama uzun işlemlerde bağlamın iptal belirtecini kontrol etmelidir.
pub trait Stage: Send + Sync {
    /// Aşama türü.
    fn kind(&self) -> StageKind;
    /// Sabit aşama adı.
    fn name(&self) -> &'static str;
    /// GPU gereksinimi; varsayılan olarak gerekmez.
    fn needs_gpu(&self) -> bool {
        false
    }
    /// Bağlamı okuyarak yeni çıktı deposu üretir.
    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError>;
}
