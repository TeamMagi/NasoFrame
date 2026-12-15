//! Video karelerinden kare başı kamera pozu ve hareket/ifade tutarlılık
//! bayrakları (ADR 0004, "Poz").
//!
//! Poz, **baş (model) çerçevesindeki** kameradır: `p_c = R·p_model + t`
//! (satırlar kamera eksenleri, OpenCV; `naso_fit::ViewResult` ile aynı kural,
//! dolayısıyla dönüşüm gerekmez). Baş kıpırdasa da poz baş çerçevesinde
//! ifade edildiğinden TSDF füzyonu doğrudan bu kameralarla yapılabilir.
//!
//! # Yöntem
//!
//! 1. Yayılmış `keyframes_for_identity` kare ile `fit_multiview` → ortak `β`
//!    (güvenilmez kareler çıkarılıp bir kez yeniden fit edilir).
//! 2. `fit` crate'inde şekli sabitleme yolu yoktur (`refine_multiview` de `β`'yı
//!    serbest bırakır). Bu yüzden kareler `batch_size` kümeler hâlinde fit
//!    edilir ve her kümeye **kimlik çapası** olarak keyframe görüntüleri de
//!    eklenir: `β` çapa görüntülerce ortak belirlendiğinden kümeler arası
//!    kimlik kayması ihmal edilebilir, kare başına maliyet ise sabittir
//!    (`batch_size + keyframes` görüntü).
//! 3. Bayraklar: landmark RMS eşiği, ifade normunda medyan/MAD aykırılığı,
//!    fit hatası. Bir küme çözülemezse kareler tek tek yeniden denenir.
//! 4. İsteğe bağlı yumuşatma yalnız [`FrameFlag::Ok`] kareler üzerinde
//!    (quaternion ortalaması + kamera merkezi ortalaması).

use nalgebra::{Matrix3, Quaternion, Rotation3, UnitQuaternion, Vector3};
use naso_facemodel::FaceModel;
use naso_fit::{LandmarkEmbedding, MultiViewConfig, ViewInput, ViewResult, fit_multiview};
use naso_render::Camera;

use crate::error::RefineError;

/// Tek karenin gözlemi (dik görüntü çerçevesinde).
#[derive(Debug, Clone, Copy)]
pub struct FrameObservation<'a> {
    /// Landmark pikselleri (gömme ile aynı sayıda).
    pub landmarks_2d: &'a [[f64; 2]],
    /// Landmark ağırlıkları/görünürlük (0 = kullanma); `None` = hepsi 1.
    pub landmark_weights: Option<&'a [f64]>,
    /// İçsel parametreler `(fx, fy, cx, cy)`.
    pub intrinsics: (f64, f64, f64, f64),
    /// Görüntü genişliği.
    pub width: u32,
    /// Görüntü yüksekliği.
    pub height: u32,
}

/// Poz kestirimi yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseConfig {
    /// Çok görüntülü fit ayarları (yalnız landmark terimi kullanılır).
    pub fit: MultiViewConfig,
    /// `fit_multiview`'e tek seferde verilen kare sayısı (bellek/süre sınırı).
    pub batch_size: usize,
    /// Kimlik `β`'yı kestirmek için kullanılan, videoya yayılmış kare sayısı.
    pub keyframes_for_identity: usize,
    /// Landmark RMS üst sınırı, piksel; üstü [`FrameFlag::HighResidual`].
    pub max_landmark_rms_px: f64,
    /// İfade normu medyandan bu kadar (ölçekli) MAD uzaktaysa
    /// [`FrameFlag::ExpressionChange`].
    pub expr_outlier_sigma: f64,
    /// Yumuşatma yarı penceresi (kare); 0 = kapalı. Pencere `2w+1` Ok karedir.
    pub smooth_window: usize,
}

