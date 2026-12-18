//! Füzyona göre kare pozu iyileştirme ve görünürlük ağırlıklı karışım.
//!
//! Sorun (paket 6b teşhisi): kare pozlarındaki küçük gürültü (0.075° ≈ 0.25 px) plane-sweep
//! derinliğini ~5 mm bozar ve geometrik tutarlılık süzgeci derinliklerin %99'unu atar; füzyon
//! parçalanır, NICP sapar. Çözüm: [`refine_poses_to_fusion`] her karenin derinlik noktalarını
//! füzyon yüzeyine noktadan-düzleme ICP ile katı hizalar; [`reconstruct_from_images_refined`]
//! bunu stereo ↔ füzyon turları olarak sürer. [`observation_weights`] ise kameraların
//! görmediği köşelerde NICP'nin öncülü kaydırmasını engeller.

use nalgebra::{Matrix3, Matrix6, Rotation3, Vector3, Vector6};
use naso_mesh::TriMesh;
use naso_mesh::registration::NicpLandmark;
use naso_mesh::registration::{ClosestPointIndex, nicp};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

use crate::error::RefineError;
use crate::recon::pipeline::{ReconConfig, ReconFrame, ReconResult, fuse_to_mesh};
use crate::recon::stereo::{
    DepthEstimator, DepthMap, StereoConfig, StereoFrame, consistency_filter, pivot_of,
    select_neighbors, validate_config, validate_frames,
};

/// Poz iyileştirme yöntemi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseRefineMode {
    /// Kareler komşu karelere, öncül yüzey üzerinden fotometrik hizalanır
    /// ([`refine_poses_photometric`]); stereodan ÖNCE çalışır, ek stereo turu gerektirmez.
    Photometric,
    /// Derinlik noktaları füzyon yüzeyine ICP ile hizalanır ([`refine_poses_to_fusion`]),
    /// stereo ↔ füzyon turlarıyla. Yüz geometrisinde (silindire benzer yan görünümler) kayma
    /// belirsizliği vardır; gerçekçi stereo gürültüsünde kararsız bulundu (bkz. paket 6b).
    FusionIcp,
}

/// Poz iyileştirme ayarları.
#[derive(Debug, Clone)]
pub struct PoseRefineConfig {
    /// Açık/kapalı; varsayılan açık.
    pub enabled: bool,
    /// Yöntem; varsayılan [`PoseRefineMode::Photometric`].
    pub mode: PoseRefineMode,
    /// Fotometrik: Gauss-Seidel tur sayısı (tüm kareler bir kez gezilir); varsayılan 3.
    pub photo_sweeps: usize,
    /// Fotometrik: kare başına Gauss-Newton yinelemesi; varsayılan 8.
    pub photo_iters: usize,
    /// Fotometrik: karşılaştırılan komşu kare sayısı; varsayılan 4.
    pub photo_neighbors: usize,
    /// Fotometrik: öncül yüzeyinden örnekleme adımı (piksel); varsayılan 2.
    pub photo_stride: usize,
    /// Fotometrik: yerel kontrast normalizasyonu penceresi (tek sayı); varsayılan 7.
    pub photo_window: usize,
    /// Fotometrik: girdi pozuna göre beklenen dönüş std'si (derece); veriyle belirlenemeyen
    /// yönlerde (öncül yüzeyde kayma) sürüklenmeyi bastıran zayıf Gauss öncülü; varsayılan 0.15°.
    pub photo_prior_rot_deg: f64,
    /// Fotometrik: girdi pozuna göre beklenen öteleme std'si (metre); varsayılan 1 mm.
    pub photo_prior_trans_m: f64,
    /// Fotometrik: komşuda görünürlük için derinlik toleransı (metre); varsayılan 4 mm.
    pub photo_depth_eps_m: f64,
    /// En çok stereo ↔ füzyon turu; varsayılan 2.
    pub rounds: usize,
    /// Tur başına füzyon → ICP yinelemesi (stereo yeniden çalışmadan); varsayılan 2.
    pub fusion_iters: usize,
    /// Kare başına ICP yinelemesi; varsayılan 15.
    pub icp_iters: usize,
    /// Huber eşiği (metre); varsayılan 2 mm.
    pub huber_m: f64,
    /// Bu uzaklıktan uzak eşleşmeler yok sayılır (metre); varsayılan 10 mm.
    pub max_distance_m: f64,
    /// Poz öncülü: düzeltmenin beklenen dönüş std'si (derece); büyük düzeltmeleri bastırır
    /// (eşleşme başına `(data_sigma_m / std)²` ağırlıklı Gauss terimi). Varsayılan 0.25°.
    pub prior_rot_deg: f64,
    /// Poz öncülü: beklenen öteleme std'si (metre); varsayılan 1.5 mm.
    pub prior_trans_m: f64,
    /// Öncül terimini veriyle dengeleyen nokta gürültüsü std'si (metre); varsayılan 1 mm.
    pub data_sigma_m: f64,
    /// Öncül terimi, eşleşme sayısının bu kesriyle çarpılır (veri hataları ilintili olduğundan
    /// etkin bağımsız örnek sayısı eşleşme sayısından çok küçüktür); varsayılan 0.005.
    pub prior_strength: f64,
    /// Her `stride`'ıncı piksel kullanılır; varsayılan 1.
    pub stride: usize,
    /// En az bu kadar eşleşme yoksa kare düzeltilmez; varsayılan 100.
    pub min_points: usize,
    /// Kare düzeltmelerinin ortalamasını sıfırlar (kameraların ortak kayması olmasın);
    /// varsayılan true.
    pub anchor_mean: bool,
    /// Poz iyileştirme turlarındaki füzyon için tutarlılık eşiklerinin çarpanı
    /// (`min_consistent` de 1'e iner); varsayılan 3.
    pub relax_factor: f64,
    /// Tüm karelerde en büyük düzeltme bunun altındaysa (derece) VE öteleme eşiğinin altındaysa
    /// düzeltme uygulanmaz ve döngü biter; varsayılan 0.02°.
    pub converge_deg: f64,
    /// Yakınsama öteleme eşiği (metre); varsayılan 0.15 mm.
    pub converge_m: f64,
}

