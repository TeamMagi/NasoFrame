//! Gerçekçi sentetik telefon videosu üreteci (test/ablasyon fikstürü).
//!
//! Detaysız şablon yoğunlaştırılır (öncül), "gerçek kafa" burun tümseği ve yanak dalgasıyla
//! türetilir; uv'den deri benzeri desen × Lambert gölge ile render edilir. İsteğe bağlı
//! bozulmalar: gürültü, hareket bulanıklığı, speküler parlama, katı baş kıpırdaması, ağız/çene
//! bölgesinde ifade deformasyonu ve telefon dikey çekimi (çeyrek tur döndürülmüş ham kare).
//!
//! Çıktı deterministiktir: aynı yapılandırma bit-aynı sonuç verir. Birimler: metre, derece,
//! piksel. Eksenler model çerçevesindedir (+Y yukarı, +Z ileri). Baş kıpırdaması başı değil
//! kamerayı hareket ettirir; `SyntheticFrame::camera` baş çerçevesindeki göreli kameradır.
//! Işık baş çerçevesinde sabittir.

use std::f64::consts::PI;

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::cylindrical_uv_split;
use naso_mesh::TriMesh;
use naso_mesh::subdivide::subdivide_region;
use naso_render::{Camera, CpuRenderer, RenderOptions, RenderOutput, Renderer};

use super::input::{rotate_gray, rotate_intrinsics};
use crate::error::RefineError;

/// Sentetik video ayarları.
#[derive(Debug, Clone)]
pub struct SyntheticVideoConfig {
    /// Kare sayısı (en az 1); varsayılan 40.
    pub n_frames: usize,
    /// Dik görüntü genişliği (piksel); varsayılan 160.
    pub width: u32,
    /// Dik görüntü yüksekliği (piksel); varsayılan 120.
    pub height: u32,
    /// İlk karede kamera yönü (derece, +Z'den +X'e doğru); varsayılan -60.
    pub yaw_start_deg: f64,
    /// Son karede kamera yönü (derece); varsayılan 60.
    pub yaw_end_deg: f64,
    /// Kamera eğimi (derece, yukarı pozitif); varsayılan 0.
    pub pitch_deg: f64,
    /// Kamera-baş merkezi uzaklığı (metre); varsayılan 0.45.
    pub radius_m: f64,
    /// Dikey görüş açısı (radyan); varsayılan 0.62.
    pub fov_y_rad: f64,
    /// Kare hızı (kare/sn); zaman damgaları için; varsayılan 30.
    pub fps: f64,
    /// Rastgelelik tohumu; varsayılan 7.
    pub seed: u64,
    /// Bozulmalar.
    pub degradations: Degradations,
    /// Ham karenin dik görüntüye göre dönüşü: `rotate_gray(raw, .., q)` dik görüntüyü verir
    /// (0..3); varsayılan 0.
    pub quarter_turns_cw: u8,
}

/// Bozulma ayarları; sıfır/kapalı değerler ilgili bozulmayı devre dışı bırakır.
#[derive(Debug, Clone)]
pub struct Degradations {
    /// Piksel başına Gauss gürültü std (0..1 gri ölçeği); varsayılan 0.01.
    pub noise_sigma: f64,
    /// Hareket bulanıklığı alt-kare sayısı; 0 veya 1 = kapalı, >1 = pozlama boyunca ortalama.
    pub motion_blur_subframes: u32,
    /// Pozlama süresinin kareler arası süreye oranı (0..1); varsayılan 0.5.
    pub exposure_fraction: f64,
    /// Blinn-Phong speküler şiddeti; 0 = kapalı.
    pub specular_strength: f64,
    /// Kare başı katı baş dönüş kıpırdaması üst sınırı, eksen başına (derece); 0 = kapalı.
    pub head_jitter_deg: f64,
    /// Kare başı katı baş öteleme kıpırdaması üst sınırı, eksen başına (mm); 0 = kapalı.
    pub head_jitter_mm: f64,
    /// Ağız/çene bölgesi ifade deformasyonu tepe genliği (mm); 0 = kapalı.
    pub expression_amp_mm: f64,
}