impl Default for PoseConfig {
    fn default() -> Self {
        Self {
            fit: MultiViewConfig {
                n_shape: 50,
                n_expr: 10,
                shape_reg: 1e-2,
                expr_reg: 1e-2,
                expr_consistency: None,
                silhouette_weight: 0.0,
                signed_silhouette: false,
                huber_px: Some(4.0),
                outer_iters: 1,
                max_iters: 40,
                tol: 1e-10,
                dense: None,
            },
            batch_size: 12,
            keyframes_for_identity: 6,
            max_landmark_rms_px: 4.0,
            expr_outlier_sigma: 4.0,
            smooth_window: 0,
        }
    }
}

/// Karenin güvenilirlik durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFlag {
    /// Güvenilir.
    Ok,
    /// Landmark yeniden izdüşüm hatası eşiğin üstünde.
    HighResidual,
    /// İfade katsayıları kareler arası aykırı (ifade/ağız hareketi).
    ExpressionChange,
    /// Fit çözülemedi; `camera` yer tutucudur (birim rotasyon, sıfır öteleme).
    FitFailed,
}

/// Kare başı sonuç.
#[derive(Debug, Clone, PartialEq)]
pub struct FramePose {
    /// Baş (model) çerçevesinde kamera: `p_c = R·p_model + t`.
    pub camera: Camera,
    /// Etkin landmark'larda piksel RMS hatası (fit başarısızsa NaN).
    pub landmark_rms_px: f64,
    /// Kestirilen ifade katsayıları (fit başarısızsa boş).
    pub expression: Vec<f64>,
    /// Güvenilirlik bayrağı.
    pub flag: FrameFlag,
}

/// Poz kestirimi sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseResult {
    /// Ortak kimlik şekil katsayıları `β`.
    pub shape: Vec<f64>,
    /// Kare başı sonuçlar (girdi sırasıyla).
    pub frames: Vec<FramePose>,
}

fn view_of<'a>(o: &FrameObservation<'a>) -> ViewInput<'a> {
    ViewInput {
        intrinsics: o.intrinsics,
        width: o.width,
        height: o.height,
        landmarks_2d: o.landmarks_2d,
        landmark_weights: o.landmark_weights,
        silhouette: None,
        dense: None,
    }
}

fn camera_of(o: &FrameObservation, r: &ViewResult) -> Camera {
    Camera {
        fx: o.intrinsics.0,
        fy: o.intrinsics.1,
        cx: o.intrinsics.2,
        cy: o.intrinsics.3,
        width: o.width,
        height: o.height,
        rotation: r.rotation,
        translation: r.translation,
    }
}

fn placeholder_camera(o: &FrameObservation) -> Camera {
    Camera {
        fx: o.intrinsics.0,
        fy: o.intrinsics.1,
        cx: o.intrinsics.2,
        cy: o.intrinsics.3,
        width: o.width,
        height: o.height,
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        translation: [0.0; 3],
    }
}

fn spread_indices(n: usize, k: usize) -> Vec<usize> {
    let k = k.clamp(1, n);
    if k == 1 {
        return vec![n / 2];
    }
    let mut out: Vec<usize> = (0..k)
        .map(|i| ((i as f64) * (n - 1) as f64 / (k - 1) as f64).round() as usize)
        .collect();
    out.dedup();
    out
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        values[n / 2]
    } else {
        0.5 * (values[n / 2 - 1] + values[n / 2])
    }
}

