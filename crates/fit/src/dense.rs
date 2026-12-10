//! Yoğun öncül kaybı (SER-10): piksel başına UV yazışması ve yüzey normali.
//!
//! M1 ağı piksel başına şablon UV'sini (ve isteğe bağlı kamera uzayı normalini)
//! tahmin eder. [`UvAtlas`], tahmin edilen UV'yi şablon üçgeni ve barycentric
//! koordinata çevirir; her örnek bir "yoğun landmark" olur. Normal terimi, o
//! üçgenin normalini `n_f = normalize((X_b − X_a) × (X_c − X_a))` hedef normale
//! eşler. Terimler [`crate::multiview`] içindeki çok görüntülü fit'e eklenir.

use nalgebra::{Matrix3, Vector3};
use naso_facemodel::topology::SeamSplit;

use crate::error::FitError;
use crate::problem::skew;

/// Bir görüntünün yoğun öncülü (ağ çıktısı ya da mükemmel tahmin).
///
/// Tüm diziler `width·height` uzunluğunda, satır öncelikli `y·width + x`
/// sırasındadır.
#[derive(Debug, Clone, Copy)]
pub struct DensePrior<'a> {
    /// Harita genişliği (görüntü genişliğiyle aynı olmalı).
    pub width: u32,
    /// Harita yüksekliği (görüntü yüksekliğiyle aynı olmalı).
    pub height: u32,
    /// Piksel başına tahmin edilen şablon UV'si; geçersiz = NaN.
    pub uv: &'a [[f32; 2]],
    /// Kamera koordinatında birim normal; geçersiz = `[0, 0, 0]`.
    pub normal: Option<&'a [[f32; 3]]>,
    /// Piksel güveni, `0..1`.
    pub confidence: Option<&'a [f32]>,
}

/// Yoğun terim yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct DenseConfig {
    /// UV yazışma ağırlığı `w_uv`; 0 ise terim kapalı.
    pub uv_weight: f64,
    /// Normal ağırlığı `w_n` (artık birimsizdir); 0 ise terim kapalı.
    pub normal_weight: f64,
    /// Izgara alt örnekleme adımı, piksel (en az 1).
    pub stride: u32,
    /// UV terimi Huber eşiği (piksel).
    pub huber_px: Option<f64>,
    /// Bu değerin altındaki güvene sahip pikseller kullanılmaz.
    pub min_confidence: f32,
}

impl DenseConfig {
    pub(crate) fn validate(&self) -> Result<(), FitError> {
        let nonneg = |value: f64| value.is_finite() && value >= 0.0;
        if !nonneg(self.uv_weight) || !nonneg(self.normal_weight) {
            return Err(FitError::InvalidConfig {
                reason: "yoğun ağırlıklar negatif veya sonlu değil".to_owned(),
            });
        }
        if self.stride == 0 {
            return Err(FitError::InvalidConfig {
                reason: "dense.stride en az 1 olmalı".to_owned(),
            });
        }
        if let Some(delta) = self.huber_px
            && (!delta.is_finite() || delta <= 0.0)
        {
            return Err(FitError::InvalidConfig {
                reason: format!("dense.huber_px pozitif olmalı ({delta})"),
            });
        }
        if !self.min_confidence.is_finite() {
            return Err(FitError::InvalidConfig {
                reason: "dense.min_confidence sonlu olmalı".to_owned(),
            });
        }
        Ok(())
    }
}

impl DensePrior<'_> {
    /// Harita uzunluklarını görüntü boyutuna karşı doğrular.
    pub(crate) fn validate(&self, width: u32, height: u32) -> Result<(), FitError> {
        if self.width != width || self.height != height {
            return Err(FitError::Incompatible {
                reason: format!(
                    "yoğun öncül boyutu {}x{}, görüntü {}x{}",
                    self.width, self.height, width, height
                ),
            });
        }
        let expected = width as usize * height as usize;
        if self.uv.len() != expected {
            return Err(FitError::LengthMismatch {
                name: "yoğun uv haritası",
                expected,
                got: self.uv.len(),
            });
        }
        if let Some(normal) = self.normal
            && normal.len() != expected
        {
            return Err(FitError::LengthMismatch {
                name: "yoğun normal haritası",
                expected,
                got: normal.len(),
            });
        }
        if let Some(confidence) = self.confidence
            && confidence.len() != expected
        {
            return Err(FitError::LengthMismatch {
                name: "yoğun güven haritası",
                expected,
                got: confidence.len(),
            });
        }
        Ok(())
    }
}

