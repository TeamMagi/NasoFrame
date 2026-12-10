//! `schema_version: 1` topoloji sözleşme dosyası.
//!
//! Biçim JSON'dur (serde). Alanlar ve anlamları için
//! `docs/contracts/topology/README.md` dosyasına bakın.

use std::collections::BTreeMap;

use naso_mesh::TriMesh;
use serde::{Deserialize, Serialize};

use crate::FaceModel;
use crate::topology::anatomy::Anatomy;
use crate::topology::axes::check_axes;
use crate::topology::error::TopologyError;
use crate::topology::regions::Regions;
use crate::topology::uv::split_or_error;

/// Bu modülün ürettiği/okuduğu sözleşme sürümü.
pub const SCHEMA_VERSION: u32 = 1;

/// UV yönteminin adı.
const UV_METHOD: &str = "cylindrical-v0";

/// Sözleşmede sabitlenen eksen kuralı.
fn contract_axes() -> AxesInfo {
    AxesInfo {
        up: "+Y".to_owned(),
        forward: "+Z".to_owned(),
        left: "+X".to_owned(),
        unit: "m".to_owned(),
    }
}

/// Eksen kuralı bloğu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct AxesInfo {
    /// Yukarı eksen.
    pub up: String,
    /// İleri (yüzün baktığı) eksen.
    pub forward: String,
    /// Kişinin soluna giden eksen.
    pub left: String,
    /// Uzunluk birimi.
    pub unit: String,
}

/// Model kimliği ve sayıları.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ModelInfo {
    /// Modelin kaynağı (`.nfm` başlığından).
    pub source: String,
    /// Köşe sayısı `N`.
    pub vertex_count: usize,
    /// Yüz sayısı `F`.
    pub face_count: usize,
    /// Şablon köşe + yüz baytlarının FNV-1a 64 özeti (küçük harf hex).
    pub template_hash: String,
}

/// UV bölmesi bloğu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct UvData {
    /// UV üretim yöntemi (`cylindrical-v0`).
    pub method: String,
    /// Bölünmüş köşe sayısı `M`.
    pub split_vertex_count: usize,
    /// Bölünmüş köşe → kaynak köşe eşlemesi (uzunluk `M`).
    pub source_vertex: Vec<u32>,
    /// Bölünmüş köşe UV'leri (uzunluk `M`).
    pub uv: Vec<[f64; 2]>,
    /// Bölünmüş yüz indeksleri (uzunluk `F`).
    pub faces: Vec<[u32; 3]>,
}

/// Eksen kuralı doğrulamasında kullanılan referans köşeler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ReferenceVertices {
    /// Burun ucu köşesi.
    pub nose_tip: u32,
    /// Çene köşesi.
    pub chin: u32,
    /// Sol göz köşesi (+X tarafı).
    pub left_eye: u32,
    /// Sağ göz köşesi (−X tarafı).
    pub right_eye: u32,
}

impl ReferenceVertices {
    /// Sentetik/gerçek şablon mesh'inden geometrik referans köşeleri seçer.
    ///
    /// - Burun ucu: en büyük `z`.
    /// - Çene: en küçük `y`.
    /// - Gözler: sınır kutusu oranlarıyla hedeflenen sol/sağ göz
    ///   noktalarına en yakın köşeler.
    pub fn from_geometry(mesh: &TriMesh) -> Result<Self, TopologyError> {
        let (min, max) = mesh.bounding_box().ok_or_else(|| TopologyError::Axis {
            reason: "mesh boş, referans köşe seçilemez".to_owned(),
        })?;
        let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];

        let nose_tip = argmax_axis(mesh, 2);
        let chin = argmin_axis(mesh, 1);

        let eye_target = |x_fraction: f64| {
            [
                min[0] + x_fraction * size[0],
                min[1] + 0.63 * size[1],
                max[2] - 0.12 * size[2],
            ]
        };
        let left_eye = nearest_vertex(mesh, eye_target(0.78));
        let right_eye = nearest_vertex(mesh, eye_target(0.22));

        Ok(Self {
            nose_tip,
            chin,
            left_eye,
            right_eye,
        })
    }

    /// Anatomik analizden referans köşeleri alır.
    ///
    /// - Burun ucu: profildeki pronasale köşesi.
    /// - Çene: pogonion (çene ucu) köşesi.
    /// - Gözler: göz küresi bileşeninin ön kutbu (küre yoksa tahmini göz noktasına
    ///   en yakın kafa köşesi).
    pub fn from_anatomy(anatomy: &Anatomy) -> Self {
        Self {
            nose_tip: anatomy.nose_tip_vertex,
            chin: anatomy.pogonion_vertex,
            left_eye: anatomy.left_eye_vertex,
            right_eye: anatomy.right_eye_vertex,
        }
    }
}

/// Verilen eksende en büyük değere sahip köşe indeksi.
fn argmax_axis(mesh: &TriMesh, axis: usize) -> u32 {
    let mut best = 0_u32;
    let mut best_value = f64::NEG_INFINITY;
    for (index, position) in mesh.positions.iter().enumerate() {
        if position[axis] > best_value {
            best_value = position[axis];
            best = index as u32;
        }
    }
    best
}

