use crate::error::validate_field;
use crate::{ContractError, JobId, ViewLabel};
/// Geometri sonucu sözleşmesinin sürümü.
pub const GEOMETRY_SCHEMA_VERSION: u32 = 1;
/// Ölçeğin kaynağı.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum ScaleSource {
    /// Bilinen göz bebekleri arası uzaklık.
    KnownIpd,
    /// İris ölçümü.
    Iris,
    /// Göz bebekleri arası uzaklık önseli.
    IpdPrior,
    /// Birleşik kestirim.
    Combined,
}
/// Metre cinsinden geometriye uygulanan ölçek bilgisi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ScaleInfo {
    /// Ölçek çarpanı.
    pub factor: f64,
    /// Göreli ölçek belirsizliği.
    pub sigma_rel: f64,
    /// Ölçek kaynağı.
    pub source: ScaleSource,
    /// Ölçek tahmini mi.
    pub estimated: bool,
}

/// Burun ölçümleri; bulunamayan değerler NaN yerine None olur.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct NoseMeasurements {
    /// Burun uzunluğu; mm.
    pub nose_length_mm: Option<f64>,
    /// Uç çıkıntısı; mm.
    pub tip_projection_mm: Option<f64>,
    /// Kanat genişliği; mm.
    pub alar_width_mm: Option<f64>,
    /// Nazofrontal açı; derece.
    pub nasofrontal_angle_deg: Option<f64>,
    /// Nazolabial açı; derece.
    pub nasolabial_angle_deg: Option<f64>,
    /// Sırt sapması; mm.
    pub dorsal_deviation_mm: Option<f64>,
}

/// Kullanılan görünüm.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ViewUse {
    /// Dosya kimliği.
    pub file_id: String,
    /// Görünüm etiketi.
    pub view: Option<ViewLabel>,
}

/// Atlanan görünüm.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SkippedView {
    /// Dosya kimliği.
    pub file_id: String,
    /// Görünüm etiketi.
    pub view: Option<ViewLabel>,
    /// Hasta verisi içermeyen atlama nedeni.
    pub reason: String,
}

/// Metre cinsinden geometri çıktısının dosya ve eşleme sözleşmesi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GeometryResult {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// İş kimliği.
    pub job_id: JobId,
    /// Şablon özeti.
    pub template_hash: String,
    /// GLB dosya kimliği.
    pub glb_file_id: String,
    /// Rig dosya kimliği.
    pub rig_file_id: String,
    /// Rig köşe sayısı.
    pub rig_vertex_count: u32,
    /// GLB köşe j için rig köşe indeksi; uzunluk GLB köşe sayısıdır. Köşeler yeniden sıralanmaz.
    pub glb_to_rig_vertex: Vec<u32>,
    /// Ölçek bilgisi.
    pub scale: ScaleInfo,
    /// Burun ölçümleri.
    pub measurements: NoseMeasurements,
    /// Kullanılan görünümler.
    pub used_views: Vec<ViewUse>,
    /// Atlanan görünümler.
    pub skipped_views: Vec<SkippedView>,
}
impl GeometryResult {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, GEOMETRY_SCHEMA_VERSION)?;
        if self
            .glb_to_rig_vertex
            .iter()
            .any(|&i| i >= self.rig_vertex_count)
        {
            return Err(ContractError::InvalidValue("glb_to_rig_vertex".into()));
        }
        let scale = &self.scale;
        validate_field(
            scale.factor.is_finite() && scale.factor > 0.0,
            "scale.factor",
        )?;
        validate_field(
            scale.sigma_rel.is_finite() && scale.sigma_rel >= 0.0,
            "scale.sigma_rel",
        )?;
        let m = &self.measurements;
        for (field, value) in [
            ("measurements.nose_length_mm", m.nose_length_mm),
            ("measurements.tip_projection_mm", m.tip_projection_mm),
            ("measurements.alar_width_mm", m.alar_width_mm),
            (
                "measurements.nasofrontal_angle_deg",
                m.nasofrontal_angle_deg,
            ),
            ("measurements.nasolabial_angle_deg", m.nasolabial_angle_deg),
            ("measurements.dorsal_deviation_mm", m.dorsal_deviation_mm),
        ] {
            validate_field(value.is_none_or(f64::is_finite), field)?;
        }
        Ok(())
    }
}
