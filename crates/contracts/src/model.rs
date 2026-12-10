use crate::ContractError;
use crate::error::validate_field;
/// Model manifesti sözleşmesinin sürümü.
pub const MODEL_SCHEMA_VERSION: u32 = 1;
/// Tensör eleman türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum TensorType {
    /// 32 bit kayan nokta.
    F32,
    /// 16 bit kayan nokta.
    F16,
    /// 8 bit işaretsiz tamsayı.
    U8,
    /// 64 bit işaretli tamsayı.
    I64,
}
/// Model giriş veya çıkış tensörü.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct TensorSpec {
    /// Tensör adı.
    pub name: String,
    /// Eleman türü.
    pub dtype: TensorType,
    /// Boyutlar; None dinamik boyuttur.
    pub shape: Vec<Option<u32>>,
}

/// Renk kanalı sırası.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum ColorOrder {
    /// Kırmızı, yeşil, mavi.
    Rgb,
    /// Mavi, yeşil, kırmızı.
    Bgr,
}
/// Tensör eksen sırası.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum TensorLayout {
    /// Parti, kanal, yükseklik, genişlik.
    Nchw,
    /// Parti, yükseklik, genişlik, kanal.
    Nhwc,
}
/// Model görüntü ön işleme ayarları.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Preprocess {
    /// Hedef genişlik; piksel.
    pub width: u32,
    /// Hedef yükseklik; piksel.
    pub height: u32,
    /// Kanal sırası.
    pub color: ColorOrder,
    /// Tensör düzeni.
    pub layout: TensorLayout,
    /// Piksel değerine uygulanan çarpan.
    pub pixel_scale: f32,
    /// Kanal başına çıkarılan ortalama.
    pub mean: [f32; 3],
    /// Kanal başına bölünen standart sapma.
    pub std: [f32; 3],
}

/// Paket içindeki model dosyası.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ModelFile {
    /// Paket köküne göre göreli yol; mutlak yol ve üst dizin yasaktır.
    pub path: String,
    /// Diskteki baytların 64 küçük onaltılık karakterli SHA-256 özeti.
    pub sha256: String,
    /// Diskteki dosyanın bayt boyutu.
    pub size_bytes: u64,
}

/// Model bileşenlerinin lisans bilgileri.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ModelLicense {
    /// Kod lisansı.
    pub code: String,
    /// Ağırlık lisansı.
    pub weights: String,
    /// Eğitim verisi lisansı.
    pub training_data: String,
    /// Gerekli atıf.
    pub attribution: Option<String>,
}

/// Model paketinin manifesti. İmza ayrı manifest.sig dosyasındadır; yükleyici imzayı zorunlu tutar (SAM-7).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ModelManifest {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Model adı.
    pub name: String,
    /// Model sürümü.
    pub version: String,
    /// Model dosyası.
    pub file: ModelFile,
    /// Giriş tensörleri.
    pub inputs: Vec<TensorSpec>,
    /// Çıkış tensörleri.
    pub outputs: Vec<TensorSpec>,
    /// Ön işleme ayarları.
    pub preprocess: Preprocess,
    /// Lisans bilgileri.
    pub license: ModelLicense,
    /// Diskteki dosya şifreli mi.
    pub encrypted: bool,
}
impl ModelManifest {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, MODEL_SCHEMA_VERSION)?;
        let path = &self.file.path;
        if path.is_empty()
            || path.starts_with(['/', '\\'])
            || path.contains(':')
            || path.split(['/', '\\']).any(|part| part == "..")
        {
            return Err(ContractError::InvalidValue("file.path".into()));
        }
        let hash = &self.file.sha256;
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ContractError::InvalidValue("file.sha256".into()));
        }
        let pre = &self.preprocess;
        validate_field(pre.pixel_scale.is_finite(), "preprocess.pixel_scale")?;
        validate_field(pre.mean.iter().all(|v| v.is_finite()), "preprocess.mean")?;
        validate_field(
            pre.std.iter().all(|v| v.is_finite() && *v != 0.0),
            "preprocess.std",
        )?;
        validate_field(pre.width > 0, "preprocess.width")?;
        validate_field(pre.height > 0, "preprocess.height")?;
        Ok(())
    }
}