/// Verilen eksende en küçük değere sahip köşe indeksi.
fn argmin_axis(mesh: &TriMesh, axis: usize) -> u32 {
    let mut best = 0_u32;
    let mut best_value = f64::INFINITY;
    for (index, position) in mesh.positions.iter().enumerate() {
        if position[axis] < best_value {
            best_value = position[axis];
            best = index as u32;
        }
    }
    best
}

/// Hedef noktaya en yakın köşe indeksi.
fn nearest_vertex(mesh: &TriMesh, target: [f64; 3]) -> u32 {
    let mut best = 0_u32;
    let mut best_distance = f64::INFINITY;
    for (index, position) in mesh.positions.iter().enumerate() {
        let dx = position[0] - target[0];
        let dy = position[1] - target[1];
        let dz = position[2] - target[2];
        let distance = dx * dx + dy * dy + dz * dz;
        if distance < best_distance {
            best_distance = distance;
            best = index as u32;
        }
    }
    best
}

/// Topoloji sözleşme dosyası.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct TopologyFile {
    /// Sözleşme sürümü; bu modül `1` üretir.
    pub schema_version: u32,
    /// Model kimliği ve sayıları.
    pub model: ModelInfo,
    /// Eksen kuralı.
    pub axes: AxesInfo,
    /// Bölge adı → köşe indeksleri.
    pub regions: BTreeMap<String, Vec<u32>>,
    /// UV bölmesi.
    pub uv: UvData,
    /// Referans köşeler.
    pub reference_vertices: ReferenceVertices,
}

impl TopologyFile {
    /// Model, bölgeler ve referans köşelerden sözleşme dosyası üretir.
    pub fn build(
        model: &FaceModel,
        regions: Regions,
        refs: ReferenceVertices,
    ) -> Result<Self, TopologyError> {
        if regions.vertex_count != model.vertex_count() {
            return Err(TopologyError::File {
                reason: format!(
                    "bölge köşe sayısı {} model köşe sayısı {} ile uyuşmuyor",
                    regions.vertex_count,
                    model.vertex_count()
                ),
            });
        }
        regions.validate()?;

        let mesh = model.template_mesh();
        check_axes(
            &mesh,
            refs.nose_tip,
            refs.chin,
            refs.left_eye,
            refs.right_eye,
        )?;

        let split = split_or_error(&mesh)?;

        Ok(Self {
            schema_version: SCHEMA_VERSION,
            model: ModelInfo {
                source: model.source().to_owned(),
                vertex_count: model.vertex_count(),
                face_count: model.face_count(),
                template_hash: template_hash(model),
            },
            axes: contract_axes(),
            regions: regions.sets,
            uv: UvData {
                method: UV_METHOD.to_owned(),
                split_vertex_count: split.source_vertex.len(),
                source_vertex: split.source_vertex,
                uv: split.mesh.uvs.clone().unwrap_or_default(),
                faces: split.mesh.faces,
            },
            reference_vertices: refs,
        })
    }