impl Default for PoseRefineConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: PoseRefineMode::Photometric,
            photo_sweeps: 3,
            photo_iters: 8,
            photo_neighbors: 4,
            photo_stride: 2,
            photo_window: 7,
            photo_prior_rot_deg: 0.15,
            photo_prior_trans_m: 0.001,
            photo_depth_eps_m: 0.004,
            rounds: 2,
            fusion_iters: 2,
            icp_iters: 15,
            huber_m: 0.002,
            max_distance_m: 0.01,
            prior_rot_deg: 0.25,
            prior_trans_m: 0.0015,
            data_sigma_m: 0.001,
            prior_strength: 0.005,
            stride: 1,
            min_points: 100,
            anchor_mean: true,
            relax_factor: 3.0,
            converge_deg: 0.02,
            converge_m: 0.00015,
        }
    }
}

/// [`refine_poses_to_fusion`] sonucu.
#[derive(Debug, Clone)]
pub struct PoseRefineResult {
    /// Düzeltilmiş kameralar (girişle aynı sıra).
    pub cameras: Vec<Camera>,
    /// Kare başına düzeltme: `(dönüş açısı derece, öteleme büyüklüğü metre)`; ortalama
    /// çıkarıldıktan sonra.
    pub corrections: Vec<(f64, f64)>,
}

fn mat3(r: &[[f64; 3]; 3]) -> Matrix3<f64> {
    Matrix3::from_fn(|i, j| r[i][j])
}

fn arr3(m: &Matrix3<f64>) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| m[(i, j)]))
}

/// Karenin derinlik noktaları (dünya, ağırlık).
fn backproject(f: &ReconFrame, stride: usize) -> Vec<([f64; 3], f64)> {
    let cam = &f.camera;
    let (w, h) = (cam.width as usize, cam.height as usize);
    let r = mat3(&cam.rotation);
    let t = Vector3::from(cam.translation);
    let mut out = Vec::new();
    for y in (0..h).step_by(stride.max(1)) {
        for x in (0..w).step_by(stride.max(1)) {
            let z = f64::from(f.depth[y * w + x]);
            if !(z.is_finite() && z > 0.0) {
                continue;
            }
            let wi = f.confidence.map_or(1.0, |c| f64::from(c[y * w + x]));
            if !(wi > 0.0 && wi.is_finite()) {
                continue;
            }
            let pc = Vector3::new(
                (x as f64 + 0.5 - cam.cx) / cam.fx * z,
                (y as f64 + 0.5 - cam.cy) / cam.fy * z,
                z,
            );
            let p = r.transpose() * (pc - t);
            out.push(([p.x, p.y, p.z], wi));
        }
    }
    out
}

/// Noktadan-düzleme ICP: `p' = R (p − c) + c + t` dönüşümü (R, t) döner; yetersiz eşleşmede None.
fn icp_rigid(
    index: &ClosestPointIndex,
    pts: &[([f64; 3], f64)],
    c: Vector3<f64>,
    cfg: &PoseRefineConfig,
) -> Option<(Matrix3<f64>, Vector3<f64>)> {
    let mut rt = Matrix3::identity();
    let mut tt = Vector3::zeros();
    let mut enough = false;
    for _ in 0..cfg.icp_iters {
        let mut a = Matrix6::<f64>::zeros();
        let mut b = Vector6::<f64>::zeros();
        let mut n_in = 0usize;
        for &(p0, wp) in pts {
            let p = rt * (Vector3::from(p0) - c) + c + tt;
            let Some(hit) = index.closest([p.x, p.y, p.z]) else {
                continue;
            };
            if hit.distance > cfg.max_distance_m {
                continue;
            }
            let n = Vector3::from(hit.normal);
            if n.norm_squared() < 0.5 {
                continue;
            }
            let q = Vector3::from(hit.point);
            let r = n.dot(&(p - q));
            let hw = if r.abs() <= cfg.huber_m {
                1.0
            } else {
                cfg.huber_m / r.abs()
            };
            let wgt = hw * wp;
            let rot = (p - c).cross(&n);
            let j = Vector6::new(rot.x, rot.y, rot.z, n.x, n.y, n.z);
            a += wgt * j * j.transpose();
            b += wgt * r * j;
            n_in += 1;
        }
        if n_in < cfg.min_points {
            return None;
        }
        enough = true;
        // Poz öncülü (toplam düzeltmeye Gauss): (σ_d/σ_p)² · (θ + δ)
        let (kr, kt) = (
            (cfg.data_sigma_m / cfg.prior_rot_deg.to_radians()).powi(2),
            (cfg.data_sigma_m / cfg.prior_trans_m).powi(2),
        );
        let nn = n_in as f64 * cfg.prior_strength;
        let th = Rotation3::from_matrix_unchecked(rt).scaled_axis();
        for k in 0..3 {
            a[(k, k)] += kr * nn;
            a[(k + 3, k + 3)] += kt * nn;
            b[k] += kr * nn * th[k];
            b[k + 3] += kt * nn * tt[k];
        }
        for k in 0..6 {
            a[(k, k)] += 1e-6 * a[(k, k)].max(1e-12) + 1e-12;
        }
        let Some(x) = a.cholesky().map(|ch| ch.solve(&(-b))) else {
            break;
        };
        let dr = Rotation3::from_scaled_axis(Vector3::new(x[0], x[1], x[2]));
        let dr = dr.matrix();
        rt = dr * rt;
        tt = dr * tt + Vector3::new(x[3], x[4], x[5]);
        if x.fixed_rows::<3>(0).norm() < 1e-7 && x.fixed_rows::<3>(3).norm() < 1e-7 {
            break;
        }
    }
    enough.then_some((rt, tt))
}

