//! İnce ayarlar: burun, saç hacmi, derinlik tabanlı detay. Köşe sırasını korur.

pub mod depth;
pub(crate) mod error;
pub mod field;
pub mod hair;
pub mod nose;
pub mod recon;

pub use depth::{
    DepthAlignment, DepthDetailConfig, DepthDetailResult, DepthKind, DepthObservation,
    DepthResidual, align_depth, depth_residual, refine_with_depth,
};
pub use error::RefineError;
pub use field::{DistanceField, VertexResidual, vertex_residual};
pub use hair::{HairConfig, HairResult, HairView, fit_hair_volume};
pub use nose::{
    NormalResidual, NoseRefineConfig, NoseRefineResult, NoseView, normal_residual, refine_nose,
};
