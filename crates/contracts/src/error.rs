use crate::{StageKind, ViewLabel};
/// Arayüze iletilebilen hata kodları.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Geçersiz girdi.
    InvalidInput,
    /// Yüz bulunamadı.
    NoFace,
    /// Görünüm eksik.
    MissingView,
    /// Model kullanılamıyor.
    ModelUnavailable,
    /// GPU kullanılamıyor.
    GpuUnavailable,
    /// Zaman aşımı.
    Timeout,
    /// İptal.
    Cancelled,
    /// İstenen kayıt (ör. iş) bulunamadı.
    NotFound,
    /// Kaydın mevcut durumu isteğe izin vermiyor (ör. biten işi iptal etmek).
    Conflict,
    /// Kullanıcı oturumu yok, geçersiz ya da süresi dolmuş; giriş bilgisi hatalı (ADR 0016).
    Unauthorized,
    /// Kullanıcının rolü ya da lisans bu işleme izin vermiyor (ADR 0016).
    Forbidden,
    /// Parola doğru; ikinci doğrulama kodu gerekli (ADR 0016).
    SecondFactorRequired,
    /// İç hata.
    Internal,
}
/// Serileştirilebilir hata; mesaj ve alanlar hasta verisi içermez.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ErrorInfo {
    /// Hata kodu.
    pub code: ErrorCode,
    /// Hasta verisi içermeyen arayüz mesajı.
    pub message: String,
    /// Hatanın oluştuğu aşama.
    pub stage: Option<StageKind>,
    /// İlgili dosya kimliği.
    pub file_id: Option<String>,
    /// İlgili görünüm.
    pub view: Option<ViewLabel>,
    /// Yeniden deneme uygun mu.
    pub retryable: bool,
}

/// Yalnız Rust içinde taşınan aşama hatası; serileştirilmez.
#[derive(Debug, thiserror::Error)]
#[error("{message}", message = .info.message)]
pub struct StageError {
    /// Arayüze iletilebilen, hasta verisi içermeyen hata.
    pub info: ErrorInfo,
    /// Yalnız log için teknik ayrıntı; arayüze aktarılmaz.
    pub detail: Option<String>,
}
impl StageError {
    pub(crate) fn internal(message: &str) -> Self {
        Self {
            info: ErrorInfo {
                code: ErrorCode::Internal,
                message: message.into(),
                stage: None,
                file_id: None,
                view: None,
                retryable: false,
            },
            detail: None,
        }
    }
}
impl From<StageError> for ErrorInfo {
    fn from(error: StageError) -> Self {
        error.info
    }
}
/// Sözleşme sürümü veya değer doğrulama hatası.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContractError {
    /// Desteklenmeyen sözleşme sürümü.
    #[error("Desteklenmeyen sürüm: {actual}; beklenen: {expected}")]
    UnsupportedVersion {
        /// Beklenen sürüm.
        expected: u32,
        /// Alınan sürüm.
        actual: u32,
    },
    /// Değişmezi ihlal eden alan veya açıklama.
    #[error("Geçersiz sözleşme değeri: {0}")]
    InvalidValue(
        /// Geçersiz alanın adı veya doğrulama açıklaması.
        String,
    ),
}
pub(crate) fn validate_version(actual: u32, expected: u32) -> Result<(), ContractError> {
    if actual == expected {
        Ok(())
    } else {
        Err(ContractError::UnsupportedVersion { expected, actual })
    }
}
/// Koşul sağlanmıyorsa alan yolunu taşıyan `InvalidValue` döndürür.
///
/// Sayı alanlarında şarttır: JSON NaN/sonsuz taşıyamaz, `serde_json` bunları `null` yazar.
pub(crate) fn validate_field(valid: bool, field: &str) -> Result<(), ContractError> {
    if valid {
        Ok(())
    } else {
        Err(ContractError::InvalidValue(field.into()))
    }
}
pub(crate) fn validate_progress(value: Option<f32>) -> Result<(), ContractError> {
    if value.is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v)) {
        Err(ContractError::InvalidValue("stage_progress".into()))
    } else {
        Ok(())
    }
}