/// Bölünmüş mesh'in UV üçgenleri üzerinde düzenli ızgara dizini.
#[derive(Debug, Clone)]
pub struct UvAtlas {
    triangles: Vec<[[f64; 2]; 3]>,
    corners: Vec<[u32; 3]>,
    grid: usize,
    cells: Vec<Vec<u32>>,
}

/// UV üçgeni içi kabulünde barycentric toleransı.
const BARY_EPS: f64 = 1e-9;

impl UvAtlas {
    /// UV'li bölünmüş mesh'ten dizin kurar. Üçgen köşeleri `source_vertex` ile
    /// şablon köşe indekslerine çevrilir (yüz sırası şablonla aynıdır).
    pub fn new(split: &SeamSplit) -> Result<Self, FitError> {
        let uvs = split
            .mesh
            .uvs
            .as_ref()
            .ok_or_else(|| FitError::Incompatible {
                reason: "bölünmüş mesh'te uv yok".to_owned(),
            })?;
        let mut triangles = Vec::with_capacity(split.mesh.faces.len());
        let mut corners = Vec::with_capacity(split.mesh.faces.len());
        for face in &split.mesh.faces {
            triangles.push(face.map(|index| uvs[index as usize]));
            corners.push(face.map(|index| split.source_vertex[index as usize]));
        }
        let grid = ((triangles.len() as f64).sqrt().ceil() as usize).clamp(1, 512);
        let mut cells = vec![Vec::new(); grid * grid];
        let cell_of = |value: f64| ((value * grid as f64).floor().max(0.0) as usize).min(grid - 1);
        for (index, triangle) in triangles.iter().enumerate() {
            let low = |axis: usize| {
                triangle
                    .iter()
                    .map(|p| p[axis])
                    .fold(f64::INFINITY, f64::min)
            };
            let high = |axis: usize| {
                triangle
                    .iter()
                    .map(|p| p[axis])
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            if !(low(0).is_finite() && high(0).is_finite() && low(1).is_finite()) {
                continue;
            }
            for cy in cell_of(low(1) - BARY_EPS)..=cell_of(high(1) + BARY_EPS) {
                for cx in cell_of(low(0) - BARY_EPS)..=cell_of(high(0) + BARY_EPS) {
                    cells[cy * grid + cx].push(index as u32);
                }
            }
        }
        Ok(Self {
            triangles,
            corners,
            grid,
            cells,
        })
    }

    /// UV üçgeni sayısı.
    pub fn face_count(&self) -> usize {
        self.triangles.len()
    }

    /// `uv`'yi içeren şablon üçgeni (köşe indeksleri) ve barycentric
    /// koordinatı. Birden çok üçgen kapsıyorsa en içte olan seçilir; kapsayan
    /// yoksa `None`.
    pub fn locate(&self, uv: [f64; 2]) -> Option<([u32; 3], [f64; 3])> {
        self.locate_face(uv)
            .map(|(face, bary)| (self.corners[face], bary))
    }

    /// `uv`'yi içeren tüm şablon üçgenleri (köşe indeksleri) ve barycentric
    /// koordinatları; en içte olan önce gelir.
    ///
    /// Silindirik UV atlası gerçek bir kafada bire bir değildir: aynı UV
    /// noktası (ör. burun ucu ile arkasındaki yüzey) birden çok üçgene düşer.
    /// Yoğun öncülde doğru yüzeyi seçmek için bu adayların tümü gerekir.
    pub fn locate_candidates(&self, uv: [f64; 2]) -> Vec<([u32; 3], [f64; 3])> {
        if !uv[0].is_finite() || !uv[1].is_finite() {
            return Vec::new();
        }
        if uv[0] < -BARY_EPS
            || uv[0] > 1.0 + BARY_EPS
            || uv[1] < -BARY_EPS
            || uv[1] > 1.0 + BARY_EPS
        {
            return Vec::new();
        }
        let cell =
            |value: f64| ((value * self.grid as f64).floor().max(0.0) as usize).min(self.grid - 1);
        let mut found: Vec<(usize, [f64; 3], f64)> = Vec::new();
        for &face in &self.cells[cell(uv[1]) * self.grid + cell(uv[0])] {
            let t = &self.triangles[face as usize];
            let denominator = (t[1][1] - t[2][1]) * (t[0][0] - t[2][0])
                + (t[2][0] - t[1][0]) * (t[0][1] - t[2][1]);
            if denominator.abs() < 1e-18 {
                continue;
            }
            let l0 = ((t[1][1] - t[2][1]) * (uv[0] - t[2][0])
                + (t[2][0] - t[1][0]) * (uv[1] - t[2][1]))
                / denominator;
            let l1 = ((t[2][1] - t[0][1]) * (uv[0] - t[2][0])
                + (t[0][0] - t[2][0]) * (uv[1] - t[2][1]))
                / denominator;
            let l2 = 1.0 - l0 - l1;
            let inside = l0.min(l1).min(l2);
            if inside >= -BARY_EPS {
                found.push((face as usize, [l0, l1, l2], inside));
            }
        }
        found.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut out: Vec<([u32; 3], [f64; 3])> = Vec::with_capacity(found.len());
        for (face, bary, _) in found {
            let corners = self.corners[face];
            if out.iter().any(|(existing, _)| *existing == corners) {
                continue;
            }
            out.push((corners, bary));
        }
        out
    }

    /// [`Self::locate`] gibi, ama yüz indeksini döndürür.
    pub fn locate_face(&self, uv: [f64; 2]) -> Option<(usize, [f64; 3])> {
        if !uv[0].is_finite() || !uv[1].is_finite() {
            return None;
        }
        if uv[0] < -BARY_EPS
            || uv[0] > 1.0 + BARY_EPS
            || uv[1] < -BARY_EPS
            || uv[1] > 1.0 + BARY_EPS
        {
            return None;
        }
        let cell =
            |value: f64| ((value * self.grid as f64).floor().max(0.0) as usize).min(self.grid - 1);
        let mut best: Option<(usize, [f64; 3], f64)> = None;
        for &face in &self.cells[cell(uv[1]) * self.grid + cell(uv[0])] {
            let t = &self.triangles[face as usize];
            let denominator = (t[1][1] - t[2][1]) * (t[0][0] - t[2][0])
                + (t[2][0] - t[1][0]) * (t[0][1] - t[2][1]);
            if denominator.abs() < 1e-18 {
                continue;
            }
            let l0 = ((t[1][1] - t[2][1]) * (uv[0] - t[2][0])
                + (t[2][0] - t[1][0]) * (uv[1] - t[2][1]))
                / denominator;
            let l1 = ((t[2][1] - t[0][1]) * (uv[0] - t[2][0])
                + (t[0][0] - t[2][0]) * (uv[1] - t[2][1]))
                / denominator;
            let l2 = 1.0 - l0 - l1;
            let inside = l0.min(l1).min(l2);
            if inside >= -BARY_EPS && best.as_ref().is_none_or(|(_, _, score)| inside > *score) {
                best = Some((face as usize, [l0, l1, l2], inside));
            }
        }
        best.map(|(face, bary, _)| (face, bary))
    }
}

/// Normal terimi için örneğin üçgen içindeki en küçük barycentric payı.
///
/// Gürültülü UV, üçgen kenarına yakın örnekleri komşu üçgene atar; komşunun düz
/// normali farklı olduğundan bu örnekler normal teriminden dışlanır (UV terimi
/// kullanılmaya devam eder).
const NORMAL_BARY_MARGIN: f64 = 0.15;

/// Normal terimi için izin verilen en çok aday sayısı.
///
/// Silindirik UV'de çok katlı bölgelerde (kutup, kulak arkası) aday seçimi
/// güvenilmez ve düz normal yanlış yüzü hedefleyebilir; bu örnekler yalnız UV
/// terimini besler.
const MAX_NORMAL_CANDIDATES: usize = 2;

/// Bir yoğun örnek: şablon üzerinde olası noktalar, hedef piksel ve isteğe
/// bağlı normal.
///
/// Silindirik UV atlası bire bir olmadığından aynı UV birden çok üçgene
/// düşebilir; hangisinin görünen yüzey olduğu fit sırasında mevcut tahminle
/// (yeniden izdüşüm + derinlik) seçilir.
#[derive(Debug, Clone)]
pub(crate) struct DenseCandidate {
    /// Şablon üçgen köşe indeksleri.
    pub corners: [usize; 3],
    /// Barycentric koordinatlar.
    pub bary: [f64; 3],
}

/// Bir yoğun örnek.
#[derive(Debug, Clone)]
pub(crate) struct DenseSample {
    /// Aynı UV'yi içeren şablon üçgenleri (en az bir tane).
    pub candidates: Vec<DenseCandidate>,
    /// Hedef piksel merkezi.
    pub target: [f64; 2],
    /// Güvenin karekökü.
    pub conf_sqrt: f64,
    /// Kamera uzayında hedef normal.
    pub normal: Option<[f64; 3]>,
}

/// Öncülden örnekleri kurar: `stride` ızgarasında, UV'si geçerli ve güveni
/// yeterli pikseller; her biri atlasta en az bir üçgene konumlanabilmelidir.
pub(crate) fn build_samples(
    prior: &DensePrior,
    cfg: &DenseConfig,
    atlas: &UvAtlas,
) -> Vec<DenseSample> {
    let stride = cfg.stride as usize;
    let offset = stride / 2;
    let width = prior.width as usize;
    let height = prior.height as usize;
    let mut samples = Vec::new();
    let mut y = offset;
    while y < height {
        let mut x = offset;
        while x < width {
            let (px, py) = (x, y);
            let index = py * width + px;
            x += stride;
            let uv = prior.uv[index];
            if !uv[0].is_finite() || !uv[1].is_finite() {
                continue;
            }
            let confidence = prior.confidence.map_or(1.0, |values| values[index]);
            if !confidence.is_finite() || confidence <= 0.0 || confidence < cfg.min_confidence {
                continue;
            }
            let located = atlas.locate_candidates([f64::from(uv[0]), f64::from(uv[1])]);
            if located.is_empty() {
                continue;
            }
            let candidates: Vec<DenseCandidate> = located
                .into_iter()
                .map(|(corners, bary)| DenseCandidate {
                    corners: corners.map(|c| c as usize),
                    bary,
                })
                .collect();
            let normal = prior
                .normal
                .map(|values| values[index].map(f64::from))
                .filter(|n| {
                    cfg.normal_weight > 0.0
                        && candidates.len() <= MAX_NORMAL_CANDIDATES
                        && candidates[0].bary.iter().all(|&w| w >= NORMAL_BARY_MARGIN)
                        && n.iter().all(|v| v.is_finite())
                        && n.iter().map(|v| v * v).sum::<f64>() > 0.25
                })
                .map(|n| {
                    let norm = n.iter().map(|v| v * v).sum::<f64>().sqrt();
                    n.map(|v| v / norm)
                });
            samples.push(DenseSample {
                candidates,
                target: [px as f64 + 0.5, py as f64 + 0.5],
                conf_sqrt: f64::from(confidence.min(1.0)).sqrt(),
                normal,
            });
        }
        y += stride;
    }
    samples
}

/// Üçgen normali `n = normalize((b − a) × (c − a))` ve `∂n/∂{a, b, c}` (3×3).
///
/// `c = e1 × e2` için `dc = −[e2]× de1 + [e1]× de2`, `dn = (I − n nᵀ)/|c| · dc`.
/// Dejenere (sıfır alanlı) üçgende `None`.
pub(crate) fn face_normal(
    a: &Vector3<f64>,
    b: &Vector3<f64>,
    c: &Vector3<f64>,
) -> Option<(Vector3<f64>, [Matrix3<f64>; 3])> {
    let e1 = b - a;
    let e2 = c - a;
    let cross = e1.cross(&e2);
    let length = cross.norm();
    if !length.is_finite() || length < 1e-18 {
        return None;
    }
    let n = cross / length;
    let projector = (Matrix3::identity() - n * n.transpose()) / length;
    let d_b = projector * (-skew(&e2));
    let d_c = projector * skew(&e1);
    let d_a = -(d_b + d_c);
    Some((n, [d_a, d_b, d_c]))
}
