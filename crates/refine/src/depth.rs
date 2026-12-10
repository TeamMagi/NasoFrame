//! Derinlik tabanlı detay: monoküler ağın GÖRELİ derinlik/disparite haritasını
//! mesh'e ölçek+kaydırma ile hizalar, güvenilir bölgelerde küçük, düzgün,
//! normal yönlü köşe ofsetleri uygular. (Ağın ONNX çalıştırması bu crate'te
//! yoktur; harita dışarıdan verilir.)
//!
//! # Hizalama
//!
//! Mevcut mesh [`CpuRenderer`] ile render edilir (metrik kamera derinliği
//! `z_mesh`). Güvenilir ortak pikseller: silüet içi, kenardan `erode_px`
//! uzak, değer sonlu, güven ≥ `min_confidence`. [`DepthKind::Depth`] için
//! `z ≈ a·d + b`, [`DepthKind::InverseDepth`] için `1/z ≈ a·d + b`; en küçük
//! kareler, `huber_m` verilirse Huber IRLS (eşik metre cinsinden; ters derinlikte
//! artık `r_inv·z²` ile metreye çevrilir). `a > 0` değilse hata.
//!
//! # Ofset
//!
//! Serbest köşeler `regions` birleşimidir (`scalp` ve göz bölgeleri çıkarılır).
//! Bilinmeyen `h_v` **başlangıç mesh'inin** köşe normali boyunca (normaller
//! sabit), `|h| ≤ max_offset_m` (LM adımı kırpılır, maliyeti düşürmeyen
//! kırpılmış adım reddedilir; nose/hair ile aynı). Serbest olmayan köşede
//! `h = 0` (Dirichlet).
//!
//! Artık: örnek piksel (stride) için render'ın yüzü ve piksel ışını ile
//! `r = w·(z_ışın∩üçgen(X + h n) − z_hedef)`; `z` ofsetli üçgen düzleminin
//! piksel ışınıyla kesişimidir (renderer derinliğiyle aynı) ve Jacobian
//! **analitiktir** ([`depth_residual`]; `∂z/∂h_v` bary·(R n).z'nin ışın
//! kaymasını da içeren tam hali). Örnek
//! kümesi her dış turda mevcut ofsetli mesh render edilerek yeniden seçilir
//! (Huber ağırlıkları da burada belirlenir; `|Δz| > 5·max_offset_m` olan
//! örnekler — kapanma/aykırı — dışlanır). Hedef `z`, hizalama başlangıç
//! mesh'ine göre bir kez hesaplanır ve sabit kalır.
//!
//! Artı: `sqrt(λ_s)·(L h)` (başlangıç mesh'inde cotangent Laplacian) ve
//! `sqrt(λ_0)·h`.

use nalgebra::{Cholesky, DMatrix, DVector};
use naso_facemodel::topology::Regions;
use naso_fit::distance_transform;
use naso_mesh::{TriMesh, cotangent_laplacian};
use naso_render::{Camera, CpuRenderer, RenderOptions, RenderOutput, Renderer};

use crate::RefineError;

/// Hizalama için gereken en az güvenilir ortak piksel sayısı.
const MIN_PIXELS: usize = 32;

/// Hizalamada Huber IRLS tur sayısı (ardından aynı sayıda Tukey cilası).
const HUBER_ROUNDS: usize = 30;

/// Tukey kesim çarpanı (`c = 3·huber_m`).
const TUKEY_FACTOR: f64 = 3.0;

/// Örnek dışlama eşiği: `|Δz| > GATE_FACTOR · max_offset_m`.
const GATE_FACTOR: f64 = 5.0;

/// Harita değerinin türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthKind {
    /// Görelî derinlik: `z ≈ a·d + b`.
    Depth,
    /// Görelî ters derinlik/disparite: `1/z ≈ a·d + b`.
    InverseDepth,
}

/// Bir görüntünün derinlik gözlemi.
#[derive(Debug, Clone, Copy)]
pub struct DepthObservation<'a> {
    /// Kamera (sabit).
    pub camera: &'a Camera,
    /// Ağ çıktısı (`width·height`, satır öncelikli); ölçek/kaydırma bilinmez.
    pub values: &'a [f32],
    /// Değerin türü.
    pub kind: DepthKind,
    /// Piksel başına güven (`width·height`); yoksa hepsi güvenilir.
    pub confidence: Option<&'a [f32]>,
}