/// Her karenin derinlik noktalarını `fused` yüzeyine katı hizalar (noktadan-düzleme ICP,
/// Huber, 6 serbestlik, Gauss-Newton) ve kameraları buna göre günceller.
///
/// Düzeltme dünya çerçevesinde `p' = R (p − c) + c + t` biçimindedir (`c` = füzyon sınır kutusu
/// merkezi); kamera `R_cam' = R_cam Rᵀ`, `t_cam' = t_cam − R_cam' (c − R c + t)` olur.
/// `anchor_mean` açıkken kare düzeltmelerinin ortalaması (dönme vektörü ve öteleme ortalaması)
/// çıkarılır: ortak kayma kamera kümesine sızmaz. Eşleşmesi yetersiz kare düzeltilmez
/// (ve ortalamaya girmez).
///
/// # Hatalar
/// Geçersiz kamera/derinlik boyutu veya boş ağ.
pub fn refine_poses_to_fusion(
    fused: &TriMesh,
    frames: &[ReconFrame],
    cfg: &PoseRefineConfig,
) -> Result<PoseRefineResult, RefineError> {
    if frames.is_empty() {
        return Err(RefineError::NoViews);
    }
    for (view, f) in frames.iter().enumerate() {
        f.camera.validate()?;
        let expected = f.camera.width as usize * f.camera.height as usize;
        if f.depth.len() != expected {
            return Err(RefineError::DepthMapSize {
                view,
                expected,
                got: f.depth.len(),
            });
        }
        if let Some(c) = f.confidence
            && c.len() != expected
        {
            return Err(RefineError::ConfidenceMapSize {
                view,
                expected,
                got: c.len(),
            });
        }
    }
    let (lo, hi) = fused
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("füzyon ağı boş"))?;
    let c = Vector3::new(
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    );
    let index = ClosestPointIndex::new(fused);
    let mut rots: Vec<Option<(Matrix3<f64>, Vector3<f64>)>> = Vec::with_capacity(frames.len());
    for f in frames {
        let pts = backproject(f, cfg.stride);
        rots.push(icp_rigid(&index, &pts, c, cfg));
    }
    if cfg.anchor_mean {
        let ok: Vec<&(Matrix3<f64>, Vector3<f64>)> = rots.iter().flatten().collect();
        if !ok.is_empty() {
            let n = ok.len() as f64;
            let mut wm = Vector3::zeros();
            let mut tm = Vector3::zeros();
            for (r, t) in &ok {
                wm += Rotation3::from_matrix_unchecked(*r).scaled_axis();
                tm += t;
            }
            wm /= n;
            tm /= n;
            let rm = *Rotation3::from_scaled_axis(wm).matrix();
            for slot in rots.iter_mut().flatten() {
                // G⁻¹ ∘ T: R'' = Rmᵀ R, t'' = Rmᵀ (t − tm)
                *slot = (rm.transpose() * slot.0, rm.transpose() * (slot.1 - tm));
            }
        }
    }
    let mut cameras = Vec::with_capacity(frames.len());
    let mut corrections = Vec::with_capacity(frames.len());
    for (f, rot) in frames.iter().zip(&rots) {
        let Some((r, t)) = rot else {
            cameras.push(f.camera.clone());
            corrections.push((0.0, 0.0));
            continue;
        };
        let tt = c - r * c + t;
        let rc = mat3(&f.camera.rotation) * r.transpose();
        let tc = Vector3::from(f.camera.translation) - rc * tt;
        cameras.push(Camera {
            rotation: arr3(&rc),
            translation: [tc.x, tc.y, tc.z],
            ..f.camera.clone()
        });
        let ang = Rotation3::from_matrix_unchecked(*r).scaled_axis().norm();
        corrections.push((ang.to_degrees(), t.norm().max(tt.norm())));
    }
    Ok(PoseRefineResult {
        cameras,
        corrections,
    })
}

// ------------------------------------------------------------------ fotometrik

fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    let n = (2 * r + 1) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for dx in -(r as isize)..=(r as isize) {
                let xx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                s += src[y * w + xx];
            }
            tmp[y * w + x] = s / n;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut s = 0.0;
            for dy in -(r as isize)..=(r as isize) {
                let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                s += tmp[yy * w + x];
            }
            out[y * w + x] = s / n;
        }
    }
    out
}

