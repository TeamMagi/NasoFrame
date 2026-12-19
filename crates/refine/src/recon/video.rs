//! Video hattı: bayrak süzme → keskinlik → kare seçimi → plane-sweep stereo →
//! füzyon → NICP ([`reconstruct_video`]).
//!
//! Güvenilmez pozlu kareler (bayrak `Ok` değil) hiç kullanılmaz; özellikle
//! [`FrameFlag::FitFailed`] kameraları yer tutucudur (birim rotasyon, sıfır öteleme)
//! ve füzyona girerse sonucu bozar.

use naso_mesh::TriMesh;
use naso_mesh::registration::NicpLandmark;

use crate::error::RefineError;
use crate::recon::pipeline::{ReconConfig, ReconResult};
use crate::recon::pose::{FrameFlag, FramePose};
use crate::recon::pose_refine::{
    Hooks, PoseRefineConfig, PoseRefineMode, VisibilityConfig, reconstruct_refined_hooked,
};
use crate::recon::select::{FrameCandidate, SelectConfig, Selection, select_frames};
use crate::recon::stereo::{DepthEstimator, StereoConfig, StereoFrame};
use crate::recon::synth::laplacian_variance;

/// Bir video karesi: dik gri görüntü ve pozu.
#[derive(Debug, Clone)]
pub struct VideoFrameInput<'a> {
    /// Dik gri görüntü, `0..1`, `width·height` (boyutlar `pose.camera`'dan), satır öncelikli.
    pub image: &'a [f32],
    /// Kare pozu (model çerçevesinde kamera + güvenilirlik bayrağı).
    pub pose: &'a FramePose,
}

/// Video hattı ayarları.
///
/// `select.pivot == [0, 0, 0]` (varsayılan) "verilmedi" sayılır; bu durumda pivot olarak
/// `template_fit` sınır kutusu merkezi kullanılır. Başka bir pivot istenirse açıkça verilir.
#[derive(Debug, Clone, Default)]
pub struct VideoReconConfig {
    /// Kare seçimi.
    pub select: SelectConfig,
    /// Plane-sweep stereo.
    pub stereo: StereoConfig,
    /// Füzyon + NICP.
    pub recon: ReconConfig,
    /// Füzyona göre kare pozu iyileştirme (varsayılan açık).
    pub pose_refine: PoseRefineConfig,
    /// Görünmeyen köşelerde NICP'yi öncüle doğru azaltan görünürlük karışımı (varsayılan açık).
    pub visibility: VisibilityConfig,
}

/// Video hattı raporu.
#[derive(Debug, Clone)]
pub struct VideoReconReport {
    /// Rekonstrüksiyonda kullanılan ORİJİNAL kare indeksleri (artan).
    pub used_frames: Vec<usize>,
    /// Bayrağı `Ok` olmadığı için baştan çıkarılan kareler (orijinal indeks, bayrak).
    pub excluded_flagged: Vec<(usize, FrameFlag)>,
    /// Kare seçimi sonucu; indeksler süzülmüş (bayraklı kareler çıkmış) listeye göredir,
    /// orijinal indeksler için `used_frames` kullanılır.
    pub selection: Selection,
    /// Rekonstrüksiyon sonucu.
    pub result: ReconResult,
    /// Kullanılan (poz iyileştirmeli) kameralar, `used_frames` sırasıyla.
    pub cameras: Vec<naso_render::Camera>,
    /// Gerçekten uygulanan poz düzeltme turu sayısı.
    pub pose_rounds_applied: usize,
    /// Köşe gözlem ağırlığı (görünürlük kapalıysa boş).
    pub observation_weight: Vec<f64>,
}

