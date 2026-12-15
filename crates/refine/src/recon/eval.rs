//! Değerlendirme ve ablasyon düzeneği (ADR 0004 riski: kayıt sonuçları öncüle
//! yaslanıp videonun katkısını gizleyebilir).
//!
//! Dört kol aynı sentetik video ve kameralarla çalışır:
//! - [`AblationArm::PriorOnly`]: `template_fit` doğrudan gerçeğe karşı ("tek foto fit" vekili).
//! - [`AblationArm::VideoWithPrior`]: [`reconstruct_video`] normal.
//! - [`AblationArm::VideoNoPrior`]: stereo öncülü, `template_fit` sınır kutusuna oturan
//!   elipsoiddir (şablon şekli sızmaz; yalnız boyut/konum bilinir) ve band geniştir;
//!   NICP yine `template_fit`'ten başlar, derinlik ise tamamen videodan gelir. Elipsoid,
//!   "öncül yok" ile "bilgili öncül" arasında en az bilgi taşıyan makul yüzeydir (sınır
//!   kutusu olmadan stereo band/konum veremez).
//! - [`AblationArm::VideoWithPriorPoseNoise`]: normal kol + kamera pozlarına seed'li
//!   bozulma (duyarlılık).

use std::time::Instant;

use naso_mesh::TriMesh;
use naso_mesh::registration::ClosestPointIndex;
use naso_render::Camera;

use crate::error::RefineError;
use crate::recon::input::rotate_gray;
use crate::recon::pose::{FrameFlag, FramePose};
use crate::recon::stereo::DepthEstimator;
use crate::recon::synth::SyntheticVideo;
use crate::recon::video::{VideoFrameInput, VideoReconConfig, reconstruct_video};

/// Yüzey hatası özeti (metre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceError {
    /// Karekök ortalama kare hata.
    pub rms_m: f64,
    /// 95. yüzdelik.
    pub p95_m: f64,
    /// En büyük hata.
    pub max_m: f64,
}

impl SurfaceError {
    /// Maskede köşe yoksa kullanılan değer (NaN).
    pub const EMPTY: SurfaceError = SurfaceError {
        rms_m: f64::NAN,
        p95_m: f64::NAN,
        max_m: f64::NAN,
    };
}

/// `registered` köşelerinin `truth` yüzeyine en yakın nokta uzaklıklarının özeti.
///
/// `mask` verilirse yalnız `true` köşeler sayılır (uzunluğu `registered` ile aynı olmalı,
/// aksi hâlde fazla/eksik kısım yok sayılır). Sayılan köşe yoksa [`SurfaceError::EMPTY`].
pub fn surface_error(
    registered: &[[f64; 3]],
    truth: &TriMesh,
    mask: Option<&[bool]>,
) -> SurfaceError {
    let index = ClosestPointIndex::new(truth);
    let mut d: Vec<f64> = registered
        .iter()
        .enumerate()
        .filter(|(i, _)| mask.is_none_or(|m| m.get(*i).copied().unwrap_or(false)))
        .filter_map(|(_, &p)| index.closest(p).map(|h| h.distance))
        .collect();
    if d.is_empty() {
        return SurfaceError::EMPTY;
    }
    d.sort_by(|a, b| a.total_cmp(b));
    let n = d.len();
    let rms = (d.iter().map(|x| x * x).sum::<f64>() / n as f64).sqrt();
    let k = ((0.95 * n as f64).ceil() as usize).clamp(1, n) - 1;
    SurfaceError {
        rms_m: rms,
        p95_m: d[k],
        max_m: d[n - 1],
    }
}

/// Burun bölgesi maskesi: `mesh`'in en öndeki (maks. z) köşesine `radius_m` içindeki köşeler.
pub fn nose_mask(mesh: &TriMesh, radius_m: f64) -> Vec<bool> {
    let Some(tip) = mesh
        .positions
        .iter()
        .max_by(|a, b| a[2].total_cmp(&b[2]))
        .copied()
    else {
        return Vec::new();
    };
    mesh.positions
        .iter()
        .map(|p| {
            let d2: f64 = (0..3).map(|a| (p[a] - tip[a]).powi(2)).sum();
            d2 <= radius_m * radius_m
        })
        .collect()
}