/// Yerel kontrast normalizasyonu: `(I − ortalama) / sqrt(varyans + ε)`; aydınlatma ofsetine/
/// kazancına duyarsız. Ayrıca doku gücü ağırlığı `var / (var + ε)` döner.
fn normalize_image(img: &[f32], w: usize, h: usize, window: usize) -> (Vec<f32>, Vec<f32>) {
    let r = (window / 2).max(1);
    let m = box_blur(img, w, h, r);
    let sq: Vec<f32> = img.iter().map(|v| v * v).collect();
    let m2 = box_blur(&sq, w, h, r);
    let eps = 4e-4f32;
    let mut out = vec![0.0f32; w * h];
    let mut wt = vec![0.0f32; w * h];
    for i in 0..w * h {
        let var = (m2[i] - m[i] * m[i]).max(0.0);
        out[i] = (img[i] - m[i]) / (var + eps).sqrt();
        wt[i] = var / (var + eps);
    }
    (out, wt)
}

fn bilinear(img: &[f32], w: usize, h: usize, u: f64, v: f64) -> Option<f64> {
    let (gx, gy) = (u - 0.5, v - 0.5);
    if !(gx >= 0.0 && gy >= 0.0) {
        return None;
    }
    let (x0, y0) = (gx as usize, gy as usize);
    if x0 + 1 >= w || y0 + 1 >= h {
        return None;
    }
    let (fu, fv) = (gx - x0 as f64, gy - y0 as f64);
    let a = |x: usize, y: usize| f64::from(img[y * w + x]);
    Some(
        (a(x0, y0) * (1.0 - fu) + a(x0 + 1, y0) * fu) * (1.0 - fv)
            + (a(x0, y0 + 1) * (1.0 - fu) + a(x0 + 1, y0 + 1) * fu) * fv,
    )
}

fn gradients(img: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let mut gx = vec![0.0f32; w * h];
    let mut gy = vec![0.0f32; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            gx[y * w + x] = 0.5 * (img[y * w + x + 1] - img[y * w + x - 1]);
            gy[y * w + x] = 0.5 * (img[(y + 1) * w + x] - img[(y - 1) * w + x]);
        }
    }
    (gx, gy)
}

struct PhotoSample {
    world: [f64; 3],
    weight: f64,
    /// Komşu başına hedef değer (görünürse).
    targets: Vec<f64>,
}

