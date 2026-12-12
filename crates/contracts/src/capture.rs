use crate::ContractError;
use crate::error::validate_field;
/// Çekim doğrulama sözleşmesinin sürümü.
pub const CAPTURE_SCHEMA_VERSION: u32 = 1;
/// Kişiye göre çekim görünümü; açı işaretleri eksen sözleşmesindedir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum ViewLabel {
    /// Ön.
    Front,
    /// Sol çapraz.
    LeftOblique,
    /// Sağ çapraz.
    RightOblique,
    /// Sol yan; yaw yaklaşık -90 derece.
    LeftProfile,
    /// Sağ yan; yaw yaklaşık +90 derece.
    RightProfile,
    /// Alttan; pitch negatif.
    Basal,
}
/// OpenCV pinhole kamera içselleri; piksel birimindedir (ADR 0002).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Intrinsics {
    /// Yatay odak uzaklığı.
    pub fx: f64,
    /// Dikey odak uzaklığı.
    pub fy: f64,
    /// Asal noktanın yatay konumu.
    pub cx: f64,
    /// Asal noktanın dikey konumu.
    pub cy: f64,
}

/// Kamera içsellerinin kaynağı.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum IntrinsicsSource {
    /// EXIF verisi.
    Exif,
    /// Varsayılan değer.
    Assumed,
}
/// Görüntünün kaynağı.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum FrameSource {
    /// Fotoğraf.
    Photo,
    /// Video karesi.
    VideoFrame,
}
/// Doğrulama sorununun etkisi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// İşlemeyi engeller.
    Blocking,
    /// Uyarı.
    Warning,
}
/// Çekim doğrulama sorunları.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    /// Bulanık.
    Blurry,
    /// Çok karanlık.
    TooDark,
    /// Çok aydınlık.
    TooBright,
    /// Yüz çok küçük.
    FaceTooSmall,
    /// Yüz yok.
    NoFace,
    /// Birden çok yüz.
    MultipleFaces,
    /// Yanlış çekim yuvası.
    WrongSlot,
    /// Zorunlu görünüm eksik.
    MissingRequiredView,
    /// Gözlük.
    Glasses,
    /// Saç örtüşmesi.
    HairOcclusion,
}
/// Çekim doğrulama bulgusu.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ValidationIssue {
    /// Sorun kodu.
    pub code: IssueCode,
    /// Sorunun etkisi.
    pub severity: Severity,
    /// Hasta verisi içermeyen açıklama.
    pub message: String,
    /// İlgili görünüm.
    pub view: Option<ViewLabel>,
    /// İlgili dosya.
    pub file_id: Option<String>,
}

/// Yön düzeltmesi uygulanmış görüntü bilgisi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PhotoInfo {
    /// Dosya kimliği.
    pub file_id: String,
    /// Görüntü kaynağı.
    pub source: FrameSource,
    /// EXIF yönü uygulandıktan sonraki genişlik; piksel.
    pub width: u32,
    /// EXIF yönü uygulandıktan sonraki yükseklik; piksel.
    pub height: u32,
    /// Özgün EXIF yön kodu.
    pub exif_orientation: u8,
    /// Kamera içselleri.
    pub intrinsics: Option<Intrinsics>,
    /// İçsellerin kaynağı.
    pub intrinsics_source: Option<IntrinsicsSource>,
    /// İstenen görünüm.
    pub requested_view: Option<ViewLabel>,
    /// Algılanan görünüm.
    pub detected_view: Option<ViewLabel>,
    /// Model +Y ekseni etrafında derece.
    pub yaw_deg: Option<f64>,
    /// Model +X ekseni etrafında derece.
    pub pitch_deg: Option<f64>,
    /// Model +Z ekseni etrafında derece.
    pub roll_deg: Option<f64>,
}

/// Çekim doğrulama sonucu.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CaptureValidation {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Görüntü bilgileri.
    pub photos: Vec<PhotoInfo>,
    /// Doğrulama bulguları.
    pub issues: Vec<ValidationIssue>,
}
impl CaptureValidation {
    /// İlk engelleyici bulguyu algılama aşamasına ait iş hatasına dönüştürür.
    pub fn blocking_error(&self) -> Option<crate::ErrorInfo> {
        let issue = self
            .issues
            .iter()
            .find(|issue| issue.severity == Severity::Blocking)?;
        Some(crate::ErrorInfo {
            code: match issue.code {
                IssueCode::NoFace => crate::ErrorCode::NoFace,
                IssueCode::MissingRequiredView => crate::ErrorCode::MissingView,
                _ => crate::ErrorCode::InvalidInput,
            },
            message: issue.message.clone(),
            stage: Some(crate::StageKind::Perceive),
            file_id: issue.file_id.clone(),
            view: issue.view,
            retryable: false,
        })
    }

    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, CAPTURE_SCHEMA_VERSION)?;
        for photo in &self.photos {
            if let Some(k) = &photo.intrinsics {
                validate_field(k.fx.is_finite() && k.fx > 0.0, "photos.intrinsics.fx")?;
                validate_field(k.fy.is_finite() && k.fy > 0.0, "photos.intrinsics.fy")?;
                validate_field(k.cx.is_finite(), "photos.intrinsics.cx")?;
                validate_field(k.cy.is_finite(), "photos.intrinsics.cy")?;
            }
            for (field, angle) in [
                ("photos.yaw_deg", photo.yaw_deg),
                ("photos.pitch_deg", photo.pitch_deg),
                ("photos.roll_deg", photo.roll_deg),
            ] {
                validate_field(angle.is_none_or(f64::is_finite), field)?;
            }
        }
        Ok(())
    }
}
impl CaptureValidation {
    /// İşlemeyi engelleyen bir bulgu olup olmadığını bildirir.
    pub fn has_blocking(&self) -> bool {
        self.issues.iter().any(|i| i.severity == Severity::Blocking)
    }
}