/// `mesh` sınır kutusuna oturan elipsoid (UV küre; dışa bakan yüzler).
pub fn bbox_ellipsoid(mesh: &TriMesh, n_lon: usize, n_lat: usize) -> Result<TriMesh, RefineError> {
    let (lo, hi) = mesh
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("şablon boş"))?;
    let c: [f64; 3] = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
    let r: [f64; 3] = std::array::from_fn(|a| 0.5 * (hi[a] - lo[a]));
    let (n_lon, n_lat) = (n_lon.max(3), n_lat.max(2));
    let mut pos = vec![[c[0], c[1] + r[1], c[2]]];
    for i in 1..n_lat {
        let th = std::f64::consts::PI * i as f64 / n_lat as f64;
        for j in 0..n_lon {
            let ph = 2.0 * std::f64::consts::PI * j as f64 / n_lon as f64;
            pos.push([
                c[0] + r[0] * th.sin() * ph.cos(),
                c[1] + r[1] * th.cos(),
                c[2] + r[2] * th.sin() * ph.sin(),
            ]);
        }
    }
    pos.push([c[0], c[1] - r[1], c[2]]);
    let south = (pos.len() - 1) as u32;
    let ring = |i: usize, j: usize| (1 + (i - 1) * n_lon + j % n_lon) as u32;
    let mut faces = Vec::new();
    for j in 0..n_lon {
        faces.push([0, ring(1, j + 1), ring(1, j)]);
        faces.push([south, ring(n_lat - 1, j), ring(n_lat - 1, j + 1)]);
    }
    for i in 1..n_lat - 1 {
        for j in 0..n_lon {
            let (a, b, c2, d) = (
                ring(i, j),
                ring(i, j + 1),
                ring(i + 1, j),
                ring(i + 1, j + 1),
            );
            faces.push([a, b, c2]);
            faces.push([b, d, c2]);
        }
    }
    // Yön kontrolü: ilk yüzün normali merkezden dışa bakmalı; değilse hepsini çevir.
    let f0 = faces[0];
    let (p0, p1, p2) = (
        pos[f0[0] as usize],
        pos[f0[1] as usize],
        pos[f0[2] as usize],
    );
    let u: [f64; 3] = std::array::from_fn(|a| p1[a] - p0[a]);
    let v: [f64; 3] = std::array::from_fn(|a| p2[a] - p0[a]);
    let nrm = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let out: f64 = (0..3).map(|a| nrm[a] * (p0[a] - c[a])).sum();
    if out < 0.0 {
        for f in faces.iter_mut() {
            f.swap(1, 2);
        }
    }
    Ok(TriMesh::new(pos, faces)?)
}

/// Ablasyon kolu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AblationArm {
    /// Yalnız `template_fit` (video yok).
    PriorOnly,
    /// Video, stereo öncülü = `template_fit`.
    VideoWithPrior,
    /// Video, stereo öncülü = sınır kutusu elipsoidi, geniş band.
    VideoNoPrior,
    /// `VideoWithPrior` + seed'li kamera pozu gürültüsü.
    VideoWithPriorPoseNoise,
}

impl AblationArm {
    /// Tablo için kısa ad.
    pub fn name(self) -> &'static str {
        match self {
            Self::PriorOnly => "PriorOnly",
            Self::VideoWithPrior => "VideoWithPrior",
            Self::VideoNoPrior => "VideoNoPrior",
            Self::VideoWithPriorPoseNoise => "VideoWithPrior+PoseNoise",
        }
    }
}

/// Ablasyon ayarları.
#[derive(Debug, Clone)]
pub struct AblationConfig {
    /// Normal video kolu ayarları (öncüllü ve pozlu kollar bundan türer).
    pub video: VideoReconConfig,
    /// `VideoNoPrior` stereo bandı yarı aralığı (metre); varsayılan 0.04.
    pub no_prior_band_m: f64,
    /// `VideoNoPrior` ofset adımı (metre); varsayılan 0.001.
    pub no_prior_step_m: f64,
    /// Burun maskesi yarıçapı (metre); varsayılan 0.025.
    pub nose_radius_m: f64,
    /// Ön yüz maskesi eşiği: köşe `z > front_z_m` (metre); varsayılan 0.03.
    pub front_z_m: f64,
    /// Poz gürültüsü kolunu da çalıştır; varsayılan true.
    pub pose_noise_arm: bool,
    /// Poz gürültüsü rotasyon std (derece), EKSEN başına; varsayılan 0.075
    /// (3 eksen toplam büyüklük ≈ 0.13°, paket 4 ölçümü).
    pub pose_noise_deg: f64,
    /// Poz gürültüsü kamera merkezi std (mm), EKSEN başına; varsayılan 0.58
    /// (toplam büyüklük ≈ 1 mm).
    pub pose_noise_mm: f64,
    /// Gürültü tohumu; varsayılan 11.
    pub noise_seed: u64,
}

