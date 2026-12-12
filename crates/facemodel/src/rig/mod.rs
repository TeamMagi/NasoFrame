//! Rig / bölge dosyası: burun araçları için kontrol köşeleri, ağırlıklar,
//! pivotlar ve kişiye bağlı ölçüm noktaları (`schema_version: 1`).
//!
//! Dosya yalnız **şablon** üzerinde tanımlıdır: ölçüm noktaları (yüz indeksi +
//! barycentric), araçların kontrol köşeleri ve ağırlıkları. Kişiye özel konumlar
//! fit edilmiş köşelerden hesaplanır ([`Rig::landmark_positions`]); araçlar
//! ([`Rig::apply_tool`]) ve klinik ölçümler ([`Rig::measurements`]) aynı
//! köşelerden çalışır. Köşe sırası kutsaldır; hiçbir işlem köşeleri
//! yeniden sıralamaz. Geometri metre, araç değerleri mm/derecedir.
//!
//! Gerçek FLAME 2023 Open dosyası henüz yok; [`Rig::build_synthetic`]
//! sentetik modele göre makul bir rig üretir. Sözleşme: `docs/contracts/rig/`.

mod apply;
mod build;
mod error;
mod geometry;
mod measure;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::FaceModel;
use crate::topology::template_hash;

pub use error::RigError;
pub use measure::Measurements;

/// Rig sözleşmesinin sürümü.
pub const SCHEMA_VERSION: u32 = 1;

/// Araç ağırlıklarının taşabileceği en uzak sınır: `nose` bölgesi + bu kadar mesh halkası.
pub const ZONE_RINGS: usize = 2;

/// Zorunlu ölçüm noktası adları.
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

/// v1 araç adları (dosyadaki sıra).
pub const TOOL_NAMES: [&str; 6] = [
    "dorsal_hump",
    "tip_projection",
    "tip_rotation",
    "alar_width",
    "bridge_width",
    "nose_length",
];

/// Şablon yüzeyi üzerinde bir nokta: yüz indeksi ve barycentric ağırlıklar.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SurfacePoint {
    /// Şablon yüz indeksi.
    pub face: u32,
    /// Yüzün üç köşesine göre barycentric ağırlıklar (toplam 1).
    pub bary: [f64; 3],
    /// Yüzün köşe indeksleri (`faces[face]`); Rig yüz tablosu taşımadığı için
    /// dosyada tekrar edilir. `validate_against` modelle eşleşmesini denetler.
    pub vertices: [u32; 3],
}

/// Araç değerinin birimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// Milimetre.
    Mm,
    /// Derece.
    Deg,
}

/// Aracın pivotu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum PivotDef {
    /// Adı verilen ölçüm noktası.
    Landmark(String),
    /// Kontrol köşelerinin ağırlıklı merkezi.
    Centroid,
}

/// Aracın hareket ekseni / yönü; kişiye uysun diye ölçüm noktalarından türetilir.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum AxisDef {
    /// `from` noktasından `to` noktasına birim vektör.
    Between {
        /// Başlangıç ölçüm noktası.
        from: String,
        /// Bitiş ölçüm noktası.
        to: String,
    },
    /// Sabit yön (uygulanırken normalize edilir).
    Fixed([f64; 3]),
    /// Sırt profili normali: sagittal düzlemde `nasion`→`pronasale` doğrusuna
    /// dik, dışa (öne/yukarı) bakan birim vektör. Rig köşe/yüz topolojisi
    /// taşımadığı için gerçek köşe normali yerine bu kişiye bağlı yön kullanılır.
    Normal,
    /// Yanal eksen: +X (kişinin solu). Yanal araçlarda yön, köşenin orta hatta
    /// göre tarafına göre ±X olur.
    LateralX,
}

/// Bir burun aracının tanımı.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ToolDef {
    /// Araç adı (bkz. [`TOOL_NAMES`]).
    pub name: String,
    /// Değer birimi.
    pub unit: Unit,
    /// Alt sınır (birimiyle).
    pub min: f64,
    /// Üst sınır (birimiyle).
    pub max: f64,
    /// Kontrol köşeleri: artan sıralı, tekrarsız şablon köşe indeksleri.
    pub vertices: Vec<u32>,
    /// Köşe başına ağırlık `[0, 1]`; `vertices` ile aynı uzunluk.
    pub weights: Vec<f64>,
    /// Pivot.
    pub pivot: PivotDef,
    /// Eksen / yön.
    pub axis: AxisDef,
}

