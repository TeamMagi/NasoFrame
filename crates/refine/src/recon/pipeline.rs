//! Füzyon → ağ → temizleme → NICP boru hattı.

use naso_mesh::TriMesh;
use naso_mesh::registration::{NicpConfig, NicpLandmark, nicp};
use naso_render::Camera;

use crate::error::RefineError;
use crate::recon::clean::{laplacian_smooth, largest_component};
use crate::recon::mc::extract_mesh;
use crate::recon::stereo::{
    CpuPlaneSweep, DepthEstimator, DepthMap, StereoConfig, StereoFrame, estimate_all,
};
use crate::recon::tsdf::TsdfVolume;

/// Bir kare: kamera (model çerçevesinde), derinlik ve isteğe bağlı güven.
#[derive(Debug, Clone)]
pub struct ReconFrame<'a> {
    /// Model çerçevesinde kamera.
    pub camera: Camera,
    /// z derinliği (metre), `width·height`; `INFINITY` = yok.
    pub depth: &'a [f32],
    /// Piksel başına güven/ağırlık (`width·height`), yoksa 1.
    pub confidence: Option<&'a [f32]>,
}

/// Boru hattı ayarları.
#[derive(Debug, Clone)]
pub struct ReconConfig {
    /// Voxel aralığı (metre); varsayılan 1 mm.
    pub voxel_size: f64,
    /// TSDF kesme uzaklığı (metre); varsayılan 4 mm.
    pub truncation: f64,
    /// Şablon sınır kutusuna eklenen pay (metre).
    pub bbox_margin: f64,
    /// Füzyon ağına uygulanan Laplace düzgünleştirme adımı (λ = 0.5).
    pub smooth_iters: usize,
    /// NICP ayarları.
    pub nicp: NicpConfig,
}

impl Default for ReconConfig {
    fn default() -> Self {
        Self {
            voxel_size: 0.001,
            truncation: 0.004,
            bbox_margin: 0.02,
            smooth_iters: 2,
            nicp: NicpConfig::default(),
        }
    }
}

/// Boru hattı çıktısı.
#[derive(Debug, Clone)]
pub struct ReconResult {
    /// Temizlenmiş füzyon ağı (şablon DEĞİL).
    pub fused: TriMesh,
    /// Kayıtlı köşeler, şablon köşe sırasıyla.
    pub registered: Vec<[f64; 3]>,
    /// Kabul edilen köşelerin füzyon ağına RMS uzaklığı (metre).
    pub nicp_rms_m: f64,
    /// Kabul edilen köşelerin oranı.
    pub nicp_inlier_ratio: f64,
}

/// Derinlik karelerini birleştirir, ağ çıkarır, temizler ve şablonu ağa kaydeder.
///
/// TSDF kutusu `template_fit` sınır kutusu + `bbox_margin`'dir (model çerçevesi).
/// Sıra: füzyon → marching cubes (iso 0) → en büyük bileşen → düzgünleştirme →
/// `nicp(template_fit → fused, landmarks)`.
pub fn reconstruct_and_register(
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[ReconFrame],
    cfg: &ReconConfig,
) -> Result<ReconResult, RefineError> {
    let fused = fuse_to_mesh(template_fit, frames, cfg)?;
    let res = nicp(template_fit, &fused, landmarks, &cfg.nicp)?;
    Ok(ReconResult {
        fused,
        registered: res.vertices,
        nicp_rms_m: res.residual_rms,
        nicp_inlier_ratio: res.inlier_ratio,
    })
}

/// Füzyon aşaması: TSDF → marching cubes → en büyük bileşen → düzgünleştirme.
///
/// [`reconstruct_and_register`]'ın NICP öncesi kısmı; kutu `template_fit` sınır kutusudur.
pub fn fuse_to_mesh(
    template_fit: &TriMesh,
    frames: &[ReconFrame],
    cfg: &ReconConfig,
) -> Result<TriMesh, RefineError> {
    if frames.is_empty() {
        return Err(RefineError::NoViews);
    }
    if !(cfg.bbox_margin.is_finite() && cfg.bbox_margin >= 0.0) {
        return Err(RefineError::InvalidConfig("bbox_margin negatif olamaz"));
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
    let (bmin, bmax) = template_fit
        .bounding_box()
        .ok_or(RefineError::InvalidConfig("şablon boş"))?;
    let m = cfg.bbox_margin;
    let mut vol = TsdfVolume::new(
        [bmin[0] - m, bmin[1] - m, bmin[2] - m],
        [bmax[0] + m, bmax[1] + m, bmax[2] + m],
        cfg.voxel_size,
        cfg.truncation,
    )?;
    for f in frames {
        vol.integrate(&f.camera, f.depth, f.confidence, 100.0);
    }
    let raw = extract_mesh(&vol, 0.0);
    if raw.faces.is_empty() {
        return Err(RefineError::EmptyReconstruction);
    }
    let comp = largest_component(&raw);
    Ok(laplacian_smooth(&comp, cfg.smooth_iters, 0.5))
}

/// Görüntülerden başlayan boru hattı: plane-sweep stereo ([`CpuPlaneSweep`],
/// tutarlılık süzgeciyle) → [`reconstruct_and_register`].
///
/// `template_fit` hem derinlik öncülü hem de kayıt şablonudur. Güven haritaları
/// füzyon ağırlığı olarak kullanılır. Kare başı derinlik haritaları da döner.
pub fn reconstruct_from_images(
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[StereoFrame],
    stereo: &StereoConfig,
    cfg: &ReconConfig,
) -> Result<(ReconResult, Vec<DepthMap>), RefineError> {
    reconstruct_from_images_with(&CpuPlaneSweep, template_fit, landmarks, frames, stereo, cfg)
}

/// [`reconstruct_from_images`] ile aynı, derinlik tahmincisi (CPU/GPU) seçilebilir.
pub fn reconstruct_from_images_with(
    estimator: &dyn DepthEstimator,
    template_fit: &TriMesh,
    landmarks: &[NicpLandmark],
    frames: &[StereoFrame],
    stereo: &StereoConfig,
    cfg: &ReconConfig,
) -> Result<(ReconResult, Vec<DepthMap>), RefineError> {
    let maps = estimate_all(estimator, frames, template_fit, stereo)?;
    let recon: Vec<ReconFrame> = frames
        .iter()
        .zip(&maps)
        .map(|(f, m)| ReconFrame {
            camera: f.camera.clone(),
            depth: &m.depth,
            confidence: Some(&m.confidence),
        })
        .collect();
    let res = reconstruct_and_register(template_fit, landmarks, &recon, cfg)?;
    Ok((res, maps))
}
