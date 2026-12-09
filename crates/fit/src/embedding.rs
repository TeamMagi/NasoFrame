//! Landmark gömme: yüz indeksleri + barycentric koordinatlar.
//!
//! Her landmark bir üçgen yüz ve o yüzün köşelerine göre barycentric
//! koordinatlarla tanımlanır. Bu, FLAME tarzı modellerdeki `lmk_faces_idx` /
//! `lmk_bary_coords` düzeninin aynısıdır.

use naso_facemodel::FaceModel;

use crate::error::FitError;
use crate::rng::SplitMix64;

/// Rastgele landmark yüzlerinin en az sahip olacağı normal `z` bileşeni
/// (kameraya yakın bakış; kenar yüzler görünürlükte kararsızdır).
const FRONT_NORMAL_MIN: f64 = 0.4;

/// Landmark'ların modele gömülmesi.
///
/// `corners[l]`, `faces[l]` üçgeninin köşe indeksleridir; `bary[l]` bu köşelere
/// karşılık gelen barycentric ağırlıklardır (toplamı 1). Üç alan da aynı
/// uzunlukta olmalıdır.
#[derive(Debug, Clone, PartialEq)]
pub struct LandmarkEmbedding {
    /// Her landmark'ın yüz indeksi `[L]`.
    pub faces: Vec<u32>,
    /// Her landmark üçgeninin köşe indeksleri `[L,3]`.
    pub corners: Vec<[u32; 3]>,
    /// Her landmark'ın barycentric koordinatları `[L,3]`.
    pub bary: Vec<[f64; 3]>,
}

impl LandmarkEmbedding {
    /// Parçalardan gömme kurar ve tutarlılığı doğrular.
    ///
    /// Uzunluklar eşit, barycentric koordinatlar sonlu ve toplamı 1 olmalıdır.
    pub fn new(
        faces: Vec<u32>,
        corners: Vec<[u32; 3]>,
        bary: Vec<[f64; 3]>,
    ) -> Result<Self, FitError> {
        if faces.len() != corners.len() || faces.len() != bary.len() {
            return Err(FitError::LengthMismatch {
                name: "landmark gömme",
                expected: faces.len(),
                got: corners.len().min(bary.len()),
            });
        }
        for (landmark, coords) in bary.iter().enumerate() {
            if !coords.iter().all(|value| value.is_finite()) {
                return Err(FitError::NonFinite {
                    name: "barycentric koordinat",
                });
            }
            let sum: f64 = coords.iter().sum();
            if (sum - 1.0).abs() > 1e-4 {
                return Err(FitError::Incompatible {
                    reason: format!("landmark {landmark} barycentric toplamı {sum} (1 olmalı)"),
                });
            }
        }
        Ok(Self {
            faces,
            corners,
            bary,
        })
    }

    /// Modelin kendi landmark gömümünden (varsa) kopya üretir.
    ///
    /// Modelde `lmk_faces_idx` / `lmk_bary_coords` yoksa veya indeksler
    /// tutarsızsa `None`.
    pub fn from_model(model: &FaceModel) -> Option<Self> {
        let faces = model.landmark_faces()?.to_vec();
        let bary = model.landmark_bary_coords()?.to_vec();
        let corners = faces
            .iter()
            .map(|&face| model.faces().get(face as usize).copied())
            .collect::<Option<Vec<[u32; 3]>>>()?;
        Self::new(faces, corners, bary).ok()
    }

    /// Ön yarıya (kameraya bakan, `+z`) dağılmış rastgele landmark üretir.
    ///
    /// Yüzler, şablon ağırlık merkezi `z > 0` ve normali `+z`'ye yeterince dönük
    /// olanlardan düzgün seçilir;
    /// barycentric koordinatlar üçgen içinde düzgündür. Aynı `seed` aynı gömmeyi
    /// verir. `count == 0` boş gömme döndürür.
    pub fn random(model: &FaceModel, count: usize, seed: u64) -> Self {
        let mut rng = SplitMix64::new(seed);
        let template = model.template();
        let faces = model.faces();
        let front: Vec<u32> = faces
            .iter()
            .enumerate()
            .filter(|(_, triangle)| {
                let [p0, p1, p2] = triangle.map(|vertex| template[vertex as usize]);
                let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
                let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
                let normal = [
                    e1[1] * e2[2] - e1[2] * e2[1],
                    e1[2] * e2[0] - e1[0] * e2[2],
                    e1[0] * e2[1] - e1[1] * e2[0],
                ];
                let length =
                    (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
                let centroid_z = (p0[2] + p1[2] + p2[2]) / 3.0;
                // Sarım yönünden bağımsız olsun diye normal dışa doğru çevrilir
                // (şablon başlangıç noktasına göre yıldız biçimli kabul edilir).
                let centroid = [
                    (p0[0] + p1[0] + p2[0]) / 3.0,
                    (p0[1] + p1[1] + p2[1]) / 3.0,
                    centroid_z,
                ];
                let outward =
                    normal[0] * centroid[0] + normal[1] * centroid[1] + normal[2] * centroid[2];
                let sign = if outward < 0.0 { -1.0 } else { 1.0 };
                centroid_z > 0.0 && length > 0.0 && sign * normal[2] / length > FRONT_NORMAL_MIN
            })
            .map(|(index, _)| index as u32)
            .collect();
        let pool = if front.is_empty() {
            (0..faces.len() as u32).collect()
        } else {
            front
        };

        let mut embedding_faces = Vec::with_capacity(count);
        let mut corners = Vec::with_capacity(count);
        let mut bary = Vec::with_capacity(count);
        for _ in 0..count {
            let face = pool[(rng.uniform() * pool.len() as f64) as usize % pool.len()];
            let triangle = faces[face as usize];
            let (u, v) = (rng.uniform(), rng.uniform());
            let (u, v) = if u + v > 1.0 {
                (1.0 - u, 1.0 - v)
            } else {
                (u, v)
            };
            embedding_faces.push(face);
            corners.push(triangle);
            bary.push([1.0 - u - v, u, v]);
        }

        Self {
            faces: embedding_faces,
            corners,
            bary,
        }
    }

    /// Landmark sayısı `L`.
    pub fn len(&self) -> usize {
        self.faces.len()
    }

    /// Gömme boş mu.
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// Verilen köşe konumlarından landmark noktalarını hesaplar.
    ///
    /// `vertices`, gömmeyi üreten modelin köşeleri olmalıdır. Köşe indeksleri
    /// dizinin dışına çıkarsa panikler; modelle üretilmiş gömmede bu olmaz.
    pub fn positions(&self, vertices: &[[f64; 3]]) -> Vec<[f64; 3]> {
        self.corners
            .iter()
            .zip(&self.bary)
            .map(|(corner, weight)| {
                let mut point = [0.0_f64; 3];
                for (k, &vertex) in corner.iter().enumerate() {
                    let position = vertices[vertex as usize];
                    for axis in 0..3 {
                        point[axis] += weight[k] * position[axis];
                    }
                }
                point
            })
            .collect()
    }
}