impl Default for Degradations {
    fn default() -> Self {
        Self {
            noise_sigma: 0.01,
            motion_blur_subframes: 0,
            exposure_fraction: 0.5,
            specular_strength: 0.0,
            head_jitter_deg: 0.0,
            head_jitter_mm: 0.0,
            expression_amp_mm: 0.0,
        }
    }
}

impl Default for SyntheticVideoConfig {
    fn default() -> Self {
        Self {
            n_frames: 40,
            width: 160,
            height: 120,
            yaw_start_deg: -60.0,
            yaw_end_deg: 60.0,
            pitch_deg: 0.0,
            radius_m: 0.45,
            fov_y_rad: 0.62,
            fps: 30.0,
            seed: 7,
            degradations: Degradations::default(),
            quarter_turns_cw: 0,
        }
    }
}

/// Tek sentetik kare.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticFrame {
    /// Ham gri kare (`raw_width·raw_height`, 0..1 civarı), satır öncelikli.
    pub raw: Vec<f32>,
    /// Ham kare genişliği.
    pub raw_width: u32,
    /// Ham kare yüksekliği.
    pub raw_height: u32,
    /// DİK görüntünün kamerası (model/baş çerçevesinde; baş kıpırdaması göreli poz olarak
    /// içerilir). Pozlama başındaki (kare zamanı) kameradır.
    pub camera: Camera,
    /// Zaman damgası (ms).
    pub timestamp_ms: f64,
    /// Bu karede uygulanan ifade deformasyonu genliği (metre).
    pub expression_amp_m: f64,
}

/// Sentetik video.
#[derive(Debug, Clone)]
pub struct SyntheticVideo {
    /// Yoğunlaştırılmış şablon (stereo öncülü).
    pub prior: TriMesh,
    /// Nötr ifadeli gerçek baş (uv'li).
    pub truth: TriMesh,
    /// Kareler.
    pub frames: Vec<SyntheticFrame>,
    /// Dik görüntüyü elde etmek için ham karenin saat yönünde çeyrek tur sayısı.
    pub quarter_turns_cw: u8,
    /// Ham kare çerçevesinde `(fx, fy, cx, cy)`.
    pub intrinsics_raw: (f64, f64, f64, f64),
}

// ---------------------------------------------------------------- rastgelelik

struct Lcg(u64);
impl Lcg {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (2.0 * PI * self.unit()).cos()
    }
}

