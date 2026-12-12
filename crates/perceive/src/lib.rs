//! İmzalı model paketlerini doğrulama ve ONNX Runtime ile güvenli çıkarım.

mod detection;
mod error;
mod geometry;
mod onnx;
mod package;
mod pose;
mod quality;
mod runtime;
mod session;
mod stage;
mod tensor;
mod validation;

pub use error::Error;
pub use package::ModelPackage;
pub use pose::{HeadPose, head_pose};
pub use runtime::{init_runtime, init_runtime_from_env};
pub use session::{ModelSession, Provider};
pub use stage::PerceiveStage;
pub use tensor::{Tensor, TensorData};
pub use validation::{ValidationConfig, validate_capture};

#[cfg(test)]
mod geometry_tests;
