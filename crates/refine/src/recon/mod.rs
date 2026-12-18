//! Derinlik haritalarından yüz rekonstrüksiyonu (CPU): TSDF füzyonu, marching
//! cubes, ağ temizleme ve NICP ile şablona kayıt (ADR 0004, Karar 2A/3/4).
//!
//! Buradaki ağlar şablon DEĞİLDİR: köşe sırası kuralı yalnız [`ReconResult::registered`]
//! için geçerlidir (şablon köşe sırasıyla döner); füzyon ve temizleme ağlarında
//! köşeler atılır/yeniden numaralanır.

pub mod clean;
pub mod eval;
pub mod input;
pub mod mc;
pub mod pipeline;
pub mod pose;
pub mod pose_refine;
pub mod select;
pub mod stage;
pub mod stereo;
#[cfg(feature = "gpu")]
pub mod stereo_gpu;
pub mod synth;
pub mod tsdf;
pub mod video;

pub use clean::{crop_to_box, laplacian_smooth, largest_component};
pub use eval::{
    AblationArm, AblationConfig, AblationReport, ArmReport, SurfaceError, bbox_ellipsoid,
    nose_mask, perturb_cameras, run_ablation, surface_error,
};
pub use input::{rgb8_to_gray, rotate_camera, rotate_gray, rotate_intrinsics};
pub use mc::extract_mesh;
pub use pipeline::{
    ReconConfig, ReconFrame, ReconResult, fuse_to_mesh, reconstruct_and_register,
    reconstruct_from_images, reconstruct_from_images_with,
};
pub use pose_refine::{
    PoseRefineConfig, PoseRefineMode, PoseRefineResult, RefinedRecon, VisibilityConfig,
    blend_with_prior, observation_weights, reconstruct_from_images_refined,
    refine_poses_photometric, refine_poses_to_fusion,
};
pub use stereo::{
    CpuPlaneSweep, DepthEstimator, DepthMap, StereoConfig, StereoFrame, consistency_filter,
    estimate_all, select_neighbors,
};
#[cfg(feature = "gpu")]
pub use stereo_gpu::GpuPlaneSweep;
pub use tsdf::TsdfVolume;
pub use video::{
    VideoFrameInput, VideoReconConfig, VideoReconReport, reconstruct_video,
    reconstruct_video_with_progress,
};
