//! Bazal fotoğraf hizalama (SER-14): landmark kaldırma + PnP-RANSAC.
//!
//! Kişinin eski/bazal bir fotoğrafı (farklı gün, farklı kamera, bilinmeyen
//! içsel parametreler) mevcut kişiye özel mesh'e hizalanır; amaç karşılaştırma
//! ekranında fotoğraf üstüne model bindirmek için kamera pozunu bulmaktır.
//!
//! Akış: gömme ile mesh'ten 3B landmark'lar kaldırılır; odak uzaklığı aday
//! ızgarasında (veya EXIF'ten tek aday) her aday için RANSAC ile poz aranır
//! (minimal 6 nokta, [`pnp_init`]); en iyi adaylar inlier'larla önce yalnız
//! `(R, t)`, sonra `fx` de serbest 7 parametreli LM ile (analitik Jacobian)
//! iyileştirilir. Sonuç güvenli değilse gerekçeli atlama döner.

use nalgebra::{DMatrix, DVector, Matrix2x3, Matrix3, Vector3};

use crate::embedding::LandmarkEmbedding;
use crate::error::FitError;
use crate::pnp::pnp_init;
use crate::problem::{mat3_from_array, mat3_to_array, skew};
use crate::rng::SplitMix64;

/// RANSAC minimal alt küme boyutu.
const SAMPLE_SIZE: usize = 6;
/// Hizalama için gereken en az inlier sayısı.
const MIN_INLIERS: usize = 12;
/// Odak uzaklığı makul aralığı (`max(W,H)` katı).
const FOCAL_RANGE: (f64, f64) = (0.4, 4.0);
/// En iyi/ikinci aday maliyeti bu orandan yakınsa `fx` belirsizdir.
const AMBIGUITY_RATIO: f64 = 1.5;
/// Serbest `fx` ile iyileştirilen aday sayısı.
const FREE_FOCAL_CANDIDATES: usize = 2;

/// Bazal hizalama yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct BaselineConfig {
    /// Odak uzaklığı adayları, `max(W,H)` katı olarak.
    pub focal_candidates: Vec<f64>,
    /// EXIF 35 mm eşdeğeri odak (mm); verilirse tek aday `fx = f35/36·W`.
    pub exif_focal_35mm: Option<f64>,
    /// Aday başına RANSAC yineleme sayısı.
    pub ransac_iters: usize,
    /// Inlier eşiği, piksel; `None` ise görüntü köşegeninin %1'i.
    pub inlier_px: Option<f64>,
    /// Kabul için en az inlier oranı.
    pub min_inlier_ratio: f64,
    /// Kabul için en çok inlier rms'i, piksel; `None` ise köşegenin %0,5'i.
    pub max_rms_px: Option<f64>,
    /// Kabul edilen en büyük |yaw|, derece.
    pub max_yaw_deg: f64,
    /// RANSAC rastgelelik tohumu.
    pub seed: u64,
}

impl Default for BaselineConfig {
    fn default() -> Self {
        Self {
            focal_candidates: vec![0.6, 0.8, 1.0, 1.2, 1.5, 2.0, 3.0],
            exif_focal_35mm: None,
            ransac_iters: 200,
            inlier_px: None,
            min_inlier_ratio: 0.6,
            max_rms_px: None,
            max_yaw_deg: 60.0,
            seed: 1,
        }
    }
}

/// Başarılı hizalama.
#[derive(Debug, Clone, PartialEq)]
pub struct BaselineAlignment {
    /// Kestirilen içsel parametreler `(fx, fy, cx, cy)`; `fy = fx`.
    pub intrinsics: (f64, f64, f64, f64),
    /// Model → kamera rotasyonu `R` (`p_c = R·p + t`).
    pub rotation: [[f64; 3]; 3],
    /// Model → kamera ötelemesi `t`, metre.
    pub translation: [f64; 3],
    /// Her landmark için inlier işareti (görünmez/geçersizler `false`).
    pub inliers: Vec<bool>,
    /// Inlier'ların reprojeksiyon rms'i, piksel.
    pub rms_px: f64,
    /// `fx` aday maliyetleri birbirine çok yakın olduğu için belirsiz mi.
    pub fx_ambiguous: bool,
}

