//! Kalibre karelerden kare başı derinlik haritası: öncül ağa göre ofset
//! düzlemleriyle plane-sweep stereo (CPU), ZNCC maliyeti, güven ve geometrik
//! tutarlılık süzgeci (ADR 0004, Karar 2A).
//!
//! Tasarım: tahminci [`DepthEstimator`] trait'i arkasındadır; [`CpuPlaneSweep`]
//! ilk uygulamadır, wgpu yolu aynı trait'i uygulayabilir.
//!
//! Her referans piksel için öncül ağdan gelen `z_prior(p)` etrafında
//! `z = z_prior + δ_k` (δ ∈ [−band, band]) adaylarının her biri komşu karelere
//! izdüşürülür; referans penceresi (aday derinlikte fronto-paralel varsayılır)
//! komşuda bilineer örneklenip ZNCC ile karşılaştırılır. Komşular arası en iyi
//! yarının ortalaması maliyet olur; parabol uydurmayla alt-adım derinlik elde
//! edilir.

use naso_mesh::TriMesh;
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

use crate::error::RefineError;

/// Bir kare: kamera (model çerçevesinde) ve gri görüntü.
#[derive(Debug, Clone)]
pub struct StereoFrame<'a> {
    /// Model çerçevesinde kamera.
    pub camera: Camera,
    /// Gri görüntü, `0..1`, `width·height`, satır öncelikli.
    pub image: &'a [f32],
}

/// Plane-sweep ayarları.
#[derive(Debug, Clone)]
pub struct StereoConfig {
    /// Öncül etrafındaki yarı aralık (metre); varsayılan 15 mm.
    pub band_m: f64,
    /// Ofset düzlemleri arası adım (metre); varsayılan 0.5 mm.
    pub step_m: f64,
    /// ZNCC penceresi kenarı (tek sayı, ≥ 3); varsayılan 7.
    pub window: u32,
    /// Referans başına en çok komşu kare sayısı; varsayılan 4.
    pub neighbors: usize,
    /// Referans pencere varyansı bunun altındaysa derinlik yok; varsayılan 5e-4.
    pub min_texture_var: f32,
    /// Güven bunun altındaysa derinlik yok; varsayılan 0.4.
    pub min_confidence: f32,
    /// Geometrik tutarlılık için en az tutarlı komşu sayısı; varsayılan 2.
    ///
    /// Referansın komşu sayısı bundan azsa komşu sayısı kullanılır.
    pub min_consistent: usize,
    /// İleri-geri yeniden izdüşüm hatası eşiği (piksel); varsayılan 1.
    pub consistency_px: f64,
    /// Göreli derinlik farkı eşiği; varsayılan 0.01.
    pub consistency_rel: f64,
}

impl Default for StereoConfig {
    fn default() -> Self {
        Self {
            band_m: 0.015,
            step_m: 0.0005,
            window: 7,
            neighbors: 4,
            min_texture_var: 5e-4,
            min_confidence: 0.4,
            min_consistent: 2,
            consistency_px: 1.0,
            consistency_rel: 0.01,
        }
    }
}

/// Kare başı derinlik haritası.
#[derive(Debug, Clone, PartialEq)]
pub struct DepthMap {
    /// Referans kamerada z derinliği (metre), `width·height`; `INFINITY` = yok.
    pub depth: Vec<f32>,
    /// Güven `0..1` (derinlik yoksa 0), `width·height`.
    pub confidence: Vec<f32>,
}

/// Derinlik tahmincisi (CPU/GPU arka uçları için ortak arayüz).
pub trait DepthEstimator {
    /// `frames[reference]` için derinlik haritası üretir.
    ///
    /// Geometrik tutarlılık süzgeci uygulanmaz; bkz. [`estimate_all`].
    fn estimate(
        &self,
        frames: &[StereoFrame],
        reference: usize,
        prior_mesh: &TriMesh,
        cfg: &StereoConfig,
    ) -> Result<DepthMap, RefineError>;
}

/// CPU plane-sweep uygulaması (satır paralel, `std::thread::scope`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuPlaneSweep;