/// Derinlik detayı yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct DepthDetailConfig {
    /// Serbest bölgeler (birleşim); `scalp` ve göz bölgeleri çıkarılır.
    pub regions: Vec<String>,
    /// En büyük ofset büyüklüğü (metre).
    pub max_offset_m: f64,
    /// Örnekleme adımı (piksel, ≥ 1).
    pub stride: u32,
    /// Silüet kenarından en az bu kadar piksel içeride (hizalama ve örnekler).
    pub erode_px: u32,
    /// En düşük güven.
    pub min_confidence: f32,
    /// Derinlik artığı ağırlığı `w` (artık `w·Δz`, `Δz` metre).
    pub depth_weight: f64,
    /// Düzgünlük ağırlığı `λ_s`.
    pub smooth_weight: f64,
    /// Küçüklük ağırlığı `λ_0`.
    pub small_weight: f64,
    /// Huber eşiği (metre); `None` = sade en küçük kareler.
    pub huber_m: Option<f64>,
    /// Dış döngü (örnek yeniden seçimi) sayısı.
    pub outer_iters: usize,
    /// Dış tur başına en fazla LM adımı.
    pub max_iters: usize,
}

impl Default for DepthDetailConfig {
    fn default() -> Self {
        Self {
            regions: vec!["face".to_owned()],
            max_offset_m: 0.002,
            stride: 2,
            erode_px: 3,
            min_confidence: 0.5,
            depth_weight: 1.0,
            smooth_weight: 1.0,
            small_weight: 0.1,
            huber_m: Some(0.002),
            outer_iters: 3,
            max_iters: 20,
        }
    }
}

/// Bir görüntünün hizalaması: `hedef = a·d + b` (türe göre `z` veya `1/z`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthAlignment {
    /// Ölçek (> 0).
    pub a: f64,
    /// Kaydırma.
    pub b: f64,
    /// İç değer (Huber eşiği içindeki; eşik yoksa tüm) piksellerde metrik rms (m).
    pub rms_m: f64,
    /// Kullanılan güvenilir ortak piksel sayısı.
    pub used_pixels: usize,
}

/// Derinlik detayı sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct DepthDetailResult {
    /// Görüntü başına hizalama.
    pub alignments: Vec<DepthAlignment>,
    /// Tüm köşeler için ofset (metre); serbest olmayanda 0.
    pub offsets: Vec<f64>,
    /// Ofsetli köşe konumları.
    pub vertices: Vec<[f64; 3]>,
    /// Başlangıçta örneklerde `Δz` rms'i (m).
    pub depth_rms_before_m: f64,
    /// Sonda (örnekler yeniden seçilerek) `Δz` rms'i (m).
    pub depth_rms_after_m: f64,
    /// Serbest küme dışındaki köşelerin en büyük yer değiştirmesi (m); 0 olmalı.
    pub outside_region_max_displacement_m: f64,
}

