//! Hasta, açık rıza, seans ve kişisel veri içermeyen denetim sözleşmeleri.
use crate::error::{validate_field, validate_version};
use crate::{ContractError, JobId, JobStatusResponse, MediaInput};
/// Hasta sözleşmelerinin desteklenen sürümü.
pub const PATIENT_SCHEMA_VERSION: u32 = 1;
/// Asgari hasta kaydı.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Patient {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Rastgele kimlik.
    pub id: String,
    /// Kırpılmış ad soyad.
    pub full_name: String,
    /// Klinik dosya numarası.
    pub file_number: Option<String>,
    /// Doğum yılı.
    pub birth_year: Option<u16>,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: i64,
}
/// Sürümlü açık rıza kaydı.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Consent {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Rastgele kimlik.
    pub id: String,
    /// Hasta kimliği.
    pub patient_id: String,
    /// Rıza metninin sürümü.
    pub text_version: String,
    /// Verilme zamanı, Unix saniyesi.
    pub granted_at: i64,
    /// Kaydeden kullanıcı kimliği.
    pub recorded_by: Option<String>,
    /// Geri alınma zamanı, Unix saniyesi.
    pub withdrawn_at: Option<i64>,
}
/// Bir hastanın medya ve iş bağlantıları.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Session {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Rastgele kimlik.
    pub id: String,
    /// Hasta kimliği.
    pub patient_id: String,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: i64,
    /// İsteğe bağlı etiket.
    pub label: Option<String>,
    /// Seans medyası.
    pub media: Vec<MediaInput>,
    /// Bağlı işler.
    pub jobs: Vec<JobId>,
}
/// `records.json` içeriği; medya ve GLB sonuçları arşivde ayrı dosyalardır.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PatientExport {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Hasta kaydı.
    pub patient: Patient,
    /// Rıza geçmişi.
    pub consents: Vec<Consent>,
    /// Hasta seansları.
    pub sessions: Vec<Session>,
    /// Seansların iş durumları ve mevcut sonuç bilgileri.
    pub jobs: Vec<JobStatusResponse>,
}
/// Denetlenen eylem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    /// Giriş.
    Login,
    /// Başarısız giriş.
    LoginFailed,
    /// Hasta oluşturma.
    PatientCreated,
    /// Hasta görüntüleme.
    PatientViewed,
    /// Hasta güncelleme.
    PatientUpdated,
    /// Hasta silme.
    PatientDeleted,
    /// Hasta dışa verme.
    PatientExported,
    /// Rıza verme.
    ConsentGranted,
    /// Rızayı geri alma.
    ConsentWithdrawn,
    /// Seans oluşturma.
    SessionCreated,
    /// Medya ekleme.
    MediaAdded,
    /// İş oluşturma.
    JobCreated,
    /// Cihaz eşleştirme.
    DevicePaired,
    /// Cihaz kaldırma.
    DeviceRemoved,
    /// Kullanıcı oluşturma.
    UserCreated,
    /// Kullanıcı güncelleme.
    UserUpdated,
    /// Kullanıcı silme.
    UserDeleted,
}
/// Denetlenen nesnenin türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum AuditObject {
    /// Kullanıcı.
    User,
    /// Hasta.
    Patient,
    /// Seans.
    Session,
    /// İş.
    Job,
    /// Cihaz.
    Device,
    /// Rıza.
    Consent,
}
/// Denetlenen işlemin sonucu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    /// Başarılı.
    Success,
    /// Reddedildi.
    Denied,
    /// Başarısız.
    Failed,
}
/// Ad ve dosya adı taşımayan denetim girdisi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct AuditEntry {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Birden başlayan sıra.
    pub seq: u64,
    /// İşlem zamanı, Unix saniyesi.
    pub at: i64,
    /// Kullanıcı kimliği.
    pub user_id: Option<String>,
    /// Eylem.
    pub action: AuditAction,
    /// Nesne türü.
    pub object: Option<AuditObject>,
    /// Nesne kimliği.
    pub object_id: Option<String>,
    /// Sonuç.
    pub outcome: AuditOutcome,
}
fn id(value: &str) -> Result<(), ContractError> {
    validate_field(
        value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "id",
    )
}
fn text(value: &str, min: usize, max: usize, field: &str) -> Result<(), ContractError> {
    validate_field(
        (min..=max).contains(&value.chars().count()) && !value.chars().any(char::is_control),
        field,
    )
}
impl Patient {
    /// Sürümü, kimlikleri ve alan sınırlarını doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_version(self.schema_version, PATIENT_SCHEMA_VERSION)?;
        id(&self.id)?;
        text(&self.full_name, 1, 200, "full_name")?;
        validate_field(self.full_name.trim() == self.full_name, "full_name")?;
        if let Some(v) = &self.file_number {
            text(v, 0, 64, "file_number")?;
        }
        validate_field(
            self.birth_year.is_none_or(|v| (1900..=2100).contains(&v)),
            "birth_year",
        )
    }
}
impl Consent {
    /// Sürümü, kimlikleri ve metin sürümünü doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_version(self.schema_version, PATIENT_SCHEMA_VERSION)?;
        id(&self.id)?;
        id(&self.patient_id)?;
        if let Some(v) = &self.recorded_by {
            id(v)?;
        }
        text(&self.text_version, 1, 64, "text_version")
    }
}
impl Session {
    /// Sürümü, kimlikleri ve koleksiyon sınırlarını doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_version(self.schema_version, PATIENT_SCHEMA_VERSION)?;
        id(&self.id)?;
        id(&self.patient_id)?;
        if let Some(v) = &self.label {
            text(v, 0, 200, "label")?;
        }
        validate_field(self.media.len() <= 64 && self.jobs.len() <= 256, "session")?;
        for v in &self.media {
            id(&v.file_id)?;
        }
        for v in &self.jobs {
            id(&v.0)?;
        }
        Ok(())
    }
}
impl AuditEntry {
    /// Sürümü ve yalnız kimlik taşıma kuralını doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_version(self.schema_version, PATIENT_SCHEMA_VERSION)?;
        validate_field(self.seq > 0, "seq")?;
        if let Some(v) = &self.user_id {
            id(v)?;
        }
        if let Some(v) = &self.object_id {
            if self.object == Some(AuditObject::Job) && v.len() == 36 {
                validate_field(
                    v.bytes().enumerate().all(|(i, b)| match i {
                        8 | 13 | 18 | 23 => b == b'-',
                        _ => b.is_ascii_hexdigit(),
                    }),
                    "object_id",
                )?;
            } else {
                id(v)?;
            }
        }
        validate_field(self.object.is_some() == self.object_id.is_some(), "object")
    }
}