/// Kamera merkezleri arası açısı 5°–30° olan en yakın `count` kareyi seçer.
///
/// Açı, `pivot` noktasından iki kamera merkezine giden ışınlar arasında ölçülür.
/// Sonuç açıya göre artan sıradadır; uygun kare yoksa boş döner.
pub fn select_neighbors(
    frames: &[StereoFrame],
    reference: usize,
    count: usize,
    pivot: [f64; 3],
) -> Vec<usize> {
    let dir = |c: [f64; 3]| {
        let v = [c[0] - pivot[0], c[1] - pivot[1], c[2] - pivot[2]];
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / n, v[1] / n, v[2] / n]
    };
    let r = dir(frames[reference].camera.camera_center());
    let mut cand: Vec<(f64, usize)> = frames
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != reference)
        .filter_map(|(i, f)| {
            let d = dir(f.camera.camera_center());
            let cos = (r[0] * d[0] + r[1] * d[1] + r[2] * d[2]).clamp(-1.0, 1.0);
            let deg = cos.acos().to_degrees();
            (deg.is_finite() && (5.0..=30.0).contains(&deg)).then_some((deg, i))
        })
        .collect();
    cand.sort_by(|a, b| a.0.total_cmp(&b.0));
    cand.into_iter().take(count).map(|(_, i)| i).collect()
}

pub(crate) fn pivot_of(mesh: &TriMesh) -> Result<[f64; 3], RefineError> {
    let (lo, hi) = mesh
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("öncül mesh boş"))?;
    Ok([
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    ])
}

pub(crate) fn validate_config(cfg: &StereoConfig) -> Result<(), RefineError> {
    if !(cfg.band_m.is_finite() && cfg.band_m > 0.0) {
        return Err(RefineError::InvalidConfig("band_m pozitif olmalı"));
    }
    if !(cfg.step_m.is_finite() && cfg.step_m > 0.0 && cfg.step_m <= cfg.band_m) {
        return Err(RefineError::InvalidConfig(
            "step_m pozitif ve band_m'den büyük olmamalı",
        ));
    }
    if cfg.window < 3 || cfg.window.is_multiple_of(2) {
        return Err(RefineError::InvalidConfig(
            "window tek sayı ve en az 3 olmalı",
        ));
    }
    if cfg.neighbors == 0 {
        return Err(RefineError::InvalidConfig("neighbors en az 1 olmalı"));
    }
    if !(cfg.consistency_px.is_finite()
        && cfg.consistency_px > 0.0
        && cfg.consistency_rel.is_finite()
        && cfg.consistency_rel > 0.0)
    {
        return Err(RefineError::InvalidConfig(
            "tutarlılık eşikleri pozitif olmalı",
        ));
    }
    if !(cfg.min_texture_var.is_finite() && cfg.min_texture_var >= 0.0) {
        return Err(RefineError::InvalidConfig("min_texture_var negatif olamaz"));
    }
    Ok(())
}

pub(crate) fn validate_frames(frames: &[StereoFrame]) -> Result<(), RefineError> {
    if frames.is_empty() {
        return Err(RefineError::NoViews);
    }
    for (view, f) in frames.iter().enumerate() {
        f.camera.validate()?;
        let expected = f.camera.width as usize * f.camera.height as usize;
        if f.image.len() != expected {
            return Err(RefineError::ImageSize {
                view,
                expected,
                got: f.image.len(),
            });
        }
    }
    Ok(())
}

/// Referans kameradan komşu kameraya katı dönüşüm: `X_n = R·X_r + t`.
#[derive(Clone, Copy)]
pub(crate) struct Rel {
    pub(crate) r: [[f64; 3]; 3],
    pub(crate) t: [f64; 3],
}