/// Güvenli olmayan hizalamanın atlanma gerekçesi.
#[derive(Debug, Clone, PartialEq)]
pub enum SkipReason {
    /// Kullanılabilir landmark (veya inlier) sayısı çok az.
    TooFewLandmarks,
    /// Inlier oranı eşiğin altında.
    LowInlierRatio {
        /// Bulunan inlier oranı.
        ratio: f64,
    },
    /// Inlier reprojeksiyon rms'i eşiğin üstünde.
    HighReprojection {
        /// Inlier rms'i, piksel.
        rms_px: f64,
    },
    /// Baş açısı (yaw) kabul aralığının dışında.
    ExtremePose {
        /// Kestirilen yaw, derece.
        yaw_deg: f64,
    },
    /// Kestirilen odak uzaklığı makul aralığın dışında.
    ImplausibleFocal {
        /// Kestirilen `fx`, piksel.
        fx: f64,
    },
    /// Çözüm sayısal olarak dejenere (poz bulunamadı, nokta arkada vb.).
    Degenerate,
}

impl SkipReason {
    /// Arayüzde gösterilecek Türkçe gerekçe.
    pub fn message_tr(&self) -> String {
        match self {
            Self::TooFewLandmarks => {
                "Fotoğrafta güvenilir hizalama için yeterli yüz noktası bulunamadı.".to_owned()
            }
            Self::LowInlierRatio { ratio } => format!(
                "Yüz noktalarının yalnız %{:.0}'i modelle uyuşuyor; fotoğraf hizalanamadı.",
                ratio * 100.0
            ),
            Self::HighReprojection { rms_px } => format!(
                "Model ile fotoğraf noktaları arasındaki sapma çok yüksek ({rms_px:.1} piksel); hizalama güvenilir değil."
            ),
            Self::ExtremePose { yaw_deg } => {
                format!("Baş duruşu çok yandan ({yaw_deg:.0}°); bu fotoğraf güvenle hizalanamaz.")
            }
            Self::ImplausibleFocal { fx } => format!(
                "Kestirilen kamera odak uzaklığı makul değil ({fx:.0} piksel); hizalama güvenilir değil."
            ),
            Self::Degenerate => "Fotoğraf için kararlı bir kamera pozu bulunamadı.".to_owned(),
        }
    }
}

/// Hizalama kararı.
#[derive(Debug, Clone, PartialEq)]
pub enum BaselineDecision {
    /// Güvenli hizalama bulundu.
    Aligned(BaselineAlignment),
    /// Gerekçeli atlama.
    Skipped(SkipReason),
}

/// Reprojeksiyon artıkları ve 7 sütunlu analitik Jacobian'ı (`fy = fx`).
///
/// Parametreler: sol çarpımlı küçük dönüş (3), öteleme (3), `fx` (1). Artık
/// `proje − hedef` sırası `[u0, v0, u1, v1, …]`'dır; Jacobian satırı her artık
/// için `[∂/∂ω(3), ∂/∂t(3), ∂/∂fx]`. `∂u/∂fx = x/z`, `∂v/∂fx = y/z`. Bir nokta
/// kameranın arkasındaysa `None`.
#[allow(clippy::type_complexity)]
pub fn reprojection_jacobian(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    fx: f64,
    cx: f64,
    cy: f64,
    rotation: &[[f64; 3]; 3],
    translation: &[f64; 3],
) -> Option<(Vec<f64>, Vec<[f64; 7]>)> {
    let (residuals, jacobian, _) = evaluate(
        points,
        targets,
        fx,
        cx,
        cy,
        &mat3_from_array(rotation),
        &Vector3::from_row_slice(translation),
    )?;
    let rows = (0..jacobian.nrows())
        .map(|row| {
            let mut out = [0.0; 7];
            for (column, value) in out.iter_mut().enumerate() {
                *value = jacobian[(row, column)];
            }
            out
        })
        .collect();
    Some((residuals.iter().copied().collect(), rows))
}

