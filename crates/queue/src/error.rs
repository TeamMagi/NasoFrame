/// Kuyruk işlemi hatası.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    /// İş bulunamadı; hiç kaydedilmemiş veya saklama sınırı nedeniyle silinmiş olabilir.
    #[error("İş bulunamadı.")]
    NotFound,
    /// İstek sözleşmeye uymuyor.
    #[error("Geçersiz iş isteği: {0}")]
    InvalidRequest(
        /// Sözleşme doğrulama hatası.
        naso_contracts::ContractError,
    ),
    /// İşin mevcut durumu bu işleme izin vermiyor.
    #[error("İşin durumu bu işleme izin vermiyor: {state:?}")]
    InvalidState {
        /// Mevcut durum.
        state: naso_contracts::JobState,
    },
    /// Sonuç henüz hazır değil.
    #[error("İş sonucu henüz hazır değil.")]
    ResultNotReady,
    /// Bekleyen iş sınırı doldu.
    #[error("Kuyruk dolu.")]
    Full,
    /// Kalıcı iş deposu işlemi tamamlanamadı.
    #[error("İş deposuna erişilemedi.")]
    Storage,
}

impl From<naso_store::StoreError> for QueueError {
    fn from(error: naso_store::StoreError) -> Self {
        tracing::error!(%error, "İş deposu işlemi başarısız oldu.");
        Self::Storage
    }
}
