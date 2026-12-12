//! Şekil fit'i: sentetik fikstürler, PnP başlangıcı ve tek görüntülü landmark
//! fit'i (LM / Gauss-Newton, analitik Jacobian).

pub mod baseline;
pub mod dense;
pub mod embedding;
pub mod error;
pub mod landmark_fit;
pub mod multiview;
pub mod pnp;
pub mod problem;
pub(crate) mod rng;
pub mod scale;
pub mod silhouette;
pub mod synthetic;

pub use baseline::{
    BaselineAlignment, BaselineConfig, BaselineDecision, SkipReason, align_baseline,
    reprojection_jacobian,
};
pub use dense::{DenseConfig, DensePrior, UvAtlas};
pub use embedding::LandmarkEmbedding;
pub use error::FitError;
pub use landmark_fit::{LandmarkFitConfig, LandmarkFitResult, fit_landmarks};
pub use multiview::{
    MultiViewConfig, MultiViewProblem, MultiViewResult, MultiViewState, QualityPreset,
    ResidualBreakdown, ViewInput, ViewResult, ViewState, fit_multiview, refine_multiview,
};
pub use pnp::pnp_init;
pub use problem::{FitState, LandmarkProblem};
pub use scale::{
    Eye, IrisObservation, ScaleEstimate, ScaleInput, ScalePriors, ScaleSource, apply_scale,
    estimate_scale,
};
pub use silhouette::{distance_transform, signed_distance_transform};
pub use synthetic::{
    MultiViewCase, SyntheticCase, SyntheticConfig, SyntheticView, make_case, make_dense_prior,
    make_multiview_case, perturb_dense_prior,
};