impl Rel {
    pub(crate) fn new(reference: &Camera, neighbor: &Camera) -> Self {
        let (rr, rn) = (&reference.rotation, &neighbor.rotation);
        let mut r = [[0.0; 3]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| rn[i][k] * rr[j][k]).sum();
            }
        }
        let tr = &reference.translation;
        let mut t = neighbor.translation;
        for (i, ti) in t.iter_mut().enumerate() {
            *ti -= r[i][0] * tr[0] + r[i][1] * tr[1] + r[i][2] * tr[2];
        }
        Self { r, t }
    }

    fn apply(&self, x: [f64; 3]) -> [f64; 3] {
        let r = &self.r;
        [
            r[0][0] * x[0] + r[0][1] * x[1] + r[0][2] * x[2] + self.t[0],
            r[1][0] * x[0] + r[1][1] * x[1] + r[1][2] * x[2] + self.t[1],
            r[2][0] * x[0] + r[2][1] * x[1] + r[2][2] * x[2] + self.t[2],
        ]
    }

    fn apply_inverse(&self, y: [f64; 3]) -> [f64; 3] {
        let r = &self.r;
        let d = [y[0] - self.t[0], y[1] - self.t[1], y[2] - self.t[2]];
        [
            r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
            r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
            r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
        ]
    }
}

/// Çıktı satırı: `(y, derinlik satırı, güven satırı)`.
type RowJob<'a> = (usize, &'a mut [f32], &'a mut [f32]);

/// Satır satır paralel çalıştırır: `f(y, depth_row, conf_row)`.
fn par_rows<F>(width: usize, height: usize, depth: &mut [f32], conf: &mut [f32], f: F)
where
    F: Fn(usize, &mut [f32], &mut [f32]) + Sync,
{
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, height.max(1));
    let mut buckets: Vec<Vec<RowJob>> = (0..threads).map(|_| Vec::new()).collect();
    for (y, (d, c)) in depth
        .chunks_mut(width)
        .zip(conf.chunks_mut(width))
        .enumerate()
    {
        buckets[y % threads].push((y, d, c));
    }
    let f = &f;
    std::thread::scope(|s| {
        for bucket in buckets {
            s.spawn(move || {
                for (y, d, c) in bucket {
                    f(y, d, c);
                }
            });
        }
    });
}

/// Bir komşu karenin referansa göre geometrisi.
struct Neighbor<'a> {
    img: &'a [f32],
    w: usize,
    h: usize,
    fx: f32,
    fy: f32,
    cx: f32,
    cy: f32,
    rel: Rel,
}

/// Piksel başına geçici tamponlar.
struct Scratch {
    /// Ortalaması çıkarılmış referans penceresi.
    a: Vec<f32>,
    /// Komşu başına pencere ışınları `R·d_ij`.
    m: Vec<Vec<[f32; 3]>>,
    /// Komşu başına, aday başına maliyet (`NaN` = geçersiz).
    costs: Vec<Vec<f32>>,
    /// Aday başına birleşik maliyet.
    comb: Vec<f32>,
}