fn evaluate(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    fx: f64,
    cx: f64,
    cy: f64,
    rotation: &Matrix3<f64>,
    translation: &Vector3<f64>,
) -> Option<(DVector<f64>, DMatrix<f64>, f64)> {
    let count = points.len();
    let mut residuals = DVector::zeros(2 * count);
    let mut jacobian = DMatrix::zeros(2 * count, 7);
    let mut cost = 0.0;
    for (index, (point, target)) in points.iter().zip(targets).enumerate() {
        let rotated = rotation * Vector3::from_row_slice(point);
        let camera = rotated + translation;
        let z = camera[2];
        if !z.is_finite() || z <= 1e-9 {
            return None;
        }
        let error = [
            fx * camera[0] / z + cx - target[0],
            fx * camera[1] / z + cy - target[1],
        ];
        residuals[2 * index] = error[0];
        residuals[2 * index + 1] = error[1];
        cost += error[0] * error[0] + error[1] * error[1];

        let projection = Matrix2x3::new(
            fx / z,
            0.0,
            -fx * camera[0] / (z * z),
            0.0,
            fx / z,
            -fx * camera[1] / (z * z),
        );
        let rotation_part = projection * (-skew(&rotated));
        for row in 0..2 {
            for column in 0..3 {
                jacobian[(2 * index + row, column)] = rotation_part[(row, column)];
                jacobian[(2 * index + row, 3 + column)] = projection[(row, column)];
            }
        }
        jacobian[(2 * index, 6)] = camera[0] / z;
        jacobian[(2 * index + 1, 6)] = camera[1] / z;
    }
    Some((residuals, jacobian, cost))
}

/// Poz (ve isteğe bağlı `fx`) için LM; başarısızsa `None`.
#[derive(Clone, Copy)]
struct Pose {
    rotation: Matrix3<f64>,
    translation: Vector3<f64>,
    fx: f64,
}

fn refine(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    cx: f64,
    cy: f64,
    start: Pose,
    free_focal: bool,
    fx_bounds: (f64, f64),
) -> Option<Pose> {
    let dims = if free_focal { 7 } else { 6 };
    let mut pose = start;
    let (mut residuals, mut jacobian, mut cost) = evaluate(
        points,
        targets,
        pose.fx,
        cx,
        cy,
        &pose.rotation,
        &pose.translation,
    )?;
    let mut mu = 1e-6;
    for _ in 0..80 {
        let jac = jacobian.columns(0, dims).into_owned();
        let normal = jac.transpose() * &jac;
        let gradient = jac.transpose() * &residuals;
        let mut damped = normal;
        for index in 0..dims {
            let diagonal = damped[(index, index)];
            damped[(index, index)] = diagonal + mu * (diagonal + 1e-12);
        }
        let step = damped
            .cholesky()
            .map(|cholesky| cholesky.solve(&(-&gradient)))
            .filter(|step| step.iter().all(|value| value.is_finite()));
        let Some(step) = step else {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
            continue;
        };
        let increment = mat3_from_array(&naso_facemodel::rodrigues([step[0], step[1], step[2]]));
        let candidate = Pose {
            rotation: increment * pose.rotation,
            translation: pose.translation + Vector3::new(step[3], step[4], step[5]),
            fx: if free_focal {
                pose.fx + step[6]
            } else {
                pose.fx
            },
        };
        let evaluated = if candidate.fx >= fx_bounds.0 && candidate.fx <= fx_bounds.1 {
            evaluate(
                points,
                targets,
                candidate.fx,
                cx,
                cy,
                &candidate.rotation,
                &candidate.translation,
            )
        } else {
            None
        };
        match evaluated {
            Some((new_residuals, new_jacobian, new_cost)) if new_cost <= cost => {
                let relative = if cost > 0.0 {
                    (cost - new_cost) / cost
                } else {
                    0.0
                };
                pose = candidate;
                residuals = new_residuals;
                jacobian = new_jacobian;
                cost = new_cost;
                if relative < 1e-15 || step.norm() < 1e-14 || cost < 1e-24 {
                    break;
                }
                mu = (mu * 0.3).max(1e-12);
            }
            _ => {
                mu *= 10.0;
                if mu > 1e18 {
                    break;
                }
            }
        }
    }
    Some(pose)
}

/// Her nokta için reprojeksiyon hatası normu; arkadaki nokta `INFINITY`.
fn errors(points: &[[f64; 3]], targets: &[[f64; 2]], cx: f64, cy: f64, pose: &Pose) -> Vec<f64> {
    points
        .iter()
        .zip(targets)
        .map(|(point, target)| {
            let camera = pose.rotation * Vector3::from_row_slice(point) + pose.translation;
            let z = camera[2];
            if !z.is_finite() || z <= 1e-9 {
                return f64::INFINITY;
            }
            let du = pose.fx * camera[0] / z + cx - target[0];
            let dv = pose.fx * camera[1] / z + cy - target[1];
            (du * du + dv * dv).sqrt()
        })
        .collect()
}