impl Default for AblationConfig {
    fn default() -> Self {
        Self {
            video: VideoReconConfig::default(),
            no_prior_band_m: 0.04,
            no_prior_step_m: 0.001,
            nose_radius_m: 0.025,
            front_z_m: 0.03,
            pose_noise_arm: true,
            pose_noise_deg: 0.075,
            pose_noise_mm: 0.58,
            noise_seed: 11,
        }
    }
}

/// Bir kolun sonucu.
#[derive(Debug, Clone)]
pub struct ArmReport {
    /// Kol.
    pub arm: AblationArm,
    /// Tüm yüz hatası.
    pub all: SurfaceError,
    /// Burun bölgesi hatası.
    pub nose: SurfaceError,
    /// Ön yüz (kameraların gördüğü, `z > front_z_m`) hatası. Görünmeyen arka köşelerde
    /// öncül gerçekle birebir olduğundan "tüm yüz" ölçüsü videoyu haksız cezalandırır.
    pub front: SurfaceError,
    /// Kullanılan kare sayısı (`PriorOnly` için 0).
    pub frames_used: usize,
    /// Süre (saniye).
    pub seconds: f64,
}

/// Ablasyon raporu (kol sırası: PriorOnly, VideoWithPrior, VideoNoPrior, [PoseNoise]).
#[derive(Debug, Clone)]
pub struct AblationReport {
    /// Kol raporları.
    pub arms: Vec<ArmReport>,
}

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
        (-2.0 * self.unit().ln()).sqrt() * (2.0 * std::f64::consts::PI * self.unit()).cos()
    }
}

/// Kamerayı seed'li rastgele küçük dönüş (`rot_deg` std) ve merkez kayması (`mm` std) ile bozar.
fn perturb_camera(cam: &Camera, rng: &mut Lcg, rot_deg: f64, center_mm: f64) -> Camera {
    let w: [f64; 3] = std::array::from_fn(|_| rng.gauss() * rot_deg.to_radians());
    let th = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
    // Rodrigues: dR = I + sinθ K + (1-cosθ) K²
    let k: [f64; 3] = if th > 1e-15 {
        [w[0] / th, w[1] / th, w[2] / th]
    } else {
        [0.0, 0.0, 1.0]
    };
    let kx = [[0.0, -k[2], k[1]], [k[2], 0.0, -k[0]], [-k[1], k[0], 0.0]];
    let (s, c) = th.sin_cos();
    let mut dr = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let kk: f64 = (0..3).map(|m| kx[i][m] * kx[m][j]).sum();
            dr[i][j] = f64::from(u8::from(i == j)) + s * kx[i][j] + (1.0 - c) * kk;
        }
    }
    let r = &cam.rotation;
    let rn: [[f64; 3]; 3] =
        std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|m| dr[i][m] * r[m][j]).sum()));
    let mut ctr = cam.camera_center();
    for v in ctr.iter_mut() {
        *v += rng.gauss() * center_mm * 1e-3;
    }
    let t: [f64; 3] = std::array::from_fn(|i| -(0..3).map(|j| rn[i][j] * ctr[j]).sum::<f64>());
    Camera {
        rotation: rn,
        translation: t,
        ..cam.clone()
    }
}

/// Kameraları ablasyondaki poz gürültüsüyle (aynı tohum → aynı dizi) bozar; teşhis/test için.
pub fn perturb_cameras(cams: &[Camera], seed: u64, rot_deg: f64, center_mm: f64) -> Vec<Camera> {
    let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5851_F42D);
    cams.iter()
        .map(|c| perturb_camera(c, &mut rng, rot_deg, center_mm))
        .collect()
}

fn ok_pose(camera: Camera) -> FramePose {
    FramePose {
        camera,
        landmark_rms_px: 0.0,
        expression: Vec::new(),
        flag: FrameFlag::Ok,
    }
}

fn inputs<'a>(images: &'a [Vec<f32>], poses: &'a [FramePose]) -> Vec<VideoFrameInput<'a>> {
    images
        .iter()
        .zip(poses)
        .map(|(image, pose)| VideoFrameInput { image, pose })
        .collect()
}