    /// Dosyayı okunabilir JSON'a yazar.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("TopologyFile serileştirilebilir olmalı")
    }

    /// JSON'dan dosyayı okur.
    pub fn from_json(s: &str) -> Result<Self, TopologyError> {
        Ok(serde_json::from_str(s)?)
    }

    /// Dosyayı verilen modelle karşılaştırır: hash, sayılar ve indeksler.
    pub fn validate_against(&self, model: &FaceModel) -> Result<(), TopologyError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(TopologyError::File {
                reason: format!(
                    "desteklenmeyen schema_version: {} (beklenen {SCHEMA_VERSION})",
                    self.schema_version
                ),
            });
        }
        if self.model.vertex_count != model.vertex_count() {
            return Err(TopologyError::File {
                reason: format!(
                    "dosya köşe sayısı {} model köşe sayısı {} ile uyuşmuyor",
                    self.model.vertex_count,
                    model.vertex_count()
                ),
            });
        }
        if self.model.face_count != model.face_count() {
            return Err(TopologyError::File {
                reason: format!(
                    "dosya yüz sayısı {} model yüz sayısı {} ile uyuşmuyor",
                    self.model.face_count,
                    model.face_count()
                ),
            });
        }
        let expected_hash = template_hash(model);
        if self.model.template_hash != expected_hash {
            return Err(TopologyError::File {
                reason: format!(
                    "template_hash uyuşmuyor: dosya {}, model {expected_hash}",
                    self.model.template_hash
                ),
            });
        }
        if self.axes != contract_axes() {
            return Err(TopologyError::File {
                reason: "eksen bloğu sözleşmeyle uyuşmuyor".to_owned(),
            });
        }

        let regions = Regions {
            vertex_count: self.model.vertex_count,
            sets: self.regions.clone(),
        };
        regions.validate()?;

        if self.uv.method != UV_METHOD {
            return Err(TopologyError::File {
                reason: format!("desteklenmeyen UV yöntemi: {}", self.uv.method),
            });
        }
        let split_count = self.model.vertex_count + self.split_copy_count();
        if self.uv.split_vertex_count != self.uv.source_vertex.len()
            || self.uv.split_vertex_count != self.uv.uv.len()
            || self.uv.split_vertex_count != split_count
        {
            return Err(TopologyError::File {
                reason: format!(
                    "split_vertex_count={} source_vertex={} uv={} beklenen={}",
                    self.uv.split_vertex_count,
                    self.uv.source_vertex.len(),
                    self.uv.uv.len(),
                    split_count
                ),
            });
        }
        if self.uv.faces.len() != self.model.face_count {
            return Err(TopologyError::File {
                reason: format!(
                    "UV yüz sayısı {} model yüz sayısı {} ile uyuşmuyor",
                    self.uv.faces.len(),
                    self.model.face_count
                ),
            });
        }

        for (index, &source) in self.uv.source_vertex.iter().enumerate() {
            if source as usize >= self.model.vertex_count {
                return Err(TopologyError::File {
                    reason: format!("source_vertex[{index}]={source} aralık dışında"),
                });
            }
            if index < self.model.vertex_count && source as usize != index {
                return Err(TopologyError::File {
                    reason: format!("source_vertex[{index}]={source}, {index} bekleniyordu"),
                });
            }
        }

        for (index, uv) in self.uv.uv.iter().enumerate() {
            if !uv[0].is_finite() || !uv[1].is_finite() {
                return Err(TopologyError::File {
                    reason: format!("uv[{index}] sonlu değil"),
                });
            }
            if !(0.0..=1.0).contains(&uv[0]) || !(0.0..=1.0).contains(&uv[1]) {
                return Err(TopologyError::File {
                    reason: format!("uv[{index}] = {uv:?}, [0,1] dışında"),
                });
            }
        }

        let split_count = self.uv.source_vertex.len();
        for (face_index, face) in self.uv.faces.iter().enumerate() {
            for &corner in face {
                if corner as usize >= split_count {
                    return Err(TopologyError::File {
                        reason: format!(
                            "yüz {face_index}: bölünmüş köşe indeksi {corner} aralık dışında"
                        ),
                    });
                }
            }
        }

        let refs = &self.reference_vertices;
        for (role, index) in [
            ("nose_tip", refs.nose_tip),
            ("chin", refs.chin),
            ("left_eye", refs.left_eye),
            ("right_eye", refs.right_eye),
        ] {
            if index as usize >= self.model.vertex_count {
                return Err(TopologyError::File {
                    reason: format!("{role} indeksi {index} aralık dışında"),
                });
            }
        }
        let mesh = model.template_mesh();
        check_axes(
            &mesh,
            refs.nose_tip,
            refs.chin,
            refs.left_eye,
            refs.right_eye,
        )?;

        Ok(())
    }

    /// Dosyadaki eşlemeyle bölünmüş mesh'i yeniden kurar.
    ///
    /// `source_vertex[i]` model şablonundaki kaynak köşeyi gösterir; UV'ler ve
    /// yüzler dosyadan alınır. Dosya [`TopologyFile::validate_against`] ile
    /// doğrulanmış olmalıdır; aksi halde panik yerine geçersiz mesh hatası
    /// [`TopologyError`] değil, `expect` ile yakalanır.
    pub fn split_mesh(&self, model: &FaceModel) -> TriMesh {
        let template = model.template();
        let positions: Vec<[f64; 3]> = self
            .uv
            .source_vertex
            .iter()
            .map(|&source| template[source as usize])
            .collect();
        let mut mesh = TriMesh::new(positions, self.uv.faces.clone())
            .expect("doğrulanmış topoloji dosyasından geçerli mesh beklenir");
        mesh.uvs = Some(self.uv.uv.clone());
        mesh
    }

    /// Bölünmüş köşe sayısından model köşe sayısını çıkararak kopya sayısı.
    fn split_copy_count(&self) -> usize {
        // `source_vertex` ilk N köşede kimlik eşlemesi olduğundan kopya sayısı
        // doğrudan M − N'dir.
        self.uv
            .split_vertex_count
            .saturating_sub(self.model.vertex_count)
    }
}

/// Model şablonunun kararlı özeti.
///
/// FNV-1a 64; önce `v_template` `f64` little-endian baytları (köşe sırasıyla),
/// sonra `faces` `u32` little-endian baytları beslenir. Çıktı 16 haneli küçük
/// harf hex'tir.
pub fn template_hash(model: &FaceModel) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET;
    let mut eat = |byte: u8| {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(PRIME);
    };

    for vertex in model.template() {
        for coordinate in vertex {
            for byte in coordinate.to_le_bytes() {
                eat(byte);
            }
        }
    }
    for face in model.faces() {
        for index in face {
            for byte in index.to_le_bytes() {
                eat(byte);
            }
        }
    }

    format!("{hash:016x}")
}