/// Kesilmiş (MSAC) maliyet.
fn truncated_cost(errors: &[f64], threshold: f64) -> f64 {
    errors
        .iter()
        .map(|error| error.min(threshold).powi(2))
        .sum()
}

fn select<T: Copy>(items: &[T], mask: &[bool]) -> Vec<T> {
    items
        .iter()
        .zip(mask)
        .filter(|(_, keep)| **keep)
        .map(|(item, _)| *item)
        .collect()
}

/// Bir aday `fx` için RANSAC + yalnız-poz LM sonucu.
struct Candidate {
    pose: Pose,
    cost: f64,
    mask: Vec<bool>,
}

/// Bir aday `fx` için RANSAC.
#[allow(clippy::too_many_arguments)]
fn ransac(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    cx: f64,
    cy: f64,
    fx: f64,
    threshold: f64,
    iters: usize,
    seed: u64,
) -> Option<Pose> {
    let count = points.len();
    let mut rng = SplitMix64::new(seed);
    let mut best: Option<(f64, Pose)> = None;
    let mut indices: Vec<usize> = (0..count).collect();
    for _ in 0..iters {
        for slot in 0..SAMPLE_SIZE {
            let pick = slot + (rng.uniform() * (count - slot) as f64) as usize % (count - slot);
            indices.swap(slot, pick);
        }
        let sample_points: Vec<[f64; 3]> =
            indices[..SAMPLE_SIZE].iter().map(|&i| points[i]).collect();
        let sample_targets: Vec<[f64; 2]> =
            indices[..SAMPLE_SIZE].iter().map(|&i| targets[i]).collect();
        let Ok((rotation, translation)) =
            pnp_init(&sample_points, &sample_targets, (fx, fx, cx, cy))
        else {
            continue;
        };
        let pose = Pose {
            rotation: mat3_from_array(&rotation),
            translation: Vector3::from_row_slice(&translation),
            fx,
        };
        let cost = truncated_cost(&errors(points, targets, cx, cy, &pose), threshold);
        if cost.is_finite() && best.as_ref().is_none_or(|(best_cost, _)| cost < *best_cost) {
            best = Some((cost, pose));
        }
    }
    best.map(|(_, pose)| pose)
}

/// Inlier'larla yinelemeli iyileştirme; `(poz, maske, kesilmiş maliyet)`.
#[allow(clippy::too_many_arguments)]
fn polish(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    cx: f64,
    cy: f64,
    start: Pose,
    free_focal: bool,
    threshold: f64,
    fx_bounds: (f64, f64),
) -> Option<Candidate> {
    let mut pose = start;
    let mut mask: Vec<bool> = errors(points, targets, cx, cy, &pose)
        .iter()
        .map(|&error| error <= threshold)
        .collect();
    for _ in 0..4 {
        if mask.iter().filter(|&&keep| keep).count() < SAMPLE_SIZE {
            return None;
        }
        pose = refine(
            &select(points, &mask),
            &select(targets, &mask),
            cx,
            cy,
            pose,
            free_focal,
            fx_bounds,
        )?;
        let new_mask: Vec<bool> = errors(points, targets, cx, cy, &pose)
            .iter()
            .map(|&error| error <= threshold)
            .collect();
        let changed = new_mask != mask;
        mask = new_mask;
        if !changed {
            break;
        }
    }
    if mask.iter().filter(|&&keep| keep).count() < SAMPLE_SIZE {
        return None;
    }
    let cost = truncated_cost(&errors(points, targets, cx, cy, &pose), threshold);
    Some(Candidate { pose, cost, mask })
}

/// Yaw (model y ekseni etrafı) ve pitch, derece.
///
/// Kamera dönüşü `R = diag(1,−1,−1)·Ry(yaw)·Rx(pitch)·Rz(roll)` biçiminde
/// ayrıştırılır (yüz `+z`'ye bakar, kamera karşıdan görür; bkz.
/// [`crate::synthetic`]).
fn yaw_pitch_deg(rotation: &Matrix3<f64>) -> (f64, f64) {
    let flip = Matrix3::new(1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0);
    let model = flip * rotation;
    let yaw = model[(0, 2)].atan2(model[(2, 2)]).to_degrees();
    let pitch = (-model[(1, 2)]).clamp(-1.0, 1.0).asin().to_degrees();
    (yaw, pitch)
}