/// Dört kolu aynı sentetik video ve kameralarla çalıştırır. Pozlar gerçek kameralardır
/// (`flag = Ok`); `template_fit = video.prior`, gerçek = `video.truth`, landmark yok.
pub fn run_ablation(
    estimator: &dyn DepthEstimator,
    video: &SyntheticVideo,
    cfg: &AblationConfig,
) -> Result<AblationReport, RefineError> {
    let template = &video.prior;
    let truth = &video.truth;
    let mask = nose_mask(template, cfg.nose_radius_m);
    let images: Vec<Vec<f32>> = video
        .frames
        .iter()
        .map(|f| rotate_gray(&f.raw, f.raw_width, f.raw_height, video.quarter_turns_cw).0)
        .collect();
    let poses: Vec<FramePose> = video
        .frames
        .iter()
        .map(|f| ok_pose(f.camera.clone()))
        .collect();
    let front: Vec<bool> = template
        .positions
        .iter()
        .map(|p| p[2] > cfg.front_z_m)
        .collect();
    let mut rng = Lcg(cfg.noise_seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5851_F42D);
    let noisy: Vec<FramePose> = video
        .frames
        .iter()
        .map(|f| {
            ok_pose(perturb_camera(
                &f.camera,
                &mut rng,
                cfg.pose_noise_deg,
                cfg.pose_noise_mm,
            ))
        })
        .collect();
    let report = |arm, registered: &[[f64; 3]], used, t: Instant| ArmReport {
        arm,
        all: surface_error(registered, truth, None),
        nose: surface_error(registered, truth, Some(&mask)),
        front: surface_error(registered, truth, Some(&front)),
        frames_used: used,
        seconds: t.elapsed().as_secs_f64(),
    };

    let mut arms = Vec::new();
    let t = Instant::now();
    arms.push(report(AblationArm::PriorOnly, &template.positions, 0, t));

    let t = Instant::now();
    let r = reconstruct_video(
        estimator,
        template,
        &[],
        &inputs(&images, &poses),
        &cfg.video,
    )?;
    arms.push(report(
        AblationArm::VideoWithPrior,
        &r.result.registered,
        r.used_frames.len(),
        t,
    ));

    // Öncülsüz kol: stereo öncülü elipsoid. `reconstruct_video` öncülü `template_fit`
    // ile aynı alır; bu yüzden derinlik haritaları elipsoidle, kayıt şablonla yapılır.
    let t = Instant::now();
    let ell = bbox_ellipsoid(template, 64, 32)?;
    let mut np = cfg.video.clone();
    np.stereo.band_m = cfg.no_prior_band_m;
    np.stereo.step_m = cfg.no_prior_step_m;
    // Elipsoid fotometrik hizalama için yeterince doğru bir geometri değildir (paket 6b).
    np.pose_refine.enabled = false;
    let r =
        reconstruct_video_split_prior(estimator, &ell, template, &inputs(&images, &poses), &np)?;
    arms.push(report(AblationArm::VideoNoPrior, &r.0, r.1, t));

    if cfg.pose_noise_arm {
        let t = Instant::now();
        let r = reconstruct_video(
            estimator,
            template,
            &[],
            &inputs(&images, &noisy),
            &cfg.video,
        )?;
        arms.push(report(
            AblationArm::VideoWithPriorPoseNoise,
            &r.result.registered,
            r.used_frames.len(),
            t,
        ));
    }
    Ok(AblationReport { arms })
}

/// Öncül ağı (stereo) ile kayıt şablonu (NICP) ayrı olan video hattı; `(registered, kare sayısı)`.
fn reconstruct_video_split_prior(
    estimator: &dyn DepthEstimator,
    stereo_prior: &TriMesh,
    template: &TriMesh,
    frames: &[VideoFrameInput],
    cfg: &VideoReconConfig,
) -> Result<(Vec<[f64; 3]>, usize), RefineError> {
    use crate::recon::pose_refine::reconstruct_from_images_refined;
    use crate::recon::select::{FrameCandidate, select_frames};
    use crate::recon::stereo::StereoFrame;
    use crate::recon::synth::laplacian_variance;

    let (lo, hi) = template
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("şablon boş"))?;
    let mut sel = cfg.select.clone();
    if sel.pivot == [0.0, 0.0, 0.0] {
        sel.pivot = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
    }
    let cands: Vec<FrameCandidate> = frames
        .iter()
        .map(|f| FrameCandidate {
            camera: f.pose.camera.clone(),
            sharpness: laplacian_variance(f.image, f.pose.camera.width, f.pose.camera.height),
        })
        .collect();
    let s = select_frames(&cands, &sel)?;
    let sf: Vec<StereoFrame> = s
        .selected
        .iter()
        .map(|&i| StereoFrame {
            camera: frames[i].pose.camera.clone(),
            image: frames[i].image,
        })
        .collect();
    let res = reconstruct_from_images_refined(
        estimator,
        stereo_prior,
        template,
        &[],
        &sf,
        &cfg.stereo,
        &cfg.recon,
        &cfg.pose_refine,
        &cfg.visibility,
    )?;
    Ok((res.result.registered, sf.len()))
}
