use crate::{ContractError, ErrorInfo, GeometryResult, StageKind, ViewLabel};
/// İş sözleşmelerinin desteklenen sürümü.
pub const JOB_SCHEMA_VERSION: u32 = 1;
/// İşin opak kimliği; JSON'da düz metin olarak taşınır.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct JobId(
    /// İş kimliğinin opak metin değeri.
    pub String,
);
/// İşleme kalite seçimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    /// Hızlı işleme.
    Fast,
    /// Yüksek kalite.
    High,
}
/// Girdi ortamının türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// Fotoğraf.
    Photo,
    /// Video.
    Video,
}
/// İşlenecek ortam.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MediaInput {
    /// Dosya deposundaki kimlik.
    pub file_id: String,
    /// Ortam türü.
    pub kind: MediaKind,
    /// İstenen görünüm.
    pub view: Option<ViewLabel>,
}

/// Yeni iş isteği.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct JobRequest {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Kalite seçimi.
    pub quality: QualityMode,
    /// Girdi ortamları.
    pub media: Vec<MediaInput>,
}
impl JobRequest {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, JOB_SCHEMA_VERSION)?;
        crate::error::validate_field(!self.media.is_empty(), "media")?;
        for media in &self.media {
            crate::error::validate_field(!media.file_id.is_empty(), "media.file_id")?;
        }
        Ok(())
    }
}

/// İşin yaşam döngüsü durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Kuyrukta.
    Queued,
    /// Çalışıyor.
    Running,
    /// Başarılı.
    Succeeded,
    /// Başarısız.
    Failed,
    /// İptal edildi.
    Cancelled,
}
/// İş durumu yanıtı.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct JobStatusResponse {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// İş kimliği.
    pub job_id: JobId,
    /// İş durumu.
    pub state: JobState,
    /// Güncel aşama.
    pub stage: Option<StageKind>,
    /// Aşama ilerlemesi; 0 ile 1 arasında.
    pub stage_progress: Option<f32>,
    /// Arayüze güvenle iletilecek hata.
    pub error: Option<ErrorInfo>,
    /// Başarılı geometri çıktısı.
    pub result: Option<GeometryResult>,
}
impl JobStatusResponse {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, JOB_SCHEMA_VERSION)?;
        crate::error::validate_progress(self.stage_progress)?;
        if let Some(result) = &self.result {
            result.validate()?;
        }
        Ok(())
    }
}

/// İşin ilerleme olayı.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ProgressEvent {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// İş kimliği.
    pub job_id: JobId,
    /// İş durumu.
    pub state: JobState,
    /// Güncel aşama.
    pub stage: Option<StageKind>,
    /// Aşama ilerlemesi; 0 ile 1 arasında.
    pub stage_progress: Option<f32>,
    /// Hasta verisi içermeyen ilerleme mesajı.
    pub message: Option<String>,
    /// Arayüze güvenle iletilecek hata.
    pub error: Option<ErrorInfo>,
    /// Unix başlangıcından itibaren milisaniye.
    pub at_unix_ms: u64,
}
impl ProgressEvent {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, JOB_SCHEMA_VERSION)?;
        crate::error::validate_progress(self.stage_progress)?;
        Ok(())
    }
}