/// Derinlik artığı ve Jacobian'ı ([`depth_residual`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthResidual {
    /// Piksel ışınının ofsetli üçgen düzlemiyle kesişim derinliği eksi hedef (metre).
    pub value: f64,
    /// `∂value/∂h_k` (`k` üçgenin k. köşesi).
    pub jacobian: [f64; 3],
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Tek örneğin derinlik artığı ve `h`'ye analitik türevi.
///
/// `corners`: köşelerin başlangıç konumları, `dirs`: ofset yönleri, `h`: ofsetler,
/// `ray`: pikselin normalize ışını `((u − cx)/fx, (v − cy)/fy)` (kamera
/// koordinatında yön `r = (x, y, 1)`), `target_z`: hizalanmış hedef derinlik.
///
/// Model: ofsetli üçgenin düzlemiyle piksel ışınının kesişimi (renderer'ın
/// verdiği derinlikle aynı). Kamera koordinatında köşeler `P_k` için
/// `z = T/D`, `T = P0·(P1×P2)`, `D = r·(P0×P1 + P1×P2 + P2×P0)`;
/// `∂T/∂P0 = P1×P2` (döngüsel), `∂D/∂P0 = (P1−P2)×r` (döngüsel),
/// `∂z/∂h_k = (∂T/∂P_k − z·∂D/∂P_k)·(R n_k)/D`. Piksel barycentric'i sabit
/// tutan `Σ b_k z_k` modeli, köşe kayması ışının üçgeni kestiği yeri
/// değiştirdiğinden (eğimli/yanal normallerde) dış döngüde ıraksıyordu.
/// Üçgen ışına paralelse (`|D|` ~ 0) `None`.
pub fn depth_residual(
    camera: &Camera,
    corners: [[f64; 3]; 3],
    dirs: [[f64; 3]; 3],
    h: [f64; 3],
    ray: [f64; 2],
    target_z: f64,
) -> Option<DepthResidual> {
    let p: [[f64; 3]; 3] = std::array::from_fn(|k| {
        camera.world_to_camera(std::array::from_fn(|a| corners[k][a] + h[k] * dirs[k][a]))
    });
    let r = [ray[0], ray[1], 1.0];
    let t = dot3(p[0], cross3(p[1], p[2]));
    let d = dot3(r, cross3(p[0], p[1])) + dot3(r, cross3(p[1], p[2])) + dot3(r, cross3(p[2], p[0]));
    if !(d.is_finite() && d.abs() > 1e-18) {
        return None;
    }
    let z = t / d;
    let dt = [cross3(p[1], p[2]), cross3(p[2], p[0]), cross3(p[0], p[1])];
    let dd = [
        cross3(sub3(p[1], p[2]), r),
        cross3(sub3(p[2], p[0]), r),
        cross3(sub3(p[0], p[1]), r),
    ];
    Some(DepthResidual {
        value: z - target_z,
        jacobian: std::array::from_fn(|k| {
            let g: [f64; 3] = std::array::from_fn(|a| (dt[k][a] - z * dd[k][a]) / d);
            let rn: [f64; 3] = std::array::from_fn(|i| dot3(camera.rotation[i], dirs[k]));
            dot3(g, rn)
        }),
    })
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn render_depth(mesh: &TriMesh, cam: &Camera) -> Result<RenderOutput, RefineError> {
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    Ok(CpuRenderer.render(mesh, cam, &opts)?)
}

fn check_observation(index: usize, obs: &DepthObservation) -> Result<(), RefineError> {
    obs.camera.validate()?;
    let expected = obs.camera.width as usize * obs.camera.height as usize;
    if obs.values.len() != expected {
        return Err(RefineError::DepthMapSize {
            view: index,
            expected,
            got: obs.values.len(),
        });
    }
    if let Some(c) = obs.confidence
        && c.len() != expected
    {
        return Err(RefineError::ConfidenceMapSize {
            view: index,
            expected,
            got: c.len(),
        });
    }
    Ok(())
}

/// Güvenilir piksel maskesi: render silüeti içinde, kenardan `erode_px` uzak,
/// harita değeri sonlu, güven yeterli.
fn reliable_mask(out: &RenderOutput, obs: &DepthObservation, cfg: &DepthDetailConfig) -> Vec<bool> {
    let dt = distance_transform(&out.silhouette, out.width, out.height);
    let erode = cfg.erode_px as f32;
    (0..out.silhouette.len())
        .map(|i| {
            out.silhouette[i] != 0
                && (cfg.erode_px == 0 || dt[i] >= erode)
                && obs.values[i].is_finite()
                && obs.confidence.is_none_or(|c| c[i] >= cfg.min_confidence)
        })
        .collect()
}

/// `hedef(d)`: ölçek/kaydırmayla metrik derinlik; geçersizse `None`.
fn metric(kind: DepthKind, a: f64, b: f64, d: f64) -> Option<f64> {
    let y = a * d + b;
    let z = match kind {
        DepthKind::Depth => y,
        DepthKind::InverseDepth => {
            if y <= 1e-9 {
                return None;
            }
            1.0 / y
        }
    };
    (z.is_finite() && z > 0.0).then_some(z)
}

fn huber_weight(r: f64, delta: Option<f64>) -> f64 {
    match delta {
        Some(d) if r.abs() > d => d / r.abs(),
        _ => 1.0,
    }
}

fn check_config(cfg: &DepthDetailConfig) -> Result<(), RefineError> {
    let nonneg = |x: f64| x.is_finite() && x >= 0.0;
    if !(cfg.max_offset_m.is_finite() && cfg.max_offset_m > 0.0) {
        return Err(RefineError::InvalidConfig("max_offset_m > 0 olmalı"));
    }
    if cfg.stride == 0 {
        return Err(RefineError::InvalidConfig("stride ≥ 1 olmalı"));
    }
    if !(nonneg(cfg.depth_weight) && nonneg(cfg.smooth_weight) && nonneg(cfg.small_weight)) {
        return Err(RefineError::InvalidConfig(
            "ağırlıklar sonlu ve negatif olmayan olmalı",
        ));
    }
    if !cfg.min_confidence.is_finite() {
        return Err(RefineError::InvalidConfig("min_confidence sonlu olmalı"));
    }
    if let Some(d) = cfg.huber_m
        && !(d.is_finite() && d > 0.0)
    {
        return Err(RefineError::InvalidConfig("huber_m > 0 olmalı"));
    }
    Ok(())
}

fn align_with_render(
    out: &RenderOutput,
    obs: &DepthObservation,
    cfg: &DepthDetailConfig,
) -> Result<DepthAlignment, RefineError> {
    let mask = reliable_mask(out, obs, cfg);
    // (d, z_mesh, y = z veya 1/z)
    let pairs: Vec<(f64, f64, f64)> = (0..mask.len())
        .filter(|&i| mask[i] && out.depth[i].is_finite() && out.depth[i] > 0.0)
        .map(|i| {
            let z = f64::from(out.depth[i]);
            let y = match obs.kind {
                DepthKind::Depth => z,
                DepthKind::InverseDepth => 1.0 / z,
            };
            (f64::from(obs.values[i]), z, y)
        })
        .collect();
    if pairs.len() < MIN_PIXELS {
        return Err(RefineError::InsufficientDepthPixels {
            got: pairs.len(),
            needed: MIN_PIXELS,
        });
    }

    let mut w = vec![1.0; pairs.len()];
    let (mut a, mut b) = (0.0, 0.0);
    let rounds = if cfg.huber_m.is_some() {
        2 * HUBER_ROUNDS
    } else {
        1
    };
    let mut prev = (f64::NAN, f64::NAN);
    for round in 0..rounds {
        let (mut sw, mut sd, mut sy, mut sdd, mut sdy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (&(d, _, y), &wi) in pairs.iter().zip(&w) {
            sw += wi;
            sd += wi * d;
            sy += wi * y;
            sdd += wi * d * d;
            sdy += wi * d * y;
        }
        let det = sw * sdd - sd * sd;
        if det.is_nan() || det.abs() <= 1e-12 * (sw * sdd).abs().max(1e-300) {
            return Err(RefineError::SolveFailed);
        }
        a = (sw * sdy - sd * sy) / det;
        b = (sdd * sy - sd * sdy) / det;
        if (a, b) == prev {
            break;
        }
        prev = (a, b);
        if let Some(delta) = cfg.huber_m {
            for (&(d, z, y), wi) in pairs.iter().zip(w.iter_mut()) {
                let r_m = match obs.kind {
                    DepthKind::Depth => y - (a * d + b),
                    DepthKind::InverseDepth => (y - (a * d + b)) * z * z,
                };
                *wi = if round < HUBER_ROUNDS {
                    huber_weight(r_m, Some(delta))
                } else {
                    // Huber'in aykırı değerlerden kalan sapmasını gidermek için
                    // son turlarda azalan (Tukey) ağırlık; kesim 3·eşik.
                    let u = r_m / (TUKEY_FACTOR * delta);
                    if u.abs() < 1.0 {
                        (1.0 - u * u).powi(2)
                    } else {
                        0.0
                    }
                };
            }
        }
    }
    if !(a.is_finite() && b.is_finite() && a > 0.0) {
        return Err(RefineError::InvalidDepthScale { a });
    }

    let (mut sum, mut count) = (0.0, 0usize);
    for &(d, z, _) in &pairs {
        let Some(zp) = metric(obs.kind, a, b, d) else {
            continue;
        };
        let r = z - zp;
        if cfg.huber_m.is_none_or(|delta| r.abs() <= delta) {
            sum += r * r;
            count += 1;
        }
    }
    let rms_m = if count == 0 {
        f64::INFINITY
    } else {
        (sum / count as f64).sqrt()
    };
    Ok(DepthAlignment {
        a,
        b,
        rms_m,
        used_pixels: pairs.len(),
    })
}

/// Haritayı mesh'e hizalar (bkz. modül açıklaması).
///
/// `values`/`confidence` uzunluğu kamera boyutuna eşit olmalı; yeterli (≥ 32)
/// güvenilir ortak piksel gerekir ve `a > 0` olmalıdır.
pub fn align_depth(
    mesh: &TriMesh,
    obs: &DepthObservation,
    cfg: &DepthDetailConfig,
) -> Result<DepthAlignment, RefineError> {
    check_config(cfg)?;
    mesh.validate()?;
    check_observation(0, obs)?;
    let out = render_depth(mesh, obs.camera)?;
    align_with_render(&out, obs, cfg)
}

/// Bir derinlik örneği.
#[derive(Debug, Clone, Copy)]
struct Sample {
    view: usize,
    face: usize,
    /// Pikselin normalize ışını.
    ray: [f64; 2],
    target_z: f64,
    /// `w²·huber`.
    weight2: f64,
    vars: [usize; 3],
}

struct Problem<'a> {
    cams: Vec<&'a Camera>,
    base: &'a [[f64; 3]],
    faces: &'a [[u32; 3]],
    normals: Vec<[f64; 3]>,
    free: Vec<usize>,
    var_of: Vec<usize>,
    reg: DMatrix<f64>,
    lap_rows: Vec<Vec<(usize, f64)>>,
    cfg: DepthDetailConfig,
}

impl Problem<'_> {
    fn eval(&self, s: &Sample, h: &DVector<f64>) -> Option<DepthResidual> {
        let f = self.faces[s.face];
        let corners = std::array::from_fn(|k| self.base[f[k] as usize]);
        let dirs = std::array::from_fn(|k| self.normals[f[k] as usize]);
        let hh = std::array::from_fn(|k| {
            if s.vars[k] == usize::MAX {
                0.0
            } else {
                h[s.vars[k]]
            }
        });
        depth_residual(self.cams[s.view], corners, dirs, hh, s.ray, s.target_z)
    }

    fn data_cost(&self, h: &DVector<f64>, samples: &[Sample]) -> f64 {
        samples
            .iter()
            .filter_map(|s| self.eval(s, h).map(|r| s.weight2 * r.value.powi(2)))
            .sum()
    }

    fn total_cost(&self, h: &DVector<f64>, samples: &[Sample]) -> f64 {
        let mut smooth = 0.0;
        for row in &self.lap_rows {
            let s: f64 = row.iter().map(|&(c, w)| w * h[c]).sum();
            smooth += s * s;
        }
        self.data_cost(h, samples)
            + self.cfg.smooth_weight * smooth
            + self.cfg.small_weight * h.norm_squared()
    }

    fn normal_equations(
        &self,
        h: &DVector<f64>,
        samples: &[Sample],
    ) -> (DMatrix<f64>, DVector<f64>) {
        let m = self.free.len();
        let mut a = DMatrix::<f64>::zeros(m, m);
        let mut g = DVector::<f64>::zeros(m);
        for s in samples {
            let Some(r) = self.eval(s, h) else {
                continue;
            };
            for ka in 0..3 {
                let va = s.vars[ka];
                if va == usize::MAX {
                    continue;
                }
                g[va] += s.weight2 * r.jacobian[ka] * r.value;
                for kb in 0..3 {
                    let vb = s.vars[kb];
                    if vb != usize::MAX {
                        a[(va, vb)] += s.weight2 * r.jacobian[ka] * r.jacobian[kb];
                    }
                }
            }
        }
        (a, g)
    }

    /// Mevcut ofsetli mesh'i render edip örnekleri seçer; `(örnekler, Δz rms)`.
    fn select(
        &self,
        work: &mut TriMesh,
        h: &DVector<f64>,
        targets: &[(DepthKind, DepthAlignment)],
        obs: &[DepthObservation],
    ) -> Result<(Vec<Sample>, f64), RefineError> {
        for (var, &v) in self.free.iter().enumerate() {
            let n = self.normals[v];
            work.positions[v] = std::array::from_fn(|a| self.base[v][a] + h[var] * n[a]);
        }
        let touches: Vec<bool> = self
            .faces
            .iter()
            .map(|f| f.iter().any(|&v| self.var_of[v as usize] != usize::MAX))
            .collect();
        let stride = self.cfg.stride.max(1) as usize;
        let gate = GATE_FACTOR * self.cfg.max_offset_m;
        let mut samples = Vec::new();
        let (mut sum, mut count) = (0.0, 0usize);
        for (k, o) in obs.iter().enumerate() {
            let out = render_depth(work, o.camera)?;
            let mask = reliable_mask(&out, o, &self.cfg);
            let (kind, al) = targets[k];
            let (w, ht) = (out.width as usize, out.height as usize);
            let mut y = stride / 2;
            while y < ht {
                let mut x = stride / 2;
                while x < w {
                    let (px, idx) = (x, y * w + x);
                    x += stride;
                    let fid = out.face_id[idx];
                    if fid == u32::MAX || !mask[idx] || !touches[fid as usize] {
                        continue;
                    }
                    let Some(target_z) = metric(kind, al.a, al.b, f64::from(o.values[idx])) else {
                        continue;
                    };
                    let f = self.faces[fid as usize];
                    let ray = [
                        (px as f64 + 0.5 - o.camera.cx) / o.camera.fx,
                        (y as f64 + 0.5 - o.camera.cy) / o.camera.fy,
                    ];
                    let dz = f64::from(out.depth[idx]) - target_z;
                    if dz.abs() > gate {
                        continue;
                    }
                    sum += dz * dz;
                    count += 1;
                    samples.push(Sample {
                        view: k,
                        face: fid as usize,
                        ray,
                        target_z,
                        weight2: self.cfg.depth_weight.powi(2) * huber_weight(dz, self.cfg.huber_m),
                        vars: std::array::from_fn(|c| self.var_of[f[c] as usize]),
                    });
                }
                y += stride;
            }
        }
        let rms = if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt()
        };
        Ok((samples, rms))
    }

    fn solve(&self, h: &mut DVector<f64>, samples: &[Sample]) {
        let m = h.len();
        let max_offset = self.cfg.max_offset_m;
        let mut mu = 1e-3;
        let mut cost = self.total_cost(h, samples);
        for _ in 0..self.cfg.max_iters {
            let (data_a, data_g) = self.normal_equations(h, samples);
            let grad = data_g + &self.reg * &*h;
            let base_a = &self.reg + data_a;
            let mut accepted = false;
            for _ in 0..30 {
                let mut a = base_a.clone();
                for i in 0..m {
                    let d = a[(i, i)];
                    a[(i, i)] = d + mu * d.max(1e-9);
                }
                let Some(chol) = Cholesky::new(a) else {
                    mu *= 10.0;
                    continue;
                };
                let step = chol.solve(&(-&grad));
                let trial =
                    DVector::from_fn(m, |i, _| (h[i] + step[i]).clamp(-max_offset, max_offset));
                let trial_cost = self.total_cost(&trial, samples);
                if trial_cost.is_finite() && trial_cost < cost {
                    let moved = (&trial - &*h).amax();
                    let prev = cost;
                    *h = trial;
                    cost = trial_cost;
                    mu = (mu / 3.0).max(1e-9);
                    accepted = true;
                    if moved < 1e-8 || prev - cost < 1e-10 * prev.max(1e-12) {
                        return;
                    }
                    break;
                }
                mu *= 4.0;
                if mu > 1e12 {
                    break;
                }
            }
            if !accepted {
                return;
            }
        }
    }
}