/// Kamera pozunu, öncül yüzey üzerinden komşu karelere fotometrik hizalayarak iyileştirir.
///
/// Her kare için öncül yüzeyin o karede görünen noktaları örneklenir; her nokta komşu karelere
/// izdüşürülüp (öncül derinlik tamponuyla görünürlük denetimi) yerel-kontrast-normalize
/// görüntüden hedef değer alınır. Karenin kamerası (komşular sabit) bu noktaların kendi
/// görüntüsündeki izdüşümünün hedeflerle farkını Huber'li Gauss-Newton ile en aza indirir
/// (kamera çerçevesinde 6 serbestlik; analitik Jacobian). Kareler Gauss-Seidel biçiminde
/// `photo_sweeps` kez gezilir. Geometri öncüle sabitlendiği için poz kayması öncüle göre çapalıdır
/// (ortak kayma olmaz); öncül hatası (~1 mm) pozda ~0.1 px düzeyinde sapma bırakabilir.
///
/// `images`: `0..1` gri, kamera boyutunda. Hatalar: görüntü/kamera uyuşmazlığı, boş öncül.
pub fn refine_poses_photometric(
    images: &[&[f32]],
    cameras: &[Camera],
    prior: &TriMesh,
    cfg: &PoseRefineConfig,
) -> Result<PoseRefineResult, RefineError> {
    if cameras.is_empty() || images.len() != cameras.len() {
        return Err(RefineError::NoViews);
    }
    for c in cameras {
        c.validate()?;
    }
    for (c, im) in cameras.iter().zip(images) {
        if im.len() != c.width as usize * c.height as usize {
            return Err(RefineError::InvalidConfig(
                "görüntü uzunluğu kamera boyutuyla uyuşmuyor",
            ));
        }
    }
    let pivot = pivot_of(prior)?;
    let n = cameras.len();
    let prep: Vec<(Vec<f32>, Vec<f32>)> = cameras
        .iter()
        .zip(images)
        .map(|(c, im)| normalize_image(im, c.width as usize, c.height as usize, cfg.photo_window))
        .collect();
    let grads: Vec<(Vec<f32>, Vec<f32>)> = cameras
        .iter()
        .zip(&prep)
        .map(|(c, (im, _))| gradients(im, c.width as usize, c.height as usize))
        .collect();
    let opts = RenderOptions {
        want_normals: true,
        want_uv: false,
        ..RenderOptions::default()
    };
    let mut cams: Vec<Camera> = cameras.to_vec();
    // Öncül derinlik tamponları kare başına bir kez (poz değişimi küçük; görünürlük için yeter).
    let renders = cameras
        .iter()
        .map(|c| CpuRenderer.render(prior, c, &opts))
        .collect::<Result<Vec<_>, _>>()?;
    let frames_dummy: Vec<StereoFrame> = cameras
        .iter()
        .zip(images)
        .map(|(c, i)| StereoFrame {
            camera: c.clone(),
            image: i,
        })
        .collect();
    let nbrs: Vec<Vec<usize>> = (0..n)
        .map(|k| select_neighbors(&frames_dummy, k, cfg.photo_neighbors, pivot))
        .collect();
    let stride = cfg.photo_stride.max(1);
    for _ in 0..cfg.photo_sweeps.max(1) {
        for k in 0..n {
            if nbrs[k].is_empty() {
                continue;
            }
            let cam_k = cams[k].clone();
            let (w, h) = (cam_k.width as usize, cam_k.height as usize);
            let rk = mat3(&cam_k.rotation);
            let tk = Vector3::from(cam_k.translation);
            // Örnekler: k karesinde görünen, yeterince karşıdan bakılan öncül noktaları.
            let mut samples: Vec<PhotoSample> = Vec::new();
            let out = &renders[k];
            let normals = out.normal.as_ref();
            for y in (0..h).step_by(stride) {
                for x in (0..w).step_by(stride) {
                    let idx = y * w + x;
                    let z = f64::from(out.depth[idx]);
                    if !(z.is_finite() && z > 0.0) {
                        continue;
                    }
                    if let Some(nm) = normals
                        && f64::from(-nm[idx][2]) < 0.3
                    {
                        continue;
                    }
                    let wt = f64::from(prep[k].1[idx]);
                    if wt < 0.2 {
                        continue;
                    }
                    let pc = Vector3::new(
                        (x as f64 + 0.5 - cam_k.cx) / cam_k.fx * z,
                        (y as f64 + 0.5 - cam_k.cy) / cam_k.fy * z,
                        z,
                    );
                    let p = rk.transpose() * (pc - tk);
                    let world = [p.x, p.y, p.z];
                    let mut targets = Vec::new();
                    for &nb in &nbrs[k] {
                        let cn = &cams[nb];
                        let Some((pix, zn)) = cn.project(world) else {
                            targets.push(f64::NAN);
                            continue;
                        };
                        let (nw, nh) = (cn.width as usize, cn.height as usize);
                        let (xi, yi) = (pix[0].floor(), pix[1].floor());
                        if !(xi >= 0.0 && yi >= 0.0 && (xi as usize) < nw && (yi as usize) < nh) {
                            targets.push(f64::NAN);
                            continue;
                        }
                        let bd = f64::from(renders[nb].depth[yi as usize * nw + xi as usize]);
                        if !(bd.is_finite() && (bd - zn).abs() <= cfg.photo_depth_eps_m) {
                            targets.push(f64::NAN);
                            continue;
                        }
                        targets.push(
                            bilinear(&prep[nb].0, nw, nh, pix[0], pix[1]).unwrap_or(f64::NAN),
                        );
                    }
                    if targets.iter().any(|t| t.is_finite()) {
                        samples.push(PhotoSample {
                            world,
                            weight: wt,
                            targets,
                        });
                    }
                }
            }
            if samples.len() < 50 {
                continue;
            }
            let (img, (gx, gy)) = (&prep[k].0, &grads[k]);
            let mut cur = cam_k.clone();
            for _ in 0..cfg.photo_iters.max(1) {
                let r = mat3(&cur.rotation);
                let t = Vector3::from(cur.translation);
                let mut a = Matrix6::<f64>::zeros();
                let mut b = Vector6::<f64>::zeros();
                let mut cnt = 0usize;
                for s in &samples {
                    let xc = r * Vector3::from(s.world) + t;
                    if xc.z <= 1e-6 {
                        continue;
                    }
                    let (u, v) = (cur.fx * xc.x / xc.z + cur.cx, cur.fy * xc.y / xc.z + cur.cy);
                    let Some(iv) = bilinear(img, w, h, u, v) else {
                        continue;
                    };
                    let (Some(gu), Some(gv)) = (bilinear(gx, w, h, u, v), bilinear(gy, w, h, u, v))
                    else {
                        continue;
                    };
                    // dpix/dx_c
                    let du = Vector3::new(cur.fx / xc.z, 0.0, -cur.fx * xc.x / (xc.z * xc.z));
                    let dv = Vector3::new(0.0, cur.fy / xc.z, -cur.fy * xc.y / (xc.z * xc.z));
                    let gj = gu * du + gv * dv; // 1×3 : ∂I/∂x_c
                    // ∂x_c/∂w = −[x_c]× ⇒ ∂I/∂w = gjᵀ(−[x_c]×) = −(gj × ... ) = x_c × gj
                    let jw = xc.cross(&gj);
                    let j = Vector6::new(jw.x, jw.y, jw.z, gj.x, gj.y, gj.z);
                    for &tg in &s.targets {
                        if !tg.is_finite() {
                            continue;
                        }
                        let res = iv - tg;
                        let hw = if res.abs() <= 1.0 {
                            1.0
                        } else {
                            1.0 / res.abs()
                        };
                        let wgt = hw * s.weight;
                        a += wgt * j * j.transpose();
                        b += wgt * res * j;
                        cnt += 1;
                    }
                }
                if cnt < 100 {
                    break;
                }
                // Girdi pozuna göre zayıf Gauss öncülü (gürültü varyansı ~ 0.5 normalize birim²).
                let rin = mat3(&cameras[k].rotation);
                let tin = Vector3::from(cameras[k].translation);
                let w_tot = Rotation3::from_matrix_unchecked(r * rin.transpose()).scaled_axis();
                let tau_tot = t - Rotation3::from_scaled_axis(w_tot).matrix() * tin;
                let (pw, pt) = (
                    0.5 / cfg.photo_prior_rot_deg.to_radians().powi(2),
                    0.5 / cfg.photo_prior_trans_m.powi(2),
                );
                for q in 0..3 {
                    a[(q, q)] += pw;
                    a[(q + 3, q + 3)] += pt;
                    b[q] += pw * w_tot[q];
                    b[q + 3] += pt * tau_tot[q];
                }
                for q in 0..6 {
                    a[(q, q)] += 1e-3 * a[(q, q)].max(1e-9);
                }
                let Some(x) = a.cholesky().map(|ch| ch.solve(&(-b))) else {
                    break;
                };
                let dr = *Rotation3::from_scaled_axis(Vector3::new(x[0], x[1], x[2])).matrix();
                let rn = dr * r;
                let tn = dr * t + Vector3::new(x[3], x[4], x[5]);
                cur = Camera {
                    rotation: arr3(&rn),
                    translation: [tn.x, tn.y, tn.z],
                    ..cur
                };
                if x.fixed_rows::<3>(0).norm() < 1e-6 && x.fixed_rows::<3>(3).norm() < 1e-6 {
                    break;
                }
            }
            cams[k] = cur;
        }
    }
    let corrections = cams
        .iter()
        .zip(cameras)
        .map(|(a, b)| {
            let rel = mat3(&a.rotation) * mat3(&b.rotation).transpose();
            let ang = Rotation3::from_matrix_unchecked(rel).scaled_axis().norm();
            let (ca, cb) = (a.camera_center(), b.camera_center());
            let d = (0..3).map(|i| (ca[i] - cb[i]).powi(2)).sum::<f64>().sqrt();
            (ang.to_degrees(), d)
        })
        .collect();
    Ok(PoseRefineResult {
        cameras: cams,
        corrections,
    })
}

