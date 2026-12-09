//! Pinhole kamera modeli.

use crate::error::RenderError;

/// Kamera uzayında hâlâ geçerli sayılan en küçük derinlik (metre).
///
/// [`Camera::project`] bu değerin altındaki (veya arkasındaki) noktaları
/// görüntülenemez sayar. Rasterizasyonun kendi yakın düzlemi
/// [`RenderOptions::near`](crate::RenderOptions::near) ile ayrıca belirlenir.
pub const NEAR_EPS: f64 = 1e-9;

/// Pinhole kamera.
///
/// Kamera koordinatları OpenCV kuralını izler: `+x` sağ, `+y` aşağı, `+z`
/// ileri (sahneye doğru). Dünya → kamera dönüşümü `p_c = R · p_w + t`, piksel
/// izdüşümü `u = fx·x/z + cx`, `v = fy·y/z + cy` biçimindedir. Piksel `(i, j)`
/// merkezi `(i + 0.5, j + 0.5)` noktasıdır.
///
/// `rotation` satırları kamera eksenleridir: sırasıyla sağ, aşağı ve ileri.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera {
    /// Yatay odak uzaklığı (piksel). Pozitif olmalı.
    pub fx: f64,
    /// Dikey odak uzaklığı (piksel). Pozitif olmalı.
    pub fy: f64,
    /// Asal nokta yatay koordinatı (piksel).
    pub cx: f64,
    /// Asal nokta dikey koordinatı (piksel).
    pub cy: f64,
    /// Görüntü genişliği (piksel).
    pub width: u32,
    /// Görüntü yüksekliği (piksel).
    pub height: u32,
    /// Dünya → kamera rotasyonu; satırlar kamera eksenleri.
    pub rotation: [[f64; 3]; 3],
    /// Dünya → kamera ötelemesi `t`.
    pub translation: [f64; 3],
}

impl Camera {
    /// Dünya noktasını kamera koordinatına dönüştürür: `R · p + t`.
    pub fn world_to_camera(&self, p: [f64; 3]) -> [f64; 3] {
        let r = &self.rotation;
        let t = &self.translation;
        [
            r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2] + t[0],
            r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2] + t[1],
            r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2] + t[2],
        ]
    }

    /// Dünya noktasını piksele izdüşürür; `(piksel, derinlik z)` döner.
    ///
    /// Derinlik [`NEAR_EPS`] değerinin altındaysa (nokta kameranın arkasında
    /// veya kameranın kendisindeyse) `None` döner.
    pub fn project(&self, p_world: [f64; 3]) -> Option<([f64; 2], f64)> {
        let c = self.world_to_camera(p_world);
        let z = c[2];
        // Sonluluk denetimi NaN'ı da eler.
        if !z.is_finite() || z <= NEAR_EPS {
            return None;
        }
        Some((
            [self.fx * c[0] / z + self.cx, self.fy * c[1] / z + self.cy],
            z,
        ))
    }

    /// `eye` noktasından `target` noktasına bakan kamera kurar.
    ///
    /// `up` dünya uzayında verilir ve görüntüde yukarı yön olarak görünür
    /// (kamera `-y` ekseni dünya yukarısına denk gelir). Dikey görüş açısı
    /// `fov_y_rad` radyandır ve `(0, π)` aralığında olmalıdır; piksel kare
    /// varsayılır (`fx = fy`).
    ///
    /// `up` ile bakış yönü paralelse (tekil durum) dünya eksenlerinden biri
    /// yedek olarak seçilir; bu durumda görüntüdeki "yukarı" yönü `up` ile
    /// tanımlı değildir.
    pub fn look_at(
        eye: [f64; 3],
        target: [f64; 3],
        up: [f64; 3],
        fov_y_rad: f64,
        width: u32,
        height: u32,
    ) -> Camera {
        let forward = normalize_or(sub(target, eye), [0.0, 0.0, 1.0]);
        let mut right = cross(forward, up);
        if norm(right) < 1e-12 {
            let fallback_up = if forward[1].abs() < 0.9 {
                [0.0, 1.0, 0.0]
            } else {
                [0.0, 0.0, 1.0]
            };
            right = cross(forward, fallback_up);
        }
        let right = normalize_or(right, [1.0, 0.0, 0.0]);
        let down = normalize_or(cross(forward, right), [0.0, 1.0, 0.0]);

        let rotation = [right, down, forward];
        let translation = [-dot(right, eye), -dot(down, eye), -dot(forward, eye)];

        let focal = (height as f64 * 0.5) / (fov_y_rad * 0.5).tan();
        Camera {
            fx: focal,
            fy: focal,
            cx: width as f64 * 0.5,
            cy: height as f64 * 0.5,
            width,
            height,
            rotation,
            translation,
        }
    }

    /// Kamera merkezinin dünya koordinatı: `-Rᵀ · t`.
    pub fn camera_center(&self) -> [f64; 3] {
        let r = &self.rotation;
        let t = &self.translation;
        [
            -(r[0][0] * t[0] + r[1][0] * t[1] + r[2][0] * t[2]),
            -(r[0][1] * t[0] + r[1][1] * t[1] + r[2][1] * t[2]),
            -(r[0][2] * t[0] + r[1][2] * t[1] + r[2][2] * t[2]),
        ]
    }

    /// Kamerayı doğrular.
    ///
    /// Rotasyon matrisi dik ve determinantı `+1` olmalı, `fx`/`fy` sonlu ve
    /// pozitif, görüntü boyutu sıfırdan farklı, tüm alanlar sonlu olmalıdır.
    pub fn validate(&self) -> Result<(), RenderError> {
        if !self.fx.is_finite() || !self.fy.is_finite() || self.fx <= 0.0 || self.fy <= 0.0 {
            return Err(RenderError::InvalidFocal {
                fx: self.fx,
                fy: self.fy,
            });
        }
        if self.width == 0 || self.height == 0 {
            return Err(RenderError::InvalidSize {
                width: self.width,
                height: self.height,
            });
        }
        if !self.cx.is_finite()
            || !self.cy.is_finite()
            || !self.translation.iter().all(|v| v.is_finite())
            || !self.rotation.iter().flatten().all(|v| v.is_finite())
        {
            return Err(RenderError::NonFiniteCamera);
        }

        for i in 0..3 {
            for j in 0..3 {
                let expected = if i == j { 1.0 } else { 0.0 };
                if (dot(self.rotation[i], self.rotation[j]) - expected).abs() > 1e-9 {
                    return Err(RenderError::RotationNotOrthonormal);
                }
            }
        }

        let determinant = dot(self.rotation[0], cross(self.rotation[1], self.rotation[2]));
        if (determinant - 1.0).abs() > 1e-9 {
            return Err(RenderError::RotationDeterminant(determinant));
        }

        Ok(())
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn normalize_or(a: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let n = norm(a);
    if n.is_finite() && n > 1e-12 {
        [a[0] / n, a[1] / n, a[2] / n]
    } else {
        fallback
    }
}