/// Rig dosyası.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Rig {
    /// Sözleşme sürümü; her zaman [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Şablonun özeti ([`crate::topology::template_hash`]).
    pub template_hash: String,
    /// Ölçüm noktaları (ad → şablon yüzeyinde konum).
    pub landmarks: BTreeMap<String, SurfacePoint>,
    /// Araçlar (v1 sırası: [`TOOL_NAMES`]).
    pub tools: Vec<ToolDef>,
}

impl Rig {
    /// Dosyayı okunabilir JSON'a yazar.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("Rig serileştirilebilir olmalı")
    }

    /// JSON'dan dosyayı okur.
    pub fn from_json(s: &str) -> Result<Self, RigError> {
        Ok(serde_json::from_str(s)?)
    }

    /// Dosyayı modelle karşılaştırır: sürüm, hash, indeksler, ağırlıklar,
    /// sınırlar ve zorunlu noktalar.
    pub fn validate_against(&self, model: &FaceModel) -> Result<(), RigError> {
        let invalid = |reason: String| Err(RigError::Invalid { reason });

        if self.schema_version != SCHEMA_VERSION {
            return invalid(format!(
                "desteklenmeyen schema_version: {} (beklenen {SCHEMA_VERSION})",
                self.schema_version
            ));
        }
        let expected = template_hash(model);
        if self.template_hash != expected {
            return invalid(format!(
                "template_hash uyuşmuyor: dosya {}, model {expected}",
                self.template_hash
            ));
        }

        for name in REQUIRED_LANDMARKS {
            if !self.landmarks.contains_key(name) {
                return Err(RigError::MissingLandmark(name.to_owned()));
            }
        }
        for (name, point) in &self.landmarks {
            if point.face as usize >= model.face_count() {
                return invalid(format!(
                    "{name}: yüz indeksi {} aralık dışında (yüz sayısı {})",
                    point.face,
                    model.face_count()
                ));
            }
            if model.faces()[point.face as usize] != point.vertices {
                return invalid(format!(
                    "{name}: köşe indeksleri {:?} modeldeki yüzle {:?} uyuşmuyor",
                    point.vertices,
                    model.faces()[point.face as usize]
                ));
            }
            let sum: f64 = point.bary.iter().sum();
            if point.bary.iter().any(|b| !b.is_finite() || *b < -1e-9) || (sum - 1.0).abs() > 1e-6 {
                return invalid(format!(
                    "{name}: barycentric ağırlıklar geçersiz {:?}",
                    point.bary
                ));
            }
        }

        let landmark_exists = |name: &str| {
            if self.landmarks.contains_key(name) {
                Ok(())
            } else {
                Err(RigError::MissingLandmark(name.to_owned()))
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        for tool in &self.tools {
            let name = &tool.name;
            if !seen.insert(name.as_str()) {
                return invalid(format!("{name}: araç adı tekrar ediyor"));
            }
            if !(tool.min.is_finite() && tool.max.is_finite() && tool.min <= 0.0 && tool.max >= 0.0)
                || tool.min >= tool.max
            {
                return invalid(format!(
                    "{name}: sınırlar geçersiz ({}..{}); min < 0 < max olmalı",
                    tool.min, tool.max
                ));
            }
            if tool.vertices.is_empty() || tool.vertices.len() != tool.weights.len() {
                return invalid(format!(
                    "{name}: köşe ({}) ve ağırlık ({}) sayıları geçersiz",
                    tool.vertices.len(),
                    tool.weights.len()
                ));
            }
            if tool.vertices.windows(2).any(|w| w[0] >= w[1]) {
                return invalid(format!("{name}: köşeler artan sıralı ve tekrarsız değil"));
            }
            if let Some(&last) = tool.vertices.last()
                && last as usize >= model.vertex_count()
            {
                return invalid(format!(
                    "{name}: köşe indeksi {last} aralık dışında (köşe sayısı {})",
                    model.vertex_count()
                ));
            }
            if tool
                .weights
                .iter()
                .any(|w| !w.is_finite() || !(0.0..=1.0).contains(w))
            {
                return invalid(format!("{name}: ağırlık [0, 1] dışında"));
            }
            if let PivotDef::Landmark(l) = &tool.pivot {
                landmark_exists(l)?;
            }
            match &tool.axis {
                AxisDef::Between { from, to } => {
                    landmark_exists(from)?;
                    landmark_exists(to)?;
                }
                AxisDef::Fixed(v) => {
                    if geometry::normalize(*v).is_none() {
                        return invalid(format!("{name}: sabit eksen sıfır veya sonlu değil"));
                    }
                }
                AxisDef::Normal => {
                    landmark_exists("nasion")?;
                    landmark_exists("pronasale")?;
                }
                AxisDef::LateralX => {}
            }
        }
        Ok(())
    }
}