impl DepthEstimator for CpuPlaneSweep {
    fn estimate(
        &self,
        frames: &[StereoFrame],
        reference: usize,
        prior_mesh: &TriMesh,
        cfg: &StereoConfig,
    ) -> Result<DepthMap, RefineError> {
        validate_config(cfg)?;
        validate_frames(frames)?;
        if reference >= frames.len() {
            return Err(RefineError::ReferenceIndex {
                reference,
                frames: frames.len(),
            });
        }
        let pivot = pivot_of(prior_mesh)?;
        let nbr_idx = select_neighbors(frames, reference, cfg.neighbors, pivot);
        if nbr_idx.is_empty() {
            return Err(RefineError::NoNeighbors { reference });
        }

        let rf = &frames[reference];
        let cam = &rf.camera;
        let (w, h) = (cam.width as usize, cam.height as usize);
        let opts = RenderOptions {
            want_normals: true,
            want_uv: false,
            ..RenderOptions::default()
        };
        let rendered = CpuRenderer.render(prior_mesh, cam, &opts)?;
        let prior = rendered.depth;
        let prior_normal = rendered.normal.unwrap_or_default();

        let nbrs: Vec<Neighbor> = nbr_idx
            .iter()
            .map(|&i| {
                let c = &frames[i].camera;
                Neighbor {
                    img: frames[i].image,
                    w: c.width as usize,
                    h: c.height as usize,
                    fx: c.fx as f32,
                    fy: c.fy as f32,
                    cx: c.cx as f32,
                    cy: c.cy as f32,
                    rel: Rel::new(cam, c),
                }
            })
            .collect();

        let half = (cfg.band_m / cfg.step_m).floor() as usize;
        let nd = 2 * half + 1;
        let hw = (cfg.window / 2) as usize;
        let nw = (2 * hw + 1) * (2 * hw + 1);

        let mut depth = vec![f32::INFINITY; w * h];
        let mut conf = vec![0.0f32; w * h];
        par_rows(w, h, &mut depth, &mut conf, |y, drow, crow| {
            if y < hw || y + hw >= h {
                return;
            }
            let mut sc = Scratch {
                a: vec![0.0; nw],
                m: vec![vec![[0.0; 3]; nw]; nbrs.len()],
                costs: vec![vec![0.0; nd]; nbrs.len()],
                comb: vec![0.0; nd],
            };
            for x in hw..w.saturating_sub(hw) {
                let zp = prior[y * w + x];
                if !zp.is_finite() {
                    continue;
                }
                let n = prior_normal[y * w + x];
                if let Some((d, c)) =
                    solve_pixel(cam, rf.image, &nbrs, cfg, (x, y), zp, n, half, &mut sc)
                {
                    drow[x] = d;
                    crow[x] = c;
                }
            }
        });
        Ok(DepthMap {
            depth,
            confidence: conf,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_pixel(
    cam: &Camera,
    image: &[f32],
    nbrs: &[Neighbor],
    cfg: &StereoConfig,
    (x, y): (usize, usize),
    zp: f32,
    normal: [f32; 3],
    half: usize,
    sc: &mut Scratch,
) -> Option<(f32, f32)> {
    let w = cam.width as usize;
    let hw = (cfg.window / 2) as usize;
    let side = 2 * hw + 1;
    let nw = side * side;
    let nd = 2 * half + 1;

    // Referans penceresi ve doku varyansı.
    let mut mean = 0.0f32;
    for j in 0..side {
        let row = (y + j - hw) * w + x - hw;
        for i in 0..side {
            let v = image[row + i];
            sc.a[j * side + i] = v;
            mean += v;
        }
    }
    mean /= nw as f32;
    let mut ss = 0.0f32;
    for v in sc.a.iter_mut() {
        *v -= mean;
        ss += *v * *v;
    }
    if ss / (nw as f32) < cfg.min_texture_var || ss <= 1e-12 {
        return None;
    }
    let norm_a = ss.sqrt();

    // Pencere öncül yüzey düzlemine yatırılır (eğik yüzeylerde fronto-paralel
    // pencere yanlılığını giderir): ofset düzlemleri öncül normaline paraleldir ve
    // merkez derinliği `z` ile ölçeklenir; pencere noktası `ρ_ij · z · d_ij`.
    let nrm = normal.map(f64::from);
    let d0 = [
        (x as f64 + 0.5 - cam.cx) / cam.fx,
        (y as f64 + 0.5 - cam.cy) / cam.fy,
        1.0,
    ];
    let d0n = (d0[0] * d0[0] + d0[1] * d0[1] + 1.0).sqrt();
    let nd0 = nrm[0] * d0[0] + nrm[1] * d0[1] + nrm[2];
    let slant_ok = nd0.abs() / d0n >= 0.3;

    // Pencere ışınları (komşu çerçevesinde) ve maliyet eğrileri.
    for (n, nb) in nbrs.iter().enumerate() {
        for j in 0..side {
            for i in 0..side {
                let d = [
                    (x as f64 + i as f64 - hw as f64 + 0.5 - cam.cx) / cam.fx,
                    (y as f64 + j as f64 - hw as f64 + 0.5 - cam.cy) / cam.fy,
                    1.0,
                ];
                let nd = nrm[0] * d[0] + nrm[1] * d[1] + nrm[2];
                let rho = if slant_ok && nd.abs() > 1e-6 {
                    (nd0 / nd).clamp(0.5, 2.0)
                } else {
                    1.0
                };
                let r = &nb.rel.r;
                sc.m[n][j * side + i] = [
                    (rho * (r[0][0] * d[0] + r[0][1] * d[1] + r[0][2])) as f32,
                    (rho * (r[1][0] * d[0] + r[1][1] * d[1] + r[1][2])) as f32,
                    (rho * (r[2][0] * d[0] + r[2][1] * d[1] + r[2][2])) as f32,
                ];
            }
        }
        let t = [nb.rel.t[0] as f32, nb.rel.t[1] as f32, nb.rel.t[2] as f32];
        for k in 0..nd {
            let delta = (k as f64 - half as f64) * cfg.step_m;
            let z = (zp as f64 + delta) as f32;
            sc.costs[n][k] = zncc_cost(&sc.a, norm_a, &sc.m[n], z, t, nb);
        }
    }

    // Komşular arası en iyi yarının ortalaması.
    let kept = (nbrs.len() / 2).max(1);
    let mut tmp: Vec<f32> = Vec::with_capacity(nbrs.len());
    for k in 0..nd {
        tmp.clear();
        tmp.extend(sc.costs.iter().map(|c| c[k]).filter(|c| !c.is_nan()));
        sc.comb[k] = if tmp.len() < kept {
            2.0
        } else {
            tmp.sort_by(|a, b| a.total_cmp(b));
            tmp[..kept].iter().sum::<f32>() / kept as f32
        };
    }

    let comb = &sc.comb;
    let kb = (0..nd).min_by(|&a, &b| comb[a].total_cmp(&comb[b]))?;
    if kb == 0 || kb + 1 >= nd {
        return None;
    }
    let best = comb[kb];
    if best >= 2.0 {
        return None;
    }

    // Tek tepelilik: en iyiden ayrık en iyi ikinci yerel minimum.
    let excl = ((0.003 / cfg.step_m).ceil() as usize).max(2);
    let mut second = f32::INFINITY;
    for k in 0..nd {
        if k.abs_diff(kb) <= excl {
            continue;
        }
        let left = if k > 0 { comb[k - 1] } else { f32::INFINITY };
        let right = if k + 1 < nd {
            comb[k + 1]
        } else {
            f32::INFINITY
        };
        if comb[k] <= left && comb[k] <= right {
            second = second.min(comb[k]);
        }
    }
    let ratio = if second.is_finite() && second > 1e-6 {
        (best.max(0.0) / second).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let confidence = (1.0 - best).clamp(0.0, 1.0) * (1.0 - ratio);
    if confidence < cfg.min_confidence {
        return None;
    }

    // Parabol alt-adım.
    let (c0, c1, c2) = (comb[kb - 1], comb[kb], comb[kb + 1]);
    let denom = c0 - 2.0 * c1 + c2;
    let off = if denom > 1e-9 {
        (0.5 * (c0 - c2) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let z = zp as f64 + ((kb as f64 - half as f64) + off as f64) * cfg.step_m;
    (z > 0.0).then_some((z as f32, confidence))
}

/// Aday derinlik `z` için referans penceresi ile komşu penceresi arası `1 − ZNCC`.
/// Pencere görüntü dışına taşarsa veya kameranın arkasına düşerse `NaN`.
fn zncc_cost(a: &[f32], norm_a: f32, m: &[[f32; 3]], z: f32, t: [f32; 3], nb: &Neighbor) -> f32 {
    let (mut sb, mut sbb, mut sab) = (0.0f32, 0.0f32, 0.0f32);
    let (wmax, hmax) = (nb.w - 1, nb.h - 1);
    for (am, mm) in a.iter().zip(m) {
        let x2 = z * mm[2] + t[2];
        if x2 <= 1e-4 {
            return f32::NAN;
        }
        let inv = 1.0 / x2;
        let u = nb.fx * (z * mm[0] + t[0]) * inv + nb.cx - 0.5;
        let v = nb.fy * (z * mm[1] + t[1]) * inv + nb.cy - 0.5;
        if !(u >= 0.0 && v >= 0.0) {
            return f32::NAN;
        }
        let (x0, y0) = (u as usize, v as usize);
        if x0 >= wmax || y0 >= hmax {
            return f32::NAN;
        }
        let (fu, fv) = (u - x0 as f32, v - y0 as f32);
        let i0 = y0 * nb.w + x0;
        let top = nb.img[i0] * (1.0 - fu) + nb.img[i0 + 1] * fu;
        let bot = nb.img[i0 + nb.w] * (1.0 - fu) + nb.img[i0 + nb.w + 1] * fu;
        let b = top * (1.0 - fv) + bot * fv;
        sb += b;
        sbb += b * b;
        sab += am * b;
    }
    let n = a.len() as f32;
    let var_b = sbb - sb * sb / n;
    if var_b < 1e-6 {
        return 1.0;
    }
    1.0 - sab / (norm_a * var_b.sqrt())
}

/// Tutarlılık süzgeci: derinliği komşu karelere izdüşürüp komşunun derinlik
/// haritasıyla karşılaştırır (ileri-geri yeniden izdüşüm hatası
/// `consistency_px` altında ve göreli derinlik farkı `consistency_rel` altında);
/// en az `min_consistent` (komşu sayısıyla sınırlı) komşuda tutarlı olmayan
/// pikseller elenir. `neighbors[r]`, `r` karesinin komşu indeksleridir.
pub fn consistency_filter(
    frames: &[StereoFrame],
    maps: &[DepthMap],
    neighbors: &[Vec<usize>],
    cfg: &StereoConfig,
) -> Result<Vec<DepthMap>, RefineError> {
    validate_config(cfg)?;
    validate_frames(frames)?;
    if maps.len() != frames.len() || neighbors.len() != frames.len() {
        return Err(RefineError::InvalidConfig(
            "harita/komşu sayısı kare sayısıyla uyuşmuyor",
        ));
    }
    for (view, (m, f)) in maps.iter().zip(frames).enumerate() {
        let expected = f.camera.width as usize * f.camera.height as usize;
        if m.depth.len() != expected {
            return Err(RefineError::DepthMapSize {
                view,
                expected,
                got: m.depth.len(),
            });
        }
        if m.confidence.len() != expected {
            return Err(RefineError::ConfidenceMapSize {
                view,
                expected,
                got: m.confidence.len(),
            });
        }
    }
    let mut out = Vec::with_capacity(frames.len());
    for (r, rf) in frames.iter().enumerate() {
        let cam = &rf.camera;
        let (w, h) = (cam.width as usize, cam.height as usize);
        let nbr = &neighbors[r];
        let need = cfg.min_consistent.min(nbr.len());
        let rels: Vec<Rel> = nbr
            .iter()
            .map(|&n| Rel::new(cam, &frames[n].camera))
            .collect();
        let src = &maps[r];
        let mut depth = vec![f32::INFINITY; w * h];
        let mut conf = vec![0.0f32; w * h];
        par_rows(w, h, &mut depth, &mut conf, |y, drow, crow| {
            for x in 0..w {
                let z = src.depth[y * w + x];
                if !z.is_finite() {
                    continue;
                }
                let mut ok = 0usize;
                for (k, &n) in nbr.iter().enumerate() {
                    if consistent(
                        cam,
                        &frames[n].camera,
                        &maps[n].depth,
                        &rels[k],
                        x,
                        y,
                        z,
                        cfg,
                    ) {
                        ok += 1;
                    }
                }
                if ok >= need {
                    drow[x] = z;
                    crow[x] = src.confidence[y * w + x];
                }
            }
        });
        out.push(DepthMap {
            depth,
            confidence: conf,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn consistent(
    cam: &Camera,
    ncam: &Camera,
    ndepth: &[f32],
    rel: &Rel,
    x: usize,
    y: usize,
    z: f32,
    cfg: &StereoConfig,
) -> bool {
    let z = z as f64;
    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
    let xr = [(px - cam.cx) / cam.fx * z, (py - cam.cy) / cam.fy * z, z];
    let xn = rel.apply(xr);
    if xn[2] <= 1e-6 {
        return false;
    }
    let u = ncam.fx * xn[0] / xn[2] + ncam.cx;
    let v = ncam.fy * xn[1] / xn[2] + ncam.cy;
    let (nw, nh) = (ncam.width as usize, ncam.height as usize);
    let (gx, gy) = (u - 0.5, v - 0.5);
    if !(gx >= 0.0 && gy >= 0.0) {
        return false;
    }
    let (x0, y0) = (gx as usize, gy as usize);
    if x0 + 1 >= nw || y0 + 1 >= nh {
        return false;
    }
    let (fu, fv) = (gx - x0 as f64, gy - y0 as f64);
    let at = |xx: usize, yy: usize| ndepth[yy * nw + xx];
    let c = [
        at(x0, y0),
        at(x0 + 1, y0),
        at(x0, y0 + 1),
        at(x0 + 1, y0 + 1),
    ];
    let tol = cfg.consistency_rel * xn[2];
    let dn = if c.iter().all(|d| d.is_finite()) {
        let lo = c.iter().cloned().fold(f32::INFINITY, f32::min) as f64;
        let hi = c.iter().cloned().fold(f32::NEG_INFINITY, f32::max) as f64;
        if hi - lo <= tol {
            let (c0, c1, c2, c3) = (c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64);
            (c0 * (1.0 - fu) + c1 * fu) * (1.0 - fv) + (c2 * (1.0 - fu) + c3 * fu) * fv
        } else {
            nearest(ndepth, nw, nh, u, v)
        }
    } else {
        nearest(ndepth, nw, nh, u, v)
    };
    if !dn.is_finite() || dn <= 0.0 {
        return false;
    }
    if (dn - xn[2]).abs() / xn[2] >= cfg.consistency_rel {
        return false;
    }
    let yn = [
        (u - ncam.cx) / ncam.fx * dn,
        (v - ncam.cy) / ncam.fy * dn,
        dn,
    ];
    let back = rel.apply_inverse(yn);
    if back[2] <= 1e-6 {
        return false;
    }
    let pu = cam.fx * back[0] / back[2] + cam.cx;
    let pv = cam.fy * back[1] / back[2] + cam.cy;
    ((pu - px).powi(2) + (pv - py).powi(2)).sqrt() < cfg.consistency_px
}

/// En yakın piksel derinliği; yoksa `NaN`.
fn nearest(depth: &[f32], w: usize, h: usize, u: f64, v: f64) -> f64 {
    let (xi, yi) = (u.floor(), v.floor());
    if xi < 0.0 || yi < 0.0 || xi as usize >= w || yi as usize >= h {
        return f64::NAN;
    }
    let d = depth[yi as usize * w + xi as usize];
    if d.is_finite() { d as f64 } else { f64::NAN }
}

/// Her kare için derinlik haritası üretir ve geometrik tutarlılık süzgecini uygular.
///
/// Komşular [`select_neighbors`] ile (pivot: öncül mesh sınır kutusu merkezi)
/// seçilir. Süzgeçsiz harita için [`DepthEstimator::estimate`] tek başına kullanılır.
pub fn estimate_all(
    est: &dyn DepthEstimator,
    frames: &[StereoFrame],
    prior_mesh: &TriMesh,
    cfg: &StereoConfig,
) -> Result<Vec<DepthMap>, RefineError> {
    validate_config(cfg)?;
    validate_frames(frames)?;
    let pivot = pivot_of(prior_mesh)?;
    let nbrs: Vec<Vec<usize>> = (0..frames.len())
        .map(|r| select_neighbors(frames, r, cfg.neighbors, pivot))
        .collect();
    if let Some(r) = nbrs.iter().position(|n| n.is_empty()) {
        return Err(RefineError::NoNeighbors { reference: r });
    }
    let raw = (0..frames.len())
        .map(|r| est.estimate(frames, r, prior_mesh, cfg))
        .collect::<Result<Vec<_>, _>>()?;
    consistency_filter(frames, &raw, &nbrs, cfg)
}