/// Görünürlük ağırlığı ayarları (Sorun B).
#[derive(Debug, Clone)]
pub struct VisibilityConfig {
    /// Açık/kapalı; varsayılan açık.
    pub enabled: bool,
    /// Köşe için gereken toplam görüş puanı (kare başına 0..1); varsayılan 2.
    pub min_views: f64,
    /// Bakış açısı puanı: yüzey normali ile kameraya yön arasındaki açı bunun altında tam puan
    /// (derece); varsayılan 50.
    pub full_angle_deg: f64,
    /// Bu açının üstünde puan 0 (derece); varsayılan 80.
    pub max_angle_deg: f64,
    /// Derinlik tamponu karşılaştırma toleransı (metre); varsayılan 4 mm.
    pub depth_eps_m: f32,
    /// Derinlik desteği toleransı (metre); varsayılan 5 mm.
    pub support_tol_m: f64,
    /// Difüzyondan sonra ağırlık bu eşiğin altında 0'a, üstünde doğrusal 1'e kırpılır
    /// (`(w − ramp_lo)/(1 − ramp_lo)`); kapsama kenarındaki zayıf gözlemleri bastırır; varsayılan 0.8.
    pub ramp_lo: f64,
    /// Ağ üzerinde difüzyon adımı; varsayılan 8.
    pub diffuse_iters: usize,
}

impl Default for VisibilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_views: 2.0,
            full_angle_deg: 50.0,
            max_angle_deg: 80.0,
            depth_eps_m: 0.004,
            support_tol_m: 0.005,
            ramp_lo: 0.8,
            diffuse_iters: 8,
        }
    }
}

/// Köşe izdüşümünün 3×3 piksel komşuluğunda köşeye `tol` içinde derinlik var mı.
fn has_depth_support(cam: &Camera, map: &DepthMap, p: [f64; 3], tol: f64) -> bool {
    let Some((pix, z)) = cam.project(p) else {
        return false;
    };
    let (w, h) = (cam.width as isize, cam.height as isize);
    let (x0, y0) = (pix[0].floor() as isize, pix[1].floor() as isize);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (x, y) = (x0 + dx, y0 + dy);
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let d = f64::from(map.depth[(y * w + x) as usize]);
            if d.is_finite() && (d - z).abs() <= tol {
                return true;
            }
        }
    }
    false
}