/// Derinlik haritalarıyla serbest bölgeye normal yönlü ofsetler fit eder.
///
/// `obs` en az bir görüntü içermeli; her harita (ve güven) kamera boyutunda,
/// bölgeler mesh ile aynı köşe sayısında, `cfg.regions` mevcut ve serbest küme
/// (scalp/göz çıkarılınca) boş olmamalı. Köşe sırası ve topoloji korunur;
/// `vertices` yalnız serbest köşelerde değişir.
pub fn refine_with_depth(
    mesh: &TriMesh,
    regions: &Regions,
    obs: &[DepthObservation],
    cfg: &DepthDetailConfig,
) -> Result<DepthDetailResult, RefineError> {
    if obs.is_empty() {
        return Err(RefineError::NoViews);
    }
    check_config(cfg)?;
    mesh.validate()?;
    let n = mesh.vertex_count();
    if regions.vertex_count != n {
        return Err(RefineError::RegionMismatch {
            regions: regions.vertex_count,
            mesh: n,
        });
    }
    for (k, o) in obs.iter().enumerate() {
        check_observation(k, o)?;
    }

    // Serbest küme: regions birleşimi − scalp − gözler.
    if cfg.regions.is_empty() {
        return Err(RefineError::EmptyRegion("bölge listesi boş".to_owned()));
    }
    let mut var_of = vec![usize::MAX; n];
    let mut keep = vec![false; n];
    for name in &cfg.regions {
        let Some(mask) = regions.mask(name) else {
            return Err(RefineError::EmptyRegion(name.clone()));
        };
        for (v, &m) in mask.iter().enumerate() {
            keep[v] |= m;
        }
    }
    for name in ["scalp", "left_eye", "right_eye"] {
        if let Some(mask) = regions.mask(name) {
            for (v, &m) in mask.iter().enumerate() {
                if m {
                    keep[v] = false;
                }
            }
        }
    }
    let free: Vec<usize> = (0..n).filter(|&v| keep[v]).collect();
    if free.is_empty() {
        return Err(RefineError::EmptyRegion(cfg.regions.join(",")));
    }
    let m = free.len();
    for (i, &v) in free.iter().enumerate() {
        var_of[v] = i;
    }

    // Hizalama (başlangıç mesh'ine).
    let mut alignments = Vec::with_capacity(obs.len());
    let mut targets = Vec::with_capacity(obs.len());
    for o in obs {
        let out = render_depth(mesh, o.camera)?;
        let al = align_with_render(&out, o, cfg)?;
        targets.push((o.kind, al));
        alignments.push(al);
    }

    // Cotangent Laplacian (serbest sütunlarla kısıtlı).
    let lap = cotangent_laplacian(mesh);
    let mut full_rows: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for &(r, c, w) in &lap.triplets {
        let var = var_of[c as usize];
        if var != usize::MAX {
            full_rows[r as usize].push((var, w));
        }
    }
    let lap_rows: Vec<Vec<(usize, f64)>> =
        full_rows.into_iter().filter(|r| !r.is_empty()).collect();
    let mut reg = DMatrix::<f64>::zeros(m, m);
    for row in &lap_rows {
        for &(i, wi) in row {
            for &(j, wj) in row {
                reg[(i, j)] += cfg.smooth_weight * wi * wj;
            }
        }
    }
    for i in 0..m {
        reg[(i, i)] += cfg.small_weight;
    }

    let problem = Problem {
        cams: obs.iter().map(|o| o.camera).collect(),
        base: &mesh.positions,
        faces: &mesh.faces,
        normals: mesh.compute_vertex_normals(),
        free: free.clone(),
        var_of,
        reg,
        lap_rows,
        cfg: cfg.clone(),
    };

    let mut work = mesh.clone();
    let mut h = DVector::<f64>::zeros(m);
    let (mut samples, rms_before) = problem.select(&mut work, &h, &targets, obs)?;
    for _ in 0..cfg.outer_iters {
        if samples.is_empty() {
            break;
        }
        problem.solve(&mut h, &samples);
        samples = problem.select(&mut work, &h, &targets, obs)?.0;
    }
    let (_, rms_after) = problem.select(&mut work, &h, &targets, obs)?;

    let mut offsets = vec![0.0; n];
    let mut vertices = mesh.positions.clone();
    for (var, &v) in free.iter().enumerate() {
        offsets[v] = h[var];
        let nv = problem.normals[v];
        for a in 0..3 {
            vertices[v][a] += h[var] * nv[a];
        }
    }
    let mut outside_max = 0.0_f64;
    for v in 0..n {
        if problem.var_of[v] == usize::MAX {
            let d = (0..3)
                .map(|a| (vertices[v][a] - mesh.positions[v][a]).powi(2))
                .sum::<f64>()
                .sqrt();
            outside_max = outside_max.max(d);
        }
    }

    Ok(DepthDetailResult {
        alignments,
        offsets,
        vertices,
        depth_rms_before_m: rms_before,
        depth_rms_after_m: rms_after,
        outside_region_max_displacement_m: outside_max,
    })
}