/// Bazal fotoğrafı kişiye özel mesh'e hizalar veya gerekçeyle atlar.
///
/// `vertices` fit edilmiş mesh köşeleri (model uzayı), `emb` landmark gömmesi,
/// `landmarks_2d` fotoğraftaki landmark pikselleri, `visible` varsa yalnız
/// `true` olanlar kullanılır. İçsel parametreler bilinmiyorsa `cx, cy` görüntü
/// merkezi, `fx = fy` aday ızgarasından seçilir ve serbest bırakılarak
/// iyileştirilir.
///
/// # Errors
///
/// Girdi uzunlukları/gömme indeksleri uyuşmazsa veya yapılandırma geçersizse.
pub fn align_baseline(
    vertices: &[[f64; 3]],
    emb: &LandmarkEmbedding,
    landmarks_2d: &[[f64; 2]],
    visible: Option<&[bool]>,
    width: u32,
    height: u32,
    cfg: &BaselineConfig,
) -> Result<BaselineDecision, FitError> {
    let total = emb.len();
    if landmarks_2d.len() != total {
        return Err(FitError::LengthMismatch {
            name: "bazal landmark",
            expected: total,
            got: landmarks_2d.len(),
        });
    }
    if let Some(flags) = visible
        && flags.len() != total
    {
        return Err(FitError::LengthMismatch {
            name: "bazal görünürlük",
            expected: total,
            got: flags.len(),
        });
    }
    if width == 0 || height == 0 {
        return Err(FitError::InvalidConfig {
            reason: "görüntü boyutu sıfır".to_owned(),
        });
    }
    if cfg.ransac_iters == 0 {
        return Err(FitError::InvalidConfig {
            reason: "ransac_iters sıfır".to_owned(),
        });
    }
    if cfg.exif_focal_35mm.is_none()
        && (cfg.focal_candidates.is_empty()
            || !cfg
                .focal_candidates
                .iter()
                .all(|k| k.is_finite() && *k > 0.0))
    {
        return Err(FitError::InvalidConfig {
            reason: "odak adayları boş veya pozitif değil".to_owned(),
        });
    }
    if let Some(f35) = cfg.exif_focal_35mm
        && !(f35.is_finite() && f35 > 0.0)
    {
        return Err(FitError::InvalidConfig {
            reason: "EXIF odak uzaklığı pozitif olmalı".to_owned(),
        });
    }
    let vertex_count = vertices.len();
    if emb
        .corners
        .iter()
        .flatten()
        .any(|&corner| corner as usize >= vertex_count)
    {
        return Err(FitError::Incompatible {
            reason: "gömme köşe indeksi mesh dışında".to_owned(),
        });
    }

    let (w, h) = (f64::from(width), f64::from(height));
    let long_side = w.max(h);
    let diagonal = w.hypot(h);
    let threshold = cfg.inlier_px.unwrap_or(0.01 * diagonal);
    let max_rms = cfg.max_rms_px.unwrap_or(0.005 * diagonal);
    let (cx, cy) = (0.5 * w, 0.5 * h);
    let fx_bounds = (
        FOCAL_RANGE.0 * long_side * 0.5,
        FOCAL_RANGE.1 * long_side * 2.0,
    );

    // 1. Landmark kaldırma ve kullanılabilir nokta seçimi.
    let lifted = emb.positions(vertices);
    let usable: Vec<bool> = (0..total)
        .map(|index| {
            visible.is_none_or(|flags| flags[index])
                && lifted[index].iter().all(|v| v.is_finite())
                && landmarks_2d[index].iter().all(|v| v.is_finite())
        })
        .collect();
    let points = select(&lifted, &usable);
    let targets = select(landmarks_2d, &usable);
    let usable_count = points.len();
    if usable_count < MIN_INLIERS {
        return Ok(BaselineDecision::Skipped(SkipReason::TooFewLandmarks));
    }

    // 2. Odak adayları.
    let focals: Vec<f64> = match cfg.exif_focal_35mm {
        Some(f35) => vec![f35 / 36.0 * w],
        None => cfg.focal_candidates.iter().map(|k| k * long_side).collect(),
    };

    // 3. Aday başına RANSAC ve yalnız-poz iyileştirme.
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut any_model = false;
    let mut best_raw_inliers = 0_usize;
    for (index, &fx) in focals.iter().enumerate() {
        let seed = cfg.seed ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let Some(pose) = ransac(
            &points,
            &targets,
            cx,
            cy,
            fx,
            threshold,
            cfg.ransac_iters,
            seed,
        ) else {
            continue;
        };
        any_model = true;
        let raw = errors(&points, &targets, cx, cy, &pose)
            .iter()
            .filter(|&&error| error <= threshold)
            .count();
        best_raw_inliers = best_raw_inliers.max(raw);
        if let Some(candidate) =
            polish(&points, &targets, cx, cy, pose, false, threshold, fx_bounds)
        {
            candidates.push(candidate);
        }
    }
    if !any_model {
        return Ok(BaselineDecision::Skipped(SkipReason::Degenerate));
    }
    if candidates.is_empty() {
        return Ok(BaselineDecision::Skipped(SkipReason::LowInlierRatio {
            ratio: best_raw_inliers as f64 / usable_count as f64,
        }));
    }
    candidates.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    let fx_ambiguous = candidates.len() > 1
        && candidates[1].cost - candidates[0].cost
            < (AMBIGUITY_RATIO - 1.0) * candidates[0].cost + 1e-6 * usable_count as f64;

    // 4. En iyi adaylardan fx serbest 7 parametreli LM.
    let mut best: Option<Candidate> = None;
    for candidate in candidates.iter().take(FREE_FOCAL_CANDIDATES) {
        let refined = polish(
            &points,
            &targets,
            cx,
            cy,
            candidate.pose,
            true,
            threshold,
            fx_bounds,
        );
        if let Some(refined) = refined
            && best.as_ref().is_none_or(|b| refined.cost < b.cost)
        {
            best = Some(refined);
        }
    }
    let Some(best) = best else {
        return Ok(BaselineDecision::Skipped(SkipReason::Degenerate));
    };

    // 5. Karar.
    let pose = best.pose;
    let inlier_count = best.mask.iter().filter(|&&keep| keep).count();
    let ratio = inlier_count as f64 / usable_count as f64;
    let inlier_points = select(&points, &best.mask);
    let inlier_targets = select(&targets, &best.mask);
    let inlier_errors = errors(&inlier_points, &inlier_targets, cx, cy, &pose);
    if inlier_errors.iter().any(|error| !error.is_finite()) || !pose.fx.is_finite() {
        return Ok(BaselineDecision::Skipped(SkipReason::Degenerate));
    }
    if inlier_count < MIN_INLIERS {
        return Ok(BaselineDecision::Skipped(SkipReason::TooFewLandmarks));
    }
    if ratio < cfg.min_inlier_ratio {
        return Ok(BaselineDecision::Skipped(SkipReason::LowInlierRatio {
            ratio,
        }));
    }
    let rms_px = (inlier_errors.iter().map(|e| e * e).sum::<f64>() / inlier_count as f64).sqrt();
    if rms_px > max_rms {
        return Ok(BaselineDecision::Skipped(SkipReason::HighReprojection {
            rms_px,
        }));
    }
    let (yaw_deg, _) = yaw_pitch_deg(&pose.rotation);
    if yaw_deg.abs() > cfg.max_yaw_deg {
        return Ok(BaselineDecision::Skipped(SkipReason::ExtremePose {
            yaw_deg,
        }));
    }
    if pose.fx < FOCAL_RANGE.0 * long_side || pose.fx > FOCAL_RANGE.1 * long_side {
        return Ok(BaselineDecision::Skipped(SkipReason::ImplausibleFocal {
            fx: pose.fx,
        }));
    }

    // Maskeyi tüm landmark'lara genişlet.
    let mut inliers = vec![false; total];
    let mut cursor = 0;
    for (index, flag) in usable.iter().enumerate() {
        if *flag {
            inliers[index] = best.mask[cursor];
            cursor += 1;
        }
    }

    Ok(BaselineDecision::Aligned(BaselineAlignment {
        intrinsics: (pose.fx, pose.fx, cx, cy),
        rotation: mat3_to_array(&pose.rotation),
        translation: [
            pose.translation[0],
            pose.translation[1],
            pose.translation[2],
        ],
        inliers,
        rms_px,
        fx_ambiguous,
    }))
}