/// Video karelerinden kare başı kamera pozu kestirir.
///
/// Fit hatası veren kareler [`FrameFlag::FitFailed`] ile işaretlenir ve
/// atlanır; tüm kareler başarısızsa [`RefineError::SolveFailed`] döner.
/// Girdi boşsa [`RefineError::NoViews`]; `batch_size == 0` veya
/// `keyframes_for_identity == 0` ise [`RefineError::InvalidConfig`].
pub fn estimate_frame_poses(
    model: &FaceModel,
    emb: &LandmarkEmbedding,
    obs: &[FrameObservation],
    cfg: &PoseConfig,
) -> Result<PoseResult, RefineError> {
    if obs.is_empty() {
        return Err(RefineError::NoViews);
    }
    if cfg.batch_size == 0 || cfg.keyframes_for_identity == 0 {
        return Err(RefineError::InvalidConfig(
            "batch_size ve keyframes_for_identity pozitif olmalı",
        ));
    }

    // 1) Kimlik: yayılmış keyframe'ler; güvenilmezler çıkarılıp bir kez yeniden fit.
    let mut keys = spread_indices(obs.len(), cfg.keyframes_for_identity);
    let key_views =
        |keys: &[usize]| -> Vec<ViewInput> { keys.iter().map(|&i| view_of(&obs[i])).collect() };
    let mut identity = fit_multiview(model, emb, &key_views(&keys), &cfg.fit)
        .map_err(|_| RefineError::SolveFailed)?;
    let good: Vec<usize> = keys
        .iter()
        .zip(&identity.views)
        .filter(|(_, v)| {
            v.landmark_rms_px.is_finite() && v.landmark_rms_px <= cfg.max_landmark_rms_px
        })
        .map(|(&i, _)| i)
        .collect();
    if !good.is_empty()
        && good.len() < keys.len()
        && let Ok(refit) = fit_multiview(model, emb, &key_views(&good), &cfg.fit)
    {
        identity = refit;
        keys = good;
    }

    // 2) Kareler kümeler hâlinde, keyframe çapalarıyla.
    let mut results: Vec<Option<ViewResult>> = vec![None; obs.len()];
    for (chunk_no, chunk) in (0..obs.len())
        .collect::<Vec<_>>()
        .chunks(cfg.batch_size)
        .enumerate()
    {
        let _ = chunk_no;
        let anchors: Vec<usize> = keys
            .iter()
            .copied()
            .filter(|k| !chunk.contains(k))
            .collect();
        let idx: Vec<usize> = chunk
            .iter()
            .copied()
            .chain(anchors.iter().copied())
            .collect();
        let views: Vec<ViewInput> = idx.iter().map(|&i| view_of(&obs[i])).collect();
        match fit_multiview(model, emb, &views, &cfg.fit) {
            Ok(r) => {
                for (slot, v) in chunk.iter().zip(r.views) {
                    results[*slot] = Some(v);
                }
            }
            Err(_) => {
                for &frame in chunk {
                    let mut one = vec![frame];
                    one.extend(anchors.iter().copied());
                    let views: Vec<ViewInput> = one.iter().map(|&i| view_of(&obs[i])).collect();
                    if let Ok(mut r) = fit_multiview(model, emb, &views, &cfg.fit) {
                        results[frame] = Some(r.views.swap_remove(0));
                    }
                }
            }
        }
    }
    if results.iter().all(Option::is_none) {
        return Err(RefineError::SolveFailed);
    }

    // 3) Bayraklar.
    let mut frames: Vec<FramePose> = obs
        .iter()
        .zip(&results)
        .map(|(o, r)| match r {
            Some(v)
                if v.landmark_rms_px.is_finite()
                    && v.rotation.iter().flatten().all(|x| x.is_finite()) =>
            {
                FramePose {
                    camera: camera_of(o, v),
                    landmark_rms_px: v.landmark_rms_px,
                    expression: v.expression.clone(),
                    flag: if v.landmark_rms_px > cfg.max_landmark_rms_px {
                        FrameFlag::HighResidual
                    } else {
                        FrameFlag::Ok
                    },
                }
            }
            _ => FramePose {
                camera: placeholder_camera(o),
                landmark_rms_px: f64::NAN,
                expression: Vec::new(),
                flag: FrameFlag::FitFailed,
            },
        })
        .collect();

    let norm = |e: &[f64]| e.iter().map(|x| x * x).sum::<f64>().sqrt();
    let mut norms: Vec<f64> = frames
        .iter()
        .filter(|f| f.flag == FrameFlag::Ok)
        .map(|f| norm(&f.expression))
        .collect();
    if norms.len() >= 3 {
        let med = median(&mut norms);
        let mut dev: Vec<f64> = norms.iter().map(|n| (n - med).abs()).collect();
        // MAD, normal dağılım ölçeğine çevrilir; tabanı, tüm kareler benzer
        // olduğunda ölçeğin sıfıra çökmesini önler.
        let scale = (1.4826 * median(&mut dev)).max(0.1 * med + 1e-6);
        let limit = med + cfg.expr_outlier_sigma * scale;
        for f in frames.iter_mut().filter(|f| f.flag == FrameFlag::Ok) {
            if norm(&f.expression) > limit {
                f.flag = FrameFlag::ExpressionChange;
            }
        }
    }

    // 4) Yumuşatma (yalnız Ok kareler).
    if cfg.smooth_window > 0 {
        smooth(&mut frames, cfg.smooth_window);
    }

    Ok(PoseResult {
        shape: identity.shape,
        frames,
    })
}

