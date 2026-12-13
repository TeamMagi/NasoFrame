use naso_contracts::{
    CancelToken, CaptureValidation, ErrorInfo, GeometryResult, JobId, JobRequest,
    JobStatusResponse, ProgressEvent, StageKind,
};

use crate::QueueError;

/// Kutulanmış, iş parçacıkları arasında taşınabilen gelecek.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Abonelik anındaki durum ve sonraki olaylar.
pub struct Subscription {
    /// Abonelik anındaki durumun olay biçimi; istemci önce bu olayı görür.
    pub snapshot: ProgressEvent,
    /// Anlık görüntüden sonraki olaylar; iş zaten bitmişse `None`.
    /// Sonradan biten işin terminal olayından sonra alıcı `Closed` döndürür.
    pub updates: Option<tokio::sync::broadcast::Receiver<ProgressEvent>>,
}

/// Çalışanın kuyruktan aldığı iş.
pub struct ClaimedJob {
    /// İş kimliği.
    pub job_id: JobId,
    /// İş isteğinin kopyası.
    pub request: JobRequest,
    /// Çalışan iş için `request_cancel` çağrısıyla iptal edilen ortak belirteç.
    pub cancel: CancelToken,
}

/// İstemci yüzü: iş ver, durum, olay ve sonuç oku, iptal iste.
pub trait JobQueue: Send + Sync {
    /// İsteği doğrular; geçersizse `InvalidRequest`, bekleyen iş sınırı doluysa `Full` döner.
    /// Rastgele kimlikli işi `Queued` olarak kaydeder ve bekleyen çalışanı uyandırır.
    fn submit(&self, request: JobRequest) -> Result<JobStatusResponse, QueueError>;

    /// Önceden ilişkilendirilmiş kimlikle yeni iş kaydeder; mevcut işi değiştirmez.
    fn submit_with_id(
        &self,
        _job_id: JobId,
        _request: JobRequest,
    ) -> Result<JobStatusResponse, QueueError> {
        Err(QueueError::Storage)
    }

    /// Varsa işi iptal edip isteği ve sonuçlarıyla birlikte siler.
    fn cancel_and_delete(&self, _job_id: &JobId) -> Result<(), QueueError> {
        Err(QueueError::Storage)
    }

    /// İşin güncel durumunu getirir; bilinmeyen kimlikte `NotFound` döner.
    fn status(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError>;

    /// Olay kaybetmeden veya yinelemeden güncel duruma abone olur; yoksa `NotFound` döner.
    fn subscribe(&self, job_id: &JobId) -> Result<Subscription, QueueError>;

    /// Başarılı işin GLB baytlarını getirir; yoksa `NotFound` döner.
    /// Bekleyen veya çalışan işte `ResultNotReady`, başarısız veya iptal işte `InvalidState` döner.
    fn result_glb(&self, job_id: &JobId) -> Result<std::sync::Arc<[u8]>, QueueError>;

    /// Bekleyen işi hemen iptal eder ve kuyruktan çıkarıp terminal olay yayımlar.
    /// Çalışan işin belirtecini iptal eder; durum çalışan sonlandırana dek `Running` kalır.
    /// Çalışan işte yineleme zararsızdır; terminal işte `InvalidState`, yoksa `NotFound` döner.
    fn request_cancel(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError>;

    /// Çekim doğrulamasını getirir; iş yoksa `NotFound` döner.
    /// Sonuç yoksa etkin işte `ResultNotReady`, terminal işte `NotFound` döner.
    fn validation(&self, job_id: &JobId) -> Result<CaptureValidation, QueueError>;
}

/// Çalışan yüzü: iş al, ilerleme bildir ve işi sonlandır.
pub trait JobWorkSource: Send + Sync {
    /// En eski bekleyen işi alır, `Running` yapar ve olay yayımlar; gerekirse iş bekler.
    /// İptal edilmiş işler verilmez; gelecek bırakılırsa hiçbir iş kaybolmaz.
    /// Kalıcı depoya erişim hatasında iş alımını gecikmeli tekrar dener.
    fn next_job(&self) -> BoxFuture<'_, ClaimedJob>;

    /// İş beklemeden sıradaki işi alır; bekleyen iş yoksa veya depoya erişilemiyorsa `None` döner.
    fn try_claim(&self) -> Option<ClaimedJob>;

    /// Yalnız çalışan işin çekim doğrulamasını kaydeder; yoksa `NotFound` döner.
    /// Diğer durumda `InvalidState`, geçersiz sonuçta `InvalidRequest` döner; kayıt değişmez.
    fn report_validation(
        &self,
        job_id: &JobId,
        validation: CaptureValidation,
    ) -> Result<(), QueueError>;

    /// Yalnız çalışan işin aşamasını ve ilerlemesini güncelleyip verilen mesajla olay yayımlar.
    /// Sonlu olmayan ilerleme olay üretmeden yok sayılır; diğer değerler 0..=1'e kırpılır.
    /// Mesaj hasta verisi içermemelidir; geçersiz durumda `InvalidState`, yoksa `NotFound` döner.
    fn report_progress(
        &self,
        job_id: &JobId,
        stage: StageKind,
        progress: f32,
        message: Option<String>,
    ) -> Result<(), QueueError>;

    /// Çalışan işi başarılı sonlandırır; sonucu ve GLB'yi saklar, ilerlemeyi `Some(1.0)` yapar.
    /// Sonuç doğrulaması veya kimlik eşleşmesi başarısızsa `InvalidRequest` döner, durum değişmez.
    /// Kimlik uyuşmazlığı `ContractError::InvalidValue("result.job_id".into())` ile bildirilir.
    /// Yoksa `NotFound`, doğrulamadan sonra durum uygun değilse `InvalidState` döner.
    fn complete(
        &self,
        job_id: &JobId,
        result: GeometryResult,
        glb: Vec<u8>,
    ) -> Result<(), QueueError>;

    /// Çalışan işi başarısız sonlandırır; hatayı saklar ve sonucu temizler.
    /// Geçersiz durumda `InvalidState`, bilinmeyen kimlikte `NotFound` döner.
    fn fail(&self, job_id: &JobId, error: ErrorInfo) -> Result<(), QueueError>;

    /// Çalışan işi iptal edilmiş olarak sonlandırır; hatayı ve sonucu temizler.
    /// Geçersiz durumda `InvalidState`, bilinmeyen kimlikte `NotFound` döner.
    fn mark_cancelled(&self, job_id: &JobId) -> Result<(), QueueError>;
}