/// Köşe başına gözlem ağırlığı `w ∈ [0, 1]`: kameralardan görünürlük (render) × bakış açısı
/// puanı (× `depth_maps` verilirse köşenin 3×3 piksel komşuluğunda `support_tol_m` içinde
/// geçerli derinlik varlığı) toplamı `min_views`'e göre kırpılır, sonra ağda difüzyonla yumuşatılır.
pub fn observation_weights(
    mesh: &TriMesh,
    cameras: &[Camera],
    depth_maps: Option<&[DepthMap]>,
    cfg: &VisibilityConfig,
) -> Result<Vec<f64>, RefineError> {
    let n = mesh.positions.len();
    let normals = mesh.compute_vertex_normals();
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    let (c_full, c_max) = (
        cfg.full_angle_deg.to_radians().cos(),
        cfg.max_angle_deg.to_radians().cos(),
    );
    let mut score = vec![0.0f64; n];
    if let Some(m) = depth_maps
        && m.len() != cameras.len()
    {
        return Err(RefineError::InvalidConfig(
            "derinlik haritası sayısı kamera sayısıyla uyuşmuyor",
        ));
    }
    for (ci, cam) in cameras.iter().enumerate() {
        let out = CpuRenderer.render(mesh, cam, &opts)?;
        let vis = out.visible_vertices(mesh, cam, cfg.depth_eps_m);
        let ctr = cam.camera_center();
        for v in 0..n {
            if !vis[v] {
                continue;
            }
            let p = mesh.positions[v];
            if let Some(m) = depth_maps
                && !has_depth_support(cam, &m[ci], p, cfg.support_tol_m)
            {
                continue;
            }
            let d = [ctr[0] - p[0], ctr[1] - p[1], ctr[2] - p[2]];
            let dn = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if dn < 1e-9 {
                continue;
            }
            let cos = (d[0] * normals[v][0] + d[1] * normals[v][1] + d[2] * normals[v][2]) / dn;
            score[v] += ((cos - c_max) / (c_full - c_max)).clamp(0.0, 1.0);
        }
    }
    let mut w: Vec<f64> = score
        .iter()
        .map(|s| (s / cfg.min_views.max(1e-9)).clamp(0.0, 1.0))
        .collect();
    let nb = mesh.vertex_neighbors();
    let mut next = w.clone();
    for _ in 0..cfg.diffuse_iters {
        for v in 0..n {
            if nb[v].is_empty() {
                next[v] = w[v];
                continue;
            }
            let avg: f64 = nb[v].iter().map(|&u| w[u as usize]).sum::<f64>() / nb[v].len() as f64;
            next[v] = 0.5 * w[v] + 0.5 * avg;
        }
        std::mem::swap(&mut w, &mut next);
    }
    for x in w.iter_mut() {
        *x = ((*x - cfg.ramp_lo) / (1.0 - cfg.ramp_lo).max(1e-9)).clamp(0.0, 1.0);
    }
    Ok(w)
}

/// `prior + w · (registered − prior)` (köşe sırası korunur).
pub fn blend_with_prior(prior: &[[f64; 3]], registered: &[[f64; 3]], w: &[f64]) -> Vec<[f64; 3]> {
    prior
        .iter()
        .zip(registered)
        .zip(w)
        .map(|((p, r), &wi)| std::array::from_fn(|a| p[a] + wi * (r[a] - p[a])))
        .collect()
}

/// [`reconstruct_from_images_refined`] çıktısı.
#[derive(Debug, Clone)]
pub struct RefinedRecon {
    /// Rekonstrüksiyon (görünürlük karışımı açıksa `registered` karışmış köşelerdir).
    pub result: ReconResult,
    /// Kare başı derinlik haritaları (son, sıkı süzgeçli).
    pub maps: Vec<DepthMap>,
    /// Son kameralar (poz iyileştirme kapalıysa girdiyle aynı).
    pub cameras: Vec<Camera>,
    /// Gerçekten uygulanan poz düzeltme turu sayısı.
    pub pose_rounds_applied: usize,
    /// Köşe gözlem ağırlığı; görünürlük kapalıysa boş.
    pub observation_weight: Vec<f64>,
}

/// İlerleme ve iptal kancaları; ilerleme birim sayacıyla monoton artar.
pub(crate) struct Hooks<'a> {
    progress: &'a dyn Fn(f32),
    stop: &'a dyn Fn() -> bool,
    done: std::cell::Cell<usize>,
    total: usize,
}

impl<'a> Hooks<'a> {
    pub(crate) fn new(progress: &'a dyn Fn(f32), stop: &'a dyn Fn() -> bool, total: usize) -> Self {
        Self {
            progress,
            stop,
            done: std::cell::Cell::new(0),
            total: total.max(1),
        }
    }