fn quat_of(rotation: &[[f64; 3]; 3]) -> UnitQuaternion<f64> {
    let m = Matrix3::from_fn(|r, c| rotation[r][c]);
    UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(m))
}

fn smooth(frames: &mut [FramePose], half: usize) {
    let ok: Vec<usize> = (0..frames.len())
        .filter(|&i| frames[i].flag == FrameFlag::Ok)
        .collect();
    let quats: Vec<UnitQuaternion<f64>> = ok
        .iter()
        .map(|&i| quat_of(&frames[i].camera.rotation))
        .collect();
    let centers: Vec<[f64; 3]> = ok
        .iter()
        .map(|&i| frames[i].camera.camera_center())
        .collect();
    for (j, &frame) in ok.iter().enumerate() {
        let lo = j.saturating_sub(half);
        let hi = (j + half).min(ok.len() - 1);
        let reference = quats[j];
        let mut acc = Quaternion::new(0.0, 0.0, 0.0, 0.0);
        let mut c = Vector3::zeros();
        for k in lo..=hi {
            let q = quats[k].into_inner();
            acc += if q.dot(&reference.into_inner()) < 0.0 {
                -q
            } else {
                q
            };
            c += Vector3::from(centers[k]);
        }
        let n = (hi - lo + 1) as f64;
        let rot = UnitQuaternion::from_quaternion(acc).to_rotation_matrix();
        let center = c / n;
        let t = -(rot.matrix() * center);
        let cam = &mut frames[frame].camera;
        cam.rotation = std::array::from_fn(|r| std::array::from_fn(|c| rot.matrix()[(r, c)]));
        cam.translation = [t[0], t[1], t[2]];
    }
}

/// İki kamera arasındaki poz farkı: (rotasyon farkı, derece; kamera merkezi
/// farkı, metre). Rotasyon farkı `R_a·R_bᵀ` açısıdır.
pub fn pose_error(a: &Camera, b: &Camera) -> (f64, f64) {
    let ra = Matrix3::from_fn(|r, c| a.rotation[r][c]);
    let rb = Matrix3::from_fn(|r, c| b.rotation[r][c]);
    let m = ra * rb.transpose();
    let s = 0.5
        * Vector3::new(
            m[(2, 1)] - m[(1, 2)],
            m[(0, 2)] - m[(2, 0)],
            m[(1, 0)] - m[(0, 1)],
        )
        .norm();
    let c = 0.5 * (m.trace() - 1.0);
    let angle = s.atan2(c).to_degrees();
    let (ca, cb) = (a.camera_center(), b.camera_center());
    let d = Vector3::from(ca) - Vector3::from(cb);
    (angle, d.norm())
}

/// `points` (model uzayı) iki kamerayla izdüşürülür; piksel uzaklıklarının RMS'i.
///
/// İki kameranın da önünde olmayan noktalar atlanır; geçerli nokta yoksa NaN.
pub fn reprojection_rms_px(a: &Camera, b: &Camera, points: &[[f64; 3]]) -> f64 {
    let mut sum = 0.0;
    let mut n = 0usize;
    for &p in points {
        if let (Some((pa, _)), Some((pb, _))) = (a.project(p), b.project(p)) {
            sum += (pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2);
            n += 1;
        }
    }
    if n == 0 {
        f64::NAN
    } else {
        (sum / n as f64).sqrt()
    }
}
