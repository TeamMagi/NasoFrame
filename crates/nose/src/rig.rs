//! Modelden bağımsız rig sözleşmesi ve doğrulaması.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::NoseError;
use crate::engine::normalize;

/// Desteklenen rig sürümü.
pub const SCHEMA_VERSION: u32 = 1;

/// Zorunlu antropometrik ölçüm noktaları.
pub const REQUIRED_LANDMARKS: [&str; 12] = [
    "glabella",
    "nasion",
    "rhinion",
    "supratip",
    "pronasale",
    "columella",
    "subnasale",
    "labrale_superius",
    "alar_left",
    "alar_right",
    "alar_crease_left",
    "alar_crease_right",
];

/// Birinci sürümün araç adları ve üretim sırası.
pub const TOOL_NAMES: [&str; 6] = [
    "dorsal_hump",
    "tip_projection",
    "tip_rotation",
    "alar_width",
    "bridge_width",
    "nose_length",
];

/// Şablon yüzünde barycentric ölçüm noktası.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfacePoint {
    /// Şablon yüz indeksi; yüz tablosu olmadan doğrulanamaz.
    pub face: u32,
    /// Üç köşenin ağırlıkları; toplamları birdir.
    pub bary: [f64; 3],
    /// Yüzün şablon köşe indeksleri.
    pub vertices: [u32; 3],
}

/// Araç değerinin birimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Milimetre.
    Mm,
    /// Derece.
    Deg,
}

/// Dönüşün taban geometriden çözülen pivotu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotDef {
    /// Adı verilen ölçüm noktası.
    Landmark(String),
    /// Kontrol köşelerinin ağırlıklı merkezi.
    Centroid,
}

/// Taban geometriye göre hareket ekseni.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisDef {
    /// İki ölçüm noktası arasındaki yön.
    Between {
        /// Başlangıç noktası.
        from: String,
        /// Bitiş noktası.
        to: String,
    },
    /// Normalize edilecek sabit yön.
    Fixed([f64; 3]),
    /// Sagittal düzlemde nasion→pronasale doğrultusunun profil normali.
    Normal,
    /// Kişinin soluna bakan +X; yanal ötelemede yumuşak taraf işareti kullanılır.
    LateralX,
}

/// Kontrol köşeleri, ağırlıkları ve sınırlarıyla bir araç.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    /// Benzersiz araç adı.
    pub name: String,
    /// Değer birimi.
    pub unit: Unit,
    /// Sıfırdan küçük alt sınır.
    pub min: f64,
    /// Sıfırdan büyük üst sınır.
    pub max: f64,
    /// Artan sıralı ve tekrarsız kontrol köşeleri.
    pub vertices: Vec<u32>,
    /// Köşe başına [0, 1] aralığında ağırlık.
    pub weights: Vec<f64>,
    /// Dönüş pivotu.
    pub pivot: PivotDef,
    /// Hareket ekseni.
    pub axis: AxisDef,
}

/// Birinci sürüm rig JSON sözleşmesi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Şablon özeti; model bulunmadığından burada karşılaştırılmaz.
    pub template_hash: String,
    /// Adlarına göre ölçüm noktaları.
    pub landmarks: BTreeMap<String, SurfacePoint>,
    /// Deltaların deterministik toplama sırasını da belirleyen araçlar.
    pub tools: Vec<ToolDef>,
}

impl Rig {
    /// JSON'u okur; köşe sayısına bağlı denetimler için ayrıca [`Self::validate`] gerekir.
    pub fn from_json(json: &str) -> Result<Self, NoseError> {
        serde_json::from_str(json)
            .map_err(|error| NoseError::InvalidRig(format!("JSON okunamadı: {error}")))
    }

    /// Model gerektirmeyen sürüm, nokta, indeks, ağırlık ve araç denetimleri.
    pub fn validate(&self, vertex_count: usize) -> Result<(), NoseError> {
        let invalid = |reason: String| NoseError::InvalidRig(reason);
        if self.schema_version != SCHEMA_VERSION {
            return Err(invalid(format!(
                "desteklenmeyen sürüm: {}",
                self.schema_version
            )));
        }
        for name in REQUIRED_LANDMARKS {
            self.require_landmark(name)?;
        }
        for (name, point) in &self.landmarks {
            if point.vertices.iter().any(|&i| i as usize >= vertex_count) {
                return Err(invalid(format!(
                    "{name}: ölçüm noktası köşesi aralık dışında"
                )));
            }
            let sum: f64 = point.bary.iter().sum();
            if point.bary.iter().any(|b| !b.is_finite() || *b < -1e-9)
                || !sum.is_finite()
                || (sum - 1.0).abs() > 1e-6
            {
                return Err(invalid(format!("{name}: barycentric ağırlıklar geçersiz")));
            }
        }
        let mut seen = BTreeSet::new();
        for tool in &self.tools {
            let name = &tool.name;
            if !seen.insert(name) {
                return Err(NoseError::DuplicateTool(name.clone()));
            }
            if !tool.min.is_finite() || !tool.max.is_finite() || tool.min >= 0.0 || tool.max <= 0.0
            {
                return Err(invalid(format!("{name}: min < 0 < max olmalı")));
            }
            if tool.vertices.is_empty() || tool.vertices.len() != tool.weights.len() {
                return Err(invalid(format!(
                    "{name}: köşe ve ağırlık sayıları geçersiz"
                )));
            }
            if tool.vertices.windows(2).any(|pair| pair[0] >= pair[1])
                || tool.vertices.iter().any(|&i| i as usize >= vertex_count)
            {
                return Err(invalid(format!(
                    "{name}: köşe sırası veya aralığı geçersiz"
                )));
            }
            if tool
                .weights
                .iter()
                .any(|w| !w.is_finite() || !(0.0..=1.0).contains(w))
            {
                return Err(invalid(format!("{name}: ağırlık [0, 1] dışında")));
            }
            if let PivotDef::Landmark(name) = &tool.pivot {
                self.require_landmark(name)?;
            }
            match &tool.axis {
                AxisDef::Between { from, to } => {
                    self.require_landmark(from)?;
                    self.require_landmark(to)?;
                }
                AxisDef::Fixed(axis) if normalize(*axis).is_none() => {
                    return Err(invalid(format!(
                        "{name}: sabit eksen sıfır veya sonlu değil"
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn require_landmark(&self, name: &str) -> Result<(), NoseError> {
        if self.landmarks.contains_key(name) {
            Ok(())
        } else {
            Err(NoseError::MissingLandmark(name.to_owned()))
        }
    }
}