/// Video karelerinden yüz yüzeyi kurar ve şablonu kaydeder.
///
/// Sıra: bayrağı `Ok` olmayan kareleri çıkar → keskinlik ([`laplacian_variance`]) →
/// [`select_frames`] → [`reconstruct_from_images_refined`].
///
/// # Hatalar
/// - [`RefineError::NoViews`]: `Ok` bayraklı kare yok.
/// - [`RefineError::InvalidConfig`]: görüntü uzunluğu kamerayla uyuşmuyor, şablon boş.
/// - Seçim/stereo/füzyon/NICP hataları (örn. [`RefineError::TooFewFrames`]).
pub fn reconstruct_video(
    estimator: &dyn DepthEstimator,
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[VideoFrameInput],
    cfg: &VideoReconConfig,
) -> Result<VideoReconReport, RefineError> {
    reconstruct_video_with_progress(
        estimator,
        template_fit,
        landmarks,
        frames,
        cfg,
        &|_| {},
        &|| false,
    )
}

/// [`reconstruct_video`] ile aynı; ilerleme ve iptal kancalarıyla.
///
/// `progress` `0..=1` aralığında monoton artan değerler alır (kare başı stereo ve
/// füzyon/NICP adımlarında). `cancelled` her kare ve adım arasında sorulur; `true`
/// dönerse [`RefineError::Cancelled`] ile çıkılır.
pub fn reconstruct_video_with_progress(
    estimator: &dyn DepthEstimator,
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[VideoFrameInput],
    cfg: &VideoReconConfig,
    progress: &dyn Fn(f32),
    cancelled: &dyn Fn() -> bool,
) -> Result<VideoReconReport, RefineError> {
    if cancelled() {
        return Err(RefineError::Cancelled);
    }
    let mut kept: Vec<usize> = Vec::new();
    let mut excluded: Vec<(usize, FrameFlag)> = Vec::new();
    for (i, f) in frames.iter().enumerate() {
        if f.pose.flag == FrameFlag::Ok {
            kept.push(i);
        } else {
            excluded.push((i, f.pose.flag));
        }
    }
    if kept.is_empty() {
        return Err(RefineError::NoViews);
    }
    let mut cands = Vec::with_capacity(kept.len());
    for &i in &kept {
        let cam = &frames[i].pose.camera;
        if frames[i].image.len() != cam.width as usize * cam.height as usize {
            return Err(RefineError::InvalidConfig(
                "video: görüntü uzunluğu kamera boyutuyla uyuşmuyor",
            ));
        }
        cands.push(FrameCandidate {
            camera: cam.clone(),
            sharpness: laplacian_variance(frames[i].image, cam.width, cam.height),
        });
    }
    let mut sel_cfg = cfg.select.clone();
    if sel_cfg.pivot == [0.0, 0.0, 0.0] {
        let (lo, hi) = template_fit
            .bounding_box()
            .ok_or(RefineError::InvalidConfig("şablon boş"))?;
        sel_cfg.pivot = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
    }
    let selection = select_frames(&cands, &sel_cfg)?;
    let used: Vec<usize> = selection.selected.iter().map(|&k| kept[k]).collect();
    let stereo_frames: Vec<StereoFrame> = used
        .iter()
        .map(|&i| StereoFrame {
            camera: frames[i].pose.camera.clone(),
            image: frames[i].image,
        })
        .collect();
    let fusion_rounds =
        if cfg.pose_refine.enabled && cfg.pose_refine.mode == PoseRefineMode::FusionIcp {
            cfg.pose_refine.rounds
        } else {
            0
        };
    let hooks = Hooks::new(
        progress,
        cancelled,
        stereo_frames.len() * (1 + fusion_rounds) + 2,
    );
    let r = reconstruct_refined_hooked(
        estimator,
        template_fit,
        template_fit,
        landmarks,
        &stereo_frames,
        &cfg.stereo,
        &cfg.recon,
        &cfg.pose_refine,
        &cfg.visibility,
        &hooks,
    )?;
    Ok(VideoReconReport {
        used_frames: used,
        excluded_flagged: excluded,
        selection,
        result: r.result,
        cameras: r.cameras,
        pose_rounds_applied: r.pose_rounds_applied,
        observation_weight: r.observation_weight,
    })
}
