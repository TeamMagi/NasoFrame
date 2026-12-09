//! Şekil fit'i: sentetik fikstürler, PnP başlangıcı ve tek görüntülü landmark
//! fit'i (LM / Gauss-Newton, analitik Jacobian).

pub mod embedding;
pub mod error;
pub mod landmark_fit;
pub mod pnp;
pub mod problem;
pub(crate) mod rng;
pub mod synthetic;

pub use embedding::LandmarkEmbedding;
pub use error::FitError;
pub use landmark_fit::{LandmarkFitConfig, LandmarkFitResult, fit_landmarks};
pub use pnp::pnp_init;
pub use problem::{FitState, LandmarkProblem};
pub use synthetic::{SyntheticCase, SyntheticConfig, make_case};
