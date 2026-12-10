//! Render çıktıları, seçenekleri ve köşe görünürlüğü.

use naso_mesh::TriMesh;

use crate::camera::Camera;

/// Render seçenekleri.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// Arka yüzleri ele (kapalı mesh'lerde görünür sonucu değiştirmez).
    pub cull_backfaces: bool,
    /// Kamera uzayı normal haritasını üret.
    pub want_normals: bool,
    /// Doku koordinatı haritasını üret (mesh'te `uvs` varsa).
    pub want_uv: bool,
    /// Rasterizasyonun yakın düzlem derinliği (metre).
    pub near: f64,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            cull_backfaces: false,
            want_normals: true,
            want_uv: true,
            near: 1e-3,
        }
    }
}

/// Tek bir render'ın piksel haritaları.
///
/// Tüm vektörler satır öncelikli `y * width + x` sırasındadır ve uzunlukları
/// `width * height`'tir.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOutput {
    /// Görüntü genişliği (piksel).
    pub width: u32,
    /// Görüntü yüksekliği (piksel).
    pub height: u32,
    /// Kamera `z` derinliği (metre); boş piksel `f32::INFINITY`.
    pub depth: Vec<f32>,
    /// Görünür yüz indeksi; boş piksel `u32::MAX`.
    pub face_id: Vec<u32>,
    /// Görünür yüzün köşe sırasına göre perspektif-doğru barycentric;
    /// boş piksel `[0, 0, 0]`.
    pub barycentric: Vec<[f32; 3]>,
    /// `1` = mesh var, `0` = yok.
    pub silhouette: Vec<u8>,
    /// Köşe normallerinden enterpolasyonlu, normalize, kamera koordinatlı
    /// normal; boş piksel `[0, 0, 0]`. İstenmezse `None`.
    pub normal: Option<Vec<[f32; 3]>>,
    /// Perspektif-doğru enterpolasyonlu doku koordinatı; boş piksel
    /// `[0, 0]`. Mesh'te `uvs` yoksa veya istenmezse `None`.
    pub uv: Option<Vec<[f32; 2]>>,
}

impl RenderOutput {
    /// `(x, y)` pikselinin haritalardaki indeksi (`y * width + x`).
    ///
    /// `x < width` ve `y < height` olmalıdır.
    pub fn index(&self, x: u32, y: u32) -> usize {
        y as usize * self.width as usize + x as usize
    }

    /// Her köşe için görünürlük bayrağı.
    ///
    /// Bir köşe, görüntü sınırları içine düşüyor ve kamera derinliği düştüğü
    /// pikselin derinliğinden en fazla `depth_eps` uzaktaysa görünür sayılır.
    pub fn visible_vertices(&self, mesh: &TriMesh, cam: &Camera, depth_eps: f32) -> Vec<bool> {
        mesh.positions
            .iter()
            .map(|&p| {
                let Some((pixel, depth)) = cam.project(p) else {
                    return false;
                };
                let x = pixel[0].floor();
                let y = pixel[1].floor();
                if !(x >= 0.0 && y >= 0.0 && x < self.width as f64 && y < self.height as f64) {
                    return false;
                }
                let buffer_depth = self.depth[self.index(x as u32, y as u32)];
                buffer_depth.is_finite() && (depth as f32 - buffer_depth).abs() <= depth_eps
            })
            .collect()
    }
}
