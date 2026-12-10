//! Curless–Levoy TSDF hacmi.

use naso_render::Camera;

use crate::error::RefineError;

/// Izgara noktası sayısı üst sınırı (bellek koruması).
pub const MAX_VOXELS: usize = 64_000_000;

/// Düzgün ızgaralı işaretli uzaklık hacmi.
///
/// Izgara noktası `(i, j, k)` dünya konumu `origin + (i, j, k)·voxel_size`.
/// Değer `(−1, 1)` aralığında kesik uzaklıktır; pozitif = boş alan (kameraya
/// bakan taraf), negatif = yüzeyin arkası.
#[derive(Debug, Clone)]
pub struct TsdfVolume {
    /// Izgara başlangıcı (metre).
    pub origin: [f64; 3],
    /// Izgara aralığı (metre).
    pub voxel_size: f64,
    /// Her eksendeki ızgara noktası sayısı.
    pub dims: [usize; 3],
    /// Kesme uzaklığı (metre).
    pub truncation: f64,
    pub(crate) tsdf: Vec<f32>,
    pub(crate) weight: Vec<f32>,
}

impl TsdfVolume {
    /// `min..max` kutusunu kaplayan hacim kurar.
    ///
    /// Izgara noktası sayısı [`MAX_VOXELS`] değerini aşarsa hata döner.
    pub fn new(
        min: [f64; 3],
        max: [f64; 3],
        voxel_size: f64,
        truncation: f64,
    ) -> Result<Self, RefineError> {
        if !(voxel_size.is_finite() && voxel_size > 0.0) {
            return Err(RefineError::InvalidConfig("voxel_size pozitif olmalı"));
        }
        if !(truncation.is_finite() && truncation > 0.0) {
            return Err(RefineError::InvalidConfig("truncation pozitif olmalı"));
        }
        let mut dims = [0usize; 3];
        let mut total = 1.0_f64;
        for a in 0..3 {
            let extent = max[a] - min[a];
            if !(extent.is_finite() && extent >= 0.0) || !min[a].is_finite() {
                return Err(RefineError::InvalidConfig("hacim sınırları geçersiz"));
            }
            let n = (extent / voxel_size).ceil() + 1.0;
            total *= n;
            if total > MAX_VOXELS as f64 {
                return Err(RefineError::InvalidConfig("voxel sayısı 64 milyonu aşıyor"));
            }
            dims[a] = n as usize;
        }
        let count = dims[0] * dims[1] * dims[2];
        Ok(Self {
            origin: min,
            voxel_size,
            dims,
            truncation,
            tsdf: vec![0.0; count],
            weight: vec![0.0; count],
        })
    }

    /// Hazır değerlerden hacim kurar (tüm ağırlıklar 1); analitik alan ve test için.
    ///
    /// `values` uzunluğu `dims` çarpımına eşit olmalı, sıra `i + nx·(j + ny·k)`.
    pub fn from_values(
        origin: [f64; 3],
        voxel_size: f64,
        dims: [usize; 3],
        truncation: f64,
        values: Vec<f32>,
    ) -> Result<Self, RefineError> {
        let count = dims[0] * dims[1] * dims[2];
        if values.len() != count || count > MAX_VOXELS {
            return Err(RefineError::InvalidConfig("değer sayısı/boyut uyuşmuyor"));
        }
        Ok(Self {
            origin,
            voxel_size,
            dims,
            truncation,
            tsdf: values,
            weight: vec![1.0; count],
        })
    }

    /// `(i, j, k)` doğrusal indeksi.
    pub(crate) fn index(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.dims[0] * (j + self.dims[1] * k)
    }

    /// Izgara noktasının dünya konumu.
    pub fn position(&self, i: usize, j: usize, k: usize) -> [f64; 3] {
        [
            self.origin[0] + i as f64 * self.voxel_size,
            self.origin[1] + j as f64 * self.voxel_size,
            self.origin[2] + k as f64 * self.voxel_size,
        ]
    }

    /// Kesik uzaklık değeri; ağırlığı 0 (hiç gözlenmemiş) veya aralık dışıysa `None`.
    pub fn tsdf_at(&self, i: usize, j: usize, k: usize) -> Option<f32> {
        if i >= self.dims[0] || j >= self.dims[1] || k >= self.dims[2] {
            return None;
        }
        let idx = self.index(i, j, k);
        (self.weight[idx] > 0.0).then(|| self.tsdf[idx])
    }

    /// Bir derinlik haritasını (z derinliği, metre; `INFINITY`/NaN/≤0 = yok)
    /// ağırlıklı ortalamayla birleştirir.
    ///
    /// Boyutu `width·height` ile uyuşmayan `depth`/`confidence` için hiçbir şey
    /// yapılmaz (boru hattı bunu önceden denetler). Birikmiş ağırlık `max_weight`
    /// ile sınırlanır. Piksel örnekleme en yakın komşudur.
    pub fn integrate(
        &mut self,
        camera: &Camera,
        depth: &[f32],
        confidence: Option<&[f32]>,
        max_weight: f32,
    ) {
        let (w, h) = (camera.width as usize, camera.height as usize);
        if depth.len() != w * h || confidence.is_some_and(|c| c.len() != w * h) {
            return;
        }
        let trunc = self.truncation;
        let [nx, ny, nz] = self.dims;
        for k in 0..nz {
            for j in 0..ny {
                for i in 0..nx {
                    let p = self.position(i, j, k);
                    let c = camera.world_to_camera(p);
                    let z = c[2];
                    if z.is_nan() || z <= 1e-6 {
                        continue;
                    }
                    let u = camera.fx * c[0] / z + camera.cx;
                    let v = camera.fy * c[1] / z + camera.cy;
                    if !(u >= 0.0 && v >= 0.0) {
                        continue;
                    }
                    let (px, py) = (u as usize, v as usize);
                    if px >= w || py >= h {
                        continue;
                    }
                    let pix = py * w + px;
                    let d = f64::from(depth[pix]);
                    if !(d.is_finite() && d > 0.0) {
                        continue;
                    }
                    let sdf = d - z;
                    if sdf < -trunc {
                        continue;
                    }
                    let value = (sdf / trunc).min(1.0) as f32;
                    let wi = confidence.map_or(1.0, |c| c[pix]);
                    if !(wi > 0.0 && wi.is_finite()) {
                        continue;
                    }
                    let idx = self.index(i, j, k);
                    let w_old = self.weight[idx];
                    let w_new = w_old + wi;
                    self.tsdf[idx] = (self.tsdf[idx] * w_old + value * wi) / w_new;
                    self.weight[idx] = w_new.min(max_weight.max(wi));
                }
            }
        }
    }
}
