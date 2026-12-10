//! Silüet maskesi için Öklid uzaklık dönüşümü ve bilineer örnekleme.
//!
//! Uzaklık dönüşümü (DT) maskenin **sınır piksellerine** olan Öklid uzaklığıdır
//! (Felzenszwalb–Huttenlocher, iki geçişli 1B alt zarf). Sınır pikseli, 4-komşusu
//! kendisinden farklı değere sahip piksel olarak tanımlanır: maskenin hem iç
//! hem dış tarafındaki bitişik piksel sıraları sınırdır. Böylece gerçek kenar
//! (iki piksel merkezinin ortası) DT'nin sıfır olduğu bantta kalır ve ölçüm
//! yanlılığı oluşmaz. DT işaretsizdir: iç/dış ayrımı yoktur; kontur köşelerini
//! sınıra çekmek için v2'de yeterlidir.

/// Sonsuz uzaklık yerine kullanılan büyük karesel değer.
const BIG: f64 = 1e20;

/// Bir satır/sütun için kareli Öklid alt zarfı (Felzenszwalb–Huttenlocher).
fn edt_1d(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    let mut k = 0;
    v[0] = 0;
    z[0] = -1e30;
    z[1] = 1e30;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64))
                / (2.0 * q as f64 - 2.0 * p as f64);
            if s <= z[k] {
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = 1e30;
                break;
            }
        }
    }
    k = 0;
    for (q, out) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let diff = q as f64 - v[k] as f64;
        *out = diff * diff + f[v[k]];
    }
}