    /// İptal istendiyse [`RefineError::Cancelled`] döner.
    pub(crate) fn check(&self) -> Result<(), RefineError> {
        if (self.stop)() {
            Err(RefineError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Bir iş birimi tamamlandı: ilerleme (en çok 1.0) bildirilir.
    pub(crate) fn tick(&self) {
        self.done.set(self.done.get() + 1);
        (self.progress)((self.done.get() as f32 / self.total as f32).min(1.0));
    }
}

fn stereo_pass(
    est: &dyn DepthEstimator,
    images: &[&[f32]],
    cams: &[Camera],
    prior: &TriMesh,
    stereo: &StereoConfig,
    relaxed: Option<&StereoConfig>,
    hooks: &Hooks,
) -> Result<(Vec<DepthMap>, Option<Vec<DepthMap>>), RefineError> {
    let frames: Vec<StereoFrame> = cams
        .iter()
        .zip(images)
        .map(|(c, i)| StereoFrame {
            camera: c.clone(),
            image: i,
        })
        .collect();
    validate_config(stereo)?;
    validate_frames(&frames)?;
    let pivot = pivot_of(prior)?;
    let nbrs: Vec<Vec<usize>> = (0..frames.len())
        .map(|r| select_neighbors(&frames, r, stereo.neighbors, pivot))
        .collect();
    if let Some(r) = nbrs.iter().position(|n| n.is_empty()) {
        return Err(RefineError::NoNeighbors { reference: r });
    }
    let mut raw = Vec::with_capacity(frames.len());
    for r in 0..frames.len() {
        hooks.check()?;
        raw.push(est.estimate(&frames, r, prior, stereo)?);
        hooks.tick();
    }
    hooks.check()?;
    let strict = consistency_filter(&frames, &raw, &nbrs, stereo)?;
    let rel = relaxed
        .map(|rc| consistency_filter(&frames, &raw, &nbrs, rc))
        .transpose()?;
    Ok((strict, rel))
}

fn recon_frames<'a>(cams: &[Camera], maps: &'a [DepthMap]) -> Vec<ReconFrame<'a>> {
    cams.iter()
        .zip(maps)
        .map(|(c, m)| ReconFrame {
            camera: c.clone(),
            depth: &m.depth,
            confidence: Some(&m.confidence),
        })
        .collect()
}

/// Görüntülerden başlayan, poz iyileştirmeli ve görünürlük karışımlı boru hattı.
///
/// `stereo_prior` derinlik öncülüdür, `template_fit` kayıt şablonu ve TSDF kutusudur
/// (video hattında ikisi aynıdır). Tur: stereo (yalnız bu tur için gevşek süzgeçli ikinci
/// harita da üretilir) → füzyon → [`refine_poses_to_fusion`] (`fusion_iters` kez; derinlikler
/// sabit, kameralar değişir) → kameralar değiştiyse yeniden stereo. Düzeltmeler eşiğin altına
/// inince kameralar değiştirilmez ve haritalar yeniden kullanılır. Sonda sıkı süzgeçli
/// haritalarla füzyon + NICP, ardından açıksa `prior + w·(nicp − prior)` karışımı.
#[allow(clippy::too_many_arguments)]
pub fn reconstruct_from_images_refined(
    estimator: &dyn DepthEstimator,
    stereo_prior: &TriMesh,
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[StereoFrame],
    stereo: &StereoConfig,
    recon: &ReconConfig,
    pose: &PoseRefineConfig,
    vis: &VisibilityConfig,
) -> Result<RefinedRecon, RefineError> {
    let hooks = Hooks::new(&|_| {}, &|| false, 1);
    reconstruct_refined_hooked(
        estimator,
        stereo_prior,
        template_fit,
        landmarks,
        frames,
        stereo,
        recon,
        pose,
        vis,
        &hooks,
    )
}

/// [`reconstruct_from_images_refined`] gövdesi; kare başı ilerleme ve iptal kontrolüyle.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reconstruct_refined_hooked(
    estimator: &dyn DepthEstimator,
    stereo_prior: &TriMesh,
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[StereoFrame],
    stereo: &StereoConfig,
    recon: &ReconConfig,
    pose: &PoseRefineConfig,
    vis: &VisibilityConfig,
    hooks: &Hooks,
) -> Result<RefinedRecon, RefineError> {
    validate_frames(frames)?;
    let images: Vec<&[f32]> = frames.iter().map(|f| f.image).collect();
    let mut cams: Vec<Camera> = frames.iter().map(|f| f.camera.clone()).collect();
    let mut relaxed = stereo.clone();
    relaxed.consistency_px *= pose.relax_factor.max(1.0);
    relaxed.consistency_rel *= pose.relax_factor.max(1.0);
    relaxed.min_consistent = 1;

    let mut applied = 0usize;
    if pose.enabled && pose.mode == PoseRefineMode::Photometric {
        cams = refine_poses_photometric(&images, &cams, stereo_prior, pose)?.cameras;
        applied = 1;
    }
    let fusion_mode = pose.enabled && pose.mode == PoseRefineMode::FusionIcp;
    let (mut strict, mut rel) = stereo_pass(
        estimator,
        &images,
        &cams,
        stereo_prior,
        stereo,
        fusion_mode.then_some(&relaxed),
        hooks,
    )?;
    if fusion_mode {
        'rounds: for _ in 0..pose.rounds {
            let rel_maps = rel.as_ref().ok_or(RefineError::NoViews)?;
            let mut changed = false;
            for _ in 0..pose.fusion_iters.max(1) {
                hooks.check()?;
                let rf = recon_frames(&cams, rel_maps);
                let fused = match fuse_to_mesh(template_fit, &rf, recon) {
                    Ok(m) => m,
                    Err(RefineError::EmptyReconstruction) => break 'rounds,
                    Err(e) => return Err(e),
                };
                let res = refine_poses_to_fusion(&fused, &rf, pose)?;
                let max_deg = res.corrections.iter().map(|c| c.0).fold(0.0, f64::max);
                let max_m = res.corrections.iter().map(|c| c.1).fold(0.0, f64::max);
                if max_deg < pose.converge_deg && max_m < pose.converge_m {
                    break;
                }
                cams = res.cameras;
                changed = true;
            }
            if !changed {
                break;
            }
            applied += 1;
            let (s, r) = stereo_pass(
                estimator,
                &images,
                &cams,
                stereo_prior,
                stereo,
                Some(&relaxed),
                hooks,
            )?;
            strict = s;
            rel = r;
        }
    }
    hooks.check()?;
    let rf = recon_frames(&cams, &strict);
    let mut result = {
        let fused = fuse_to_mesh(template_fit, &rf, recon)?;
        hooks.tick();
        hooks.check()?;
        let res = nicp(template_fit, &fused, landmarks, &recon.nicp)?;
        hooks.tick();
        ReconResult {
            fused,
            registered: res.vertices,
            nicp_rms_m: res.residual_rms,
            nicp_inlier_ratio: res.inlier_ratio,
        }
    };
    let mut observation_weight = Vec::new();
    if vis.enabled {
        let reg_mesh = TriMesh::new(result.registered.clone(), template_fit.faces.clone())?;
        let w = observation_weights(&reg_mesh, &cams, Some(&strict), vis)?;
        result.registered = blend_with_prior(&template_fit.positions, &result.registered, &w);
        observation_weight = w;
    }
    Ok(RefinedRecon {
        result,
        maps: strict,
        cameras: cams,
        pose_rounds_applied: applied,
        observation_weight,
    })
}