fn hash01(i: i64, j: i64, seed: u64) -> f64 {
    let mut h = (i as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((j as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add(seed.wrapping_mul(0x1656_67B1_9E37_79F9));
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(x: f64, y: f64, seed: u64) -> f64 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (smooth(x - xi), smooth(y - yi));
    let (xi, yi) = (xi as i64, yi as i64);
    let a = hash01(xi, yi, seed) * (1.0 - fx) + hash01(xi + 1, yi, seed) * fx;
    let b = hash01(xi, yi + 1, seed) * (1.0 - fx) + hash01(xi + 1, yi + 1, seed) * fx;
    a * (1.0 - fy) + b * fy
}

/// Deri benzeri, eşleşebilir desen (uv'den).
fn pattern(u: f64, v: f64) -> f64 {
    0.5 + 0.55 * (value_noise(u * 70.0, v * 45.0, 1) - 0.5)
        + 0.35 * (value_noise(u * 150.0 + 3.0, v * 95.0 + 5.0, 2) - 0.5)
        + 0.06 * (2.0 * PI * (u * 90.0 + v * 30.0)).sin()
}

// ---------------------------------------------------------------- küçük lineer cebir

type Mat3 = [[f64; 3]; 3];

fn mat_mul(a: &Mat3, b: &Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn mat_vec(a: &Mat3, v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i][0] * v[0] + a[i][1] * v[1] + a[i][2] * v[2])
}

fn euler(ax: f64, ay: f64, az: f64) -> Mat3 {
    let (sx, cx) = ax.sin_cos();
    let (sy, cy) = ay.sin_cos();
    let (sz, cz) = az.sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mat_mul(&rz, &mat_mul(&ry, &rx))
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

// ---------------------------------------------------------------- yörünge

/// Üç sinüsün ağırlıklı toplamı (|değer| ≤ 1), düşük frekanslı (periyot 15..60 kare).
struct Wobble {
    /// (frekans [döngü/kare], faz, ağırlık)
    terms: [(f64, f64, f64); 3],
}

impl Wobble {
    fn new(rng: &mut Lcg) -> Self {
        let w = [0.5, 0.3, 0.2];
        Self {
            terms: std::array::from_fn(|i| {
                let period = 15.0 + 45.0 * rng.unit();
                (1.0 / period, 2.0 * PI * rng.unit(), w[i])
            }),
        }
    }
    fn at(&self, tau: f64) -> f64 {
        self.terms
            .iter()
            .map(|&(f, ph, w)| w * (2.0 * PI * f * tau + ph).sin())
            .sum()
    }
}

struct Trajectory {
    cfg: SyntheticVideoConfig,
    center: [f64; 3],
    rot: [Wobble; 3],
    trans: [Wobble; 3],
    expr: Wobble,
    nose: [f64; 3],
}

impl Trajectory {
    /// Kare zamanı `tau` (kare cinsinden, kesirli olabilir) için baş çerçevesindeki kamera.
    fn camera(&self, tau: f64) -> Camera {
        let c = &self.cfg;
        let n = c.n_frames.max(2) as f64 - 1.0;
        let yaw = (c.yaw_start_deg + (c.yaw_end_deg - c.yaw_start_deg) * tau / n).to_radians();
        let pitch = c.pitch_deg.to_radians();
        let eye = [
            self.center[0] + c.radius_m * yaw.sin() * pitch.cos(),
            self.center[1] + c.radius_m * pitch.sin(),
            self.center[2] + c.radius_m * yaw.cos() * pitch.cos(),
        ];
        let cam = Camera::look_at(
            eye,
            self.center,
            [0.0, 1.0, 0.0],
            c.fov_y_rad,
            c.width,
            c.height,
        );
        let d = &c.degradations;
        if d.head_jitter_deg == 0.0 && d.head_jitter_mm == 0.0 {
            return cam;
        }
        // Baş: p' = Rh (p - c) + c + th. Kamera baş çerçevesinde: (Rc Rh, Rc t_h' + tc).
        let a = d.head_jitter_deg.to_radians();
        let rh = euler(
            a * self.rot[0].at(tau),
            a * self.rot[1].at(tau),
            a * self.rot[2].at(tau),
        );
        let m = d.head_jitter_mm * 1e-3;
        let t = [
            m * self.trans[0].at(tau),
            m * self.trans[1].at(tau),
            m * self.trans[2].at(tau),
        ];
        let rc_c = mat_vec(&rh, self.center);
        let th: [f64; 3] = std::array::from_fn(|i| self.center[i] - rc_c[i] + t[i]);
        let r = mat_mul(&cam.rotation, &rh);
        let rt = mat_vec(&cam.rotation, th);
        Camera {
            rotation: r,
            translation: std::array::from_fn(|i| rt[i] + cam.translation[i]),
            ..cam
        }
    }

    /// Kare zamanı `tau` için ifade genliği (metre), `0..=amp`.
    fn expression(&self, tau: f64) -> f64 {
        self.cfg.degradations.expression_amp_mm * 1e-3 * 0.5 * (1.0 + self.expr.at(tau))
    }

    /// Ağız/çene bölgesini aşağı ve hafif öne deforme eder.
    fn deform(&self, truth: &TriMesh, amp: f64) -> TriMesh {
        let mut m = truth.clone();
        for p in m.positions.iter_mut() {
            let below = ((self.nose[1] - p[1] - 0.01) / 0.02).clamp(0.0, 1.0);
            let front = (p[2] / 0.03).clamp(0.0, 1.0);
            let w = smooth(below) * smooth(front);
            p[1] -= amp * w;
            p[2] += 0.3 * amp * w;
        }
        m.normals = None;
        m
    }
}

// ---------------------------------------------------------------- gölgelendirme

fn light() -> [f64; 3] {
    let l = [0.3_f64, 0.5, 0.8];
    let n = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
    [l[0] / n, l[1] / n, l[2] / n]
}

/// Render çıktısını gri görüntüye gölgelendirir (gürültüsüz): uv deseni × Lambert gölge,
/// `specular_strength > 0` ise Blinn-Phong parlaması eklenir (ışık model çerçevesinde sabit,
/// görüş yönü kameraya göre). Boş piksel 0.1.
pub fn shade_render(out: &RenderOutput, cam: &Camera, specular_strength: f64) -> Vec<f32> {
    let (uvs, nrm) = (out.uv.as_ref().unwrap(), out.normal.as_ref().unwrap());
    let l = light();
    let r = &cam.rotation;
    let w = out.width as usize;
    (0..out.depth.len())
        .map(|i| {
            if out.face_id[i] == u32::MAX {
                return 0.1;
            }
            let n = nrm[i];
            let nw: [f64; 3] = std::array::from_fn(|a| {
                r[0][a] * n[0] as f64 + r[1][a] * n[1] as f64 + r[2][a] * n[2] as f64
            });
            let lam = (nw[0] * l[0] + nw[1] * l[1] + nw[2] * l[2]).max(0.0);
            let shade = 0.55 + 0.45 * lam;
            let mut v = pattern(uvs[i][0] as f64, uvs[i][1] as f64) * shade;
            if specular_strength > 0.0 {
                let (px, py) = ((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                let ray = [(px - cam.cx) / cam.fx, (py - cam.cy) / cam.fy, 1.0];
                let rl = (ray[0] * ray[0] + ray[1] * ray[1] + 1.0).sqrt();
                // Görüş yönü (yüzeyden kameraya), model çerçevesinde.
                let vw: [f64; 3] = std::array::from_fn(|a| {
                    -(r[0][a] * ray[0] + r[1][a] * ray[1] + r[2][a] * ray[2]) / rl
                });
                let h = [l[0] + vw[0], l[1] + vw[1], l[2] + vw[2]];
                let hl = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt().max(1e-12);
                let nh = ((nw[0] * h[0] + nw[1] * h[1] + nw[2] * h[2]) / hl).max(0.0);
                if lam > 0.0 {
                    v += specular_strength * nh.powi(40);
                }
            }
            v as f32
        })
        .collect()
}

// ---------------------------------------------------------------- üretici

fn build_scene() -> Result<(TriMesh, TriMesh, [f64; 3], [f64; 3]), RefineError> {
    let base = tiny_model(42).template_mesh();
    let all = vec![true; base.face_count()];
    let dense = subdivide_region(&base, &all, 2, false)?.mesh;
    let normals = dense.compute_vertex_normals();
    let split = cylindrical_uv_split(&dense);

    // Gerçek kafa: burunda 2 mm tümsek + yanakta dalga (şekil uzayı dışı).
    let nose = *dense
        .positions
        .iter()
        .max_by(|a, b| a[2].total_cmp(&b[2]))
        .ok_or(RefineError::InvalidConfig("şablonda köşe yok"))?;
    let mut truth = split.mesh.clone();
    for (i, p) in truth.positions.iter_mut().enumerate() {
        let n = normals[split.source_vertex[i] as usize];
        let bump = 0.002 * (-dist(*p, nose).powi(2) / (2.0 * 0.012_f64.powi(2))).exp();
        let front = (p[2] / 0.03).clamp(0.0, 1.0);
        let cheek = ((p[0].abs() - 0.01) / 0.02).clamp(0.0, 1.0);
        let wave = 0.003
            * front
            * cheek
            * (2.0 * PI * p[1] / 0.03 + 3.0 * p[0]).sin()
            * (2.0 * PI * p[0] / 0.04).cos();
        for a in 0..3 {
            p[a] += (bump + wave) * n[a];
        }
    }
    truth.normals = None;

    let (lo, hi) = dense
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("şablonda köşe yok"))?;
    let c = [
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    ];
    Ok((dense, truth, c, nose))
}

/// Sentetik videoyu üretir (deterministik).
pub fn make_synthetic_video(cfg: &SyntheticVideoConfig) -> Result<SyntheticVideo, RefineError> {
    if cfg.n_frames == 0 || cfg.width == 0 || cfg.height == 0 {
        return Err(RefineError::InvalidConfig("kare sayısı/boyut sıfır"));
    }
    if cfg.quarter_turns_cw > 3 {
        return Err(RefineError::InvalidConfig("quarter_turns_cw 0..3 olmalı"));
    }
    if !(cfg.fov_y_rad > 0.0 && cfg.fov_y_rad < PI)
        || cfg.radius_m.is_nan()
        || cfg.radius_m <= 0.0
        || cfg.fps.is_nan()
        || cfg.fps <= 0.0
    {
        return Err(RefineError::InvalidConfig("fov/yarıçap/fps geçersiz"));
    }
    let d = &cfg.degradations;
    if !(0.0..=1.0).contains(&d.exposure_fraction) {
        return Err(RefineError::InvalidConfig("exposure_fraction 0..1 olmalı"));
    }

    let (prior, truth, center, nose) = build_scene()?;
    let mut rng = Lcg(cfg.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32);
    let traj = Trajectory {
        cfg: cfg.clone(),
        center,
        rot: std::array::from_fn(|_| Wobble::new(&mut rng)),
        trans: std::array::from_fn(|_| Wobble::new(&mut rng)),
        expr: Wobble::new(&mut rng),
        nose,
    };

    let opts = RenderOptions::default();
    let sub = d.motion_blur_subframes.max(1);
    let q = cfg.quarter_turns_cw;
    let inv_q = (4 - q) % 4;
    let mut frames = Vec::with_capacity(cfg.n_frames);
    let mut intr_raw = (0.0, 0.0, 0.0, 0.0);

    for k in 0..cfg.n_frames {
        let n_px = (cfg.width * cfg.height) as usize;
        let mut acc = vec![0.0f32; n_px];
        for s in 0..sub {
            let frac = if sub > 1 {
                d.exposure_fraction * s as f64 / (sub - 1) as f64
            } else {
                0.0
            };
            let tau = k as f64 + frac;
            let cam = traj.camera(tau);
            let amp = traj.expression(tau);
            let out = if d.expression_amp_mm > 0.0 {
                CpuRenderer.render(&traj.deform(&truth, amp), &cam, &opts)?
            } else {
                CpuRenderer.render(&truth, &cam, &opts)?
            };
            let img = shade_render(&out, &cam, d.specular_strength);
            if sub == 1 {
                acc = img;
            } else {
                for (a, v) in acc.iter_mut().zip(&img) {
                    *a += *v / sub as f32;
                }
            }
        }
        if d.noise_sigma > 0.0 {
            let mut nrng = Lcg(cfg.seed.wrapping_add(1000 + k as u64));
            for v in acc.iter_mut() {
                *v += (d.noise_sigma * nrng.gauss()) as f32;
            }
        }
        let camera = traj.camera(k as f64);
        let (raw, rw, rh) = rotate_gray(&acc, cfg.width, cfg.height, inv_q);
        let (fx, fy, cx, cy, _, _) = rotate_intrinsics(
            camera.fx, camera.fy, camera.cx, camera.cy, cfg.width, cfg.height, inv_q,
        );
        intr_raw = (fx, fy, cx, cy);
        frames.push(SyntheticFrame {
            raw,
            raw_width: rw,
            raw_height: rh,
            camera,
            timestamp_ms: k as f64 * 1000.0 / cfg.fps,
            expression_amp_m: traj.expression(k as f64),
        });
    }

    Ok(SyntheticVideo {
        prior,
        truth,
        frames,
        quarter_turns_cw: q,
        intrinsics_raw: intr_raw,
    })
}

/// 4-komşu Laplacian'ın varyansı (kenar pikselleri hariç); netlik ölçüsü.
///
/// Görüntü 3x3'ten küçükse veya uzunluk uyuşmuyorsa 0 döner.
pub fn laplacian_variance(image: &[f32], width: u32, height: u32) -> f64 {
    let (w, h) = (width as usize, height as usize);
    if w < 3 || h < 3 || image.len() < w * h {
        return 0.0;
    }
    let (mut sum, mut sum2, mut n) = (0.0f64, 0.0f64, 0usize);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let c = image[y * w + x] as f64;
            let l = image[y * w + x - 1] as f64
                + image[y * w + x + 1] as f64
                + image[(y - 1) * w + x] as f64
                + image[(y + 1) * w + x] as f64
                - 4.0 * c;
            sum += l;
            sum2 += l * l;
            n += 1;
        }
    }
    let mean = sum / n as f64;
    sum2 / n as f64 - mean * mean
}
