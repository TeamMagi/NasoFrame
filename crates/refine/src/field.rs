//! Silüet maskesinin uzaklık alanı: bilineer örnekleme ve analitik gradyan.

use naso_fit::distance_transform;
use naso_render::Camera;

/// Hedef maskenin uzaklık dönüşümü (DT) ve maskenin kendisi.
///
/// Örnekleme bilineerdir ve gradyan, bilineer enterpolantın **analitik**
/// türevidir (ızgara farkı değil); böylece hücre içinde Jacobian tam olur.
#[derive(Debug, Clone)]
pub struct DistanceField {
    width: usize,
    height: usize,
    dt: Vec<f32>,
    mask: Vec<u8>,
}

impl DistanceField {
    /// Maskeden alan kurar; maskede sınır yoksa `None`.
    ///
    /// # Panics
    ///
    /// `mask.len() != width·height` ise.
    pub fn new(mask: &[u8], width: u32, height: u32) -> Option<Self> {
        let dt = distance_transform(mask, width, height);
        if dt.is_empty() || dt.iter().any(|v| !v.is_finite()) {
            return None;
        }
        Some(Self {
            width: width as usize,
            height: height as usize,
            dt,
            mask: mask.to_vec(),
        })
    }

    /// Piksel koordinatında `(u, v)` DT değeri ve `(∂/∂u, ∂/∂v)` gradyanı.
    ///
    /// Piksel merkezi `(i + 0,5, j + 0,5)`'tir. Görüntü dışında `None`.
    pub fn sample(&self, u: f64, v: f64) -> Option<(f64, [f64; 2])> {
        let x = u - 0.5;
        let y = v - 0.5;
        if !(x >= 0.0 && y >= 0.0 && x <= (self.width - 1) as f64 && y <= (self.height - 1) as f64)
        {
            return None;
        }
        let x0 = (x.floor() as usize).min(self.width.saturating_sub(2));
        let y0 = (y.floor() as usize).min(self.height.saturating_sub(2));
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = x - x0 as f64;
        let fy = y - y0 as f64;
        let at = |xx: usize, yy: usize| self.dt[yy * self.width + xx] as f64;
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let value =
            (1.0 - fx) * (1.0 - fy) * a + fx * (1.0 - fy) * b + (1.0 - fx) * fy * c + fx * fy * d;
        let gx = (1.0 - fy) * (b - a) + fy * (d - c);
        let gy = (1.0 - fx) * (c - a) + fx * (d - b);
        Some((value, [gx, gy]))
    }

    /// Piksel `(u, v)` hedef maskenin içinde mi (görüntü dışı: değil)?
    pub fn inside(&self, u: f64, v: f64) -> bool {
        if u < 0.0 || v < 0.0 {
            return false;
        }
        let (x, y) = (u.floor() as usize, v.floor() as usize);
        x < self.width && y < self.height && self.mask[y * self.width + x] != 0
    }
}

/// Tek köşenin silüet artığı ve `h`'ye türevi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VertexResidual {
    /// `DT(proj(X + h·n))` (piksel).
    pub value: f64,
    /// `∂value/∂h = ∇DT · ∂proj/∂p · R·n` (piksel/metre).
    pub derivative: f64,
    /// Projeksiyon hedef maskenin dışında mı?
    pub outside: bool,
}

/// `X + h·n` köşesinin hedef DT'ye göre artığını ve analitik türevini verir.
///
/// Köşe kameranın arkasında veya görüntü dışındaysa `None`.
pub fn vertex_residual(
    camera: &Camera,
    field: &DistanceField,
    position: [f64; 3],
    normal: [f64; 3],
    h: f64,
) -> Option<VertexResidual> {
    let p = [
        position[0] + h * normal[0],
        position[1] + h * normal[1],
        position[2] + h * normal[2],
    ];
    let c = camera.world_to_camera(p);
    let z = c[2];
    if !z.is_finite() || z <= naso_render::NEAR_EPS {
        return None;
    }
    let u = camera.fx * c[0] / z + camera.cx;
    let v = camera.fy * c[1] / z + camera.cy;
    let (value, grad) = field.sample(u, v)?;
    let r = &camera.rotation;
    let m = [
        r[0][0] * normal[0] + r[0][1] * normal[1] + r[0][2] * normal[2],
        r[1][0] * normal[0] + r[1][1] * normal[1] + r[1][2] * normal[2],
        r[2][0] * normal[0] + r[2][1] * normal[1] + r[2][2] * normal[2],
    ];
    let du = camera.fx * (m[0] / z - c[0] * m[2] / (z * z));
    let dv = camera.fy * (m[1] / z - c[1] * m[2] / (z * z));
    Some(VertexResidual {
        value,
        derivative: grad[0] * du + grad[1] * dv,
        outside: !field.inside(u, v),
    })
}
