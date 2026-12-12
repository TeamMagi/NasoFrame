//! İmzalı model paketlerini doğrulama ve ONNX Runtime ile güvenli çıkarım.

mod detection;
mod error;
mod geometry;
mod onnx;
mod package;
mod runtime;
mod session;
mod stage;
mod tensor;

pub use error::Error;
pub use package::ModelPackage;
pub use runtime::{init_runtime, init_runtime_from_env};
pub use session::{ModelSession, Provider};
pub use stage::PerceiveStage;
pub use tensor::{Tensor, TensorData};

#[cfg(test)]
mod geometry_tests;