/// Maskenin sınır pikselleri için tam Öklid uzaklık dönüşümü (piksel).
///
/// `mask` satır öncelikli `width·height` uzunluğundadır; sıfırdan farklı değer
/// "içeride" sayılır. Sınır pikseli, 4-komşularından en az biri farklı değerde
/// olan pikseldir (iç ve dış taraf). Sonuç her piksel için en yakın sınır
/// pikselinin Öklid uzaklığıdır (sınır pikselinde 0). Maske tamamen boş veya
/// tamamen dolu ise sınır yoktur ve tüm değerler `f32::INFINITY` olur.
///
/// # Panics
///
/// `mask.len() != width·height` ise.
pub fn distance_transform(mask: &[u8], width: u32, height: u32) -> Vec<f32> {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(mask.len(), w * h, "maske boyutu width·height olmalı");
    if w == 0 || h == 0 {
        return Vec::new();
    }

    let inside = |x: usize, y: usize| mask[y * w + x] != 0;
    let mut grid = vec![BIG; w * h];
    let mut any_boundary = false;
    for y in 0..h {
        for x in 0..w {
            let value = inside(x, y);
            let differs = (x > 0 && inside(x - 1, y) != value)
                || (x + 1 < w && inside(x + 1, y) != value)
                || (y > 0 && inside(x, y - 1) != value)
                || (y + 1 < h && inside(x, y + 1) != value);
            if differs {
                grid[y * w + x] = 0.0;
                any_boundary = true;
            }
        }
    }
    if !any_boundary {
        return vec![f32::INFINITY; w * h];
    }

    let longest = w.max(h);
    let mut f = vec![0.0; longest];
    let mut d = vec![0.0; longest];
    let mut v = vec![0usize; longest];
    let mut z = vec![0.0; longest + 1];

    for y in 0..h {
        f[..w].copy_from_slice(&grid[y * w..(y + 1) * w]);
        edt_1d(&f[..w], &mut d[..w], &mut v[..w], &mut z[..=w]);
        grid[y * w..(y + 1) * w].copy_from_slice(&d[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        edt_1d(&f[..h], &mut d[..h], &mut v[..h], &mut z[..=h]);
        for y in 0..h {
            grid[y * w + x] = d[y];
        }
    }

    grid.into_iter()
        .map(|squared| {
            if squared < 1e15 {
                squared.sqrt() as f32
            } else {
                f32::INFINITY
            }
        })
        .collect()
}

/// Kareli Öklid uzaklık dönüşümü (yerinde): `grid` 0 (kaynak) veya `BIG` içerir.
fn edt_2d(grid: &mut [f64], w: usize, h: usize) {
    let longest = w.max(h);
    let mut f = vec![0.0; longest];
    let mut d = vec![0.0; longest];
    let mut v = vec![0usize; longest];
    let mut z = vec![0.0; longest + 1];
    for y in 0..h {
        f[..w].copy_from_slice(&grid[y * w..(y + 1) * w]);
        edt_1d(&f[..w], &mut d[..w], &mut v[..w], &mut z[..=w]);
        grid[y * w..(y + 1) * w].copy_from_slice(&d[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        edt_1d(&f[..h], &mut d[..h], &mut v[..h], &mut z[..=h]);
        for y in 0..h {
            grid[y * w + x] = d[y];
        }
    }
}

/// İşaretli uzaklık dönüşümü (alt-piksel, piksel birimi).
///
/// Sınır, **piksel kenarları arasındaki** çizgi kabul edilir: iç piksel için
/// `−(en yakın dış piksel merkezine uzaklık − 0,5)`, dış piksel için
/// `+(en yakın iç piksel merkezine uzaklık − 0,5)`. Maske kenarı iki piksel
/// merkezinin ortasında 0'dır ve alan kenarda sürekli/türevlenebilirdir.
/// Maske tamamen boş veya tamamen dolu ise tüm değerler `f32::INFINITY` olur.
///
/// # Panics
///
/// `mask.len() != width·height` ise.
pub fn signed_distance_transform(mask: &[u8], width: u32, height: u32) -> Vec<f32> {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(mask.len(), w * h, "maske boyutu width·height olmalı");
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let any_in = mask.iter().any(|&m| m != 0);
    let any_out = mask.contains(&0);
    if !(any_in && any_out) {
        return vec![f32::INFINITY; w * h];
    }
    // Dışa uzaklık: kaynak = dış pikseller (iç pikseller için).
    let mut to_outside: Vec<f64> = mask
        .iter()
        .map(|&m| if m == 0 { 0.0 } else { BIG })
        .collect();
    edt_2d(&mut to_outside, w, h);
    let mut to_inside: Vec<f64> = mask
        .iter()
        .map(|&m| if m != 0 { 0.0 } else { BIG })
        .collect();
    edt_2d(&mut to_inside, w, h);
    mask.iter()
        .zip(to_outside.iter().zip(&to_inside))
        .map(|(&m, (&out, &inn))| {
            if m != 0 {
                (-(out.sqrt() - 0.5)) as f32
            } else {
                (inn.sqrt() - 0.5) as f32
            }
        })
        .collect()
}

/// DT ve merkezi farkla hesaplanmış gradyan alanı; bilineer örnekleme yapar.
#[derive(Debug, Clone)]
pub(crate) struct DistanceField {
    width: usize,
    height: usize,
    dt: Vec<f32>,
    grad_x: Vec<f32>,
    grad_y: Vec<f32>,
}

impl DistanceField {
    /// Maskeden DT ve gradyan alanı kurar.
    pub(crate) fn new(mask: &[u8], width: u32, height: u32) -> Self {
        Self::from_dt(
            distance_transform(mask, width, height),
            width as usize,
            height as usize,
        )
    }

    /// Maskeden işaretli DT ([`signed_distance_transform`]) alanı kurar.
    pub(crate) fn new_signed(mask: &[u8], width: u32, height: u32) -> Self {
        Self::from_dt(
            signed_distance_transform(mask, width, height),
            width as usize,
            height as usize,
        )
    }

    fn from_dt(dt: Vec<f32>, w: usize, h: usize) -> Self {
        let mut grad_x = vec![0.0_f32; w * h];
        let mut grad_y = vec![0.0_f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let at = |xx: usize, yy: usize| dt[yy * w + xx];
                let gx = if w == 1 {
                    0.0
                } else if x == 0 {
                    at(1, y) - at(0, y)
                } else if x == w - 1 {
                    at(x, y) - at(x - 1, y)
                } else {
                    0.5 * (at(x + 1, y) - at(x - 1, y))
                };
                let gy = if h == 1 {
                    0.0
                } else if y == 0 {
                    at(x, 1) - at(x, 0)
                } else if y == h - 1 {
                    at(x, y) - at(x, y - 1)
                } else {
                    0.5 * (at(x, y + 1) - at(x, y - 1))
                };
                grad_x[y * w + x] = if gx.is_finite() { gx } else { 0.0 };
                grad_y[y * w + x] = if gy.is_finite() { gy } else { 0.0 };
            }
        }
        Self {
            width: w,
            height: h,
            dt,
            grad_x,
            grad_y,
        }
    }

    /// Piksel koordinatında `(u, v)` (piksel merkezi `+0,5`) DT değeri ve
    /// gradyanı. Görüntü dışında veya sınır yoksa `None`.
    pub(crate) fn sample(&self, u: f64, v: f64) -> Option<(f64, [f64; 2])> {
        let x = u - 0.5;
        let y = v - 0.5;
        if !(x >= 0.0 && y >= 0.0 && x <= (self.width - 1) as f64 && y <= (self.height - 1) as f64)
        {
            return None;
        }
        let x0 = (x.floor() as usize).min(self.width - 1);
        let y0 = (y.floor() as usize).min(self.height - 1);
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = x - x0 as f64;
        let fy = y - y0 as f64;
        let weights = [
            (x0, y0, (1.0 - fx) * (1.0 - fy)),
            (x1, y0, fx * (1.0 - fy)),
            (x0, y1, (1.0 - fx) * fy),
            (x1, y1, fx * fy),
        ];
        let mut value = 0.0;
        let mut gradient = [0.0; 2];
        for (xx, yy, weight) in weights {
            let index = yy * self.width + xx;
            let sample = self.dt[index];
            if !sample.is_finite() {
                return None;
            }
            value += weight * sample as f64;
            gradient[0] += weight * self.grad_x[index] as f64;
            gradient[1] += weight * self.grad_y[index] as f64;
        }
        Some((value, gradient))
    }
}
