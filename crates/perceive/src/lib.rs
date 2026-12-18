//! İmzalı model paketlerini doğrulama ve ONNX Runtime ile güvenli çıkarım.

mod detection;
mod error;
mod geometry;
mod model_update;
mod onnx;
mod package;
mod pose;
mod protection;
mod quality;
mod runtime;
mod session;
mod stage;
mod tensor;
mod validation;
mod video;

pub use error::Error;
pub use model_update::{DownloadedModel, ModelUpdateCache};
pub use package::ModelPackage;
pub use pose::{HeadPose, head_pose};
pub use protection::{
    ModelKeyAccess, REQUIRE_ENCRYPTED_MODELS, check_model_encryption, requires_encrypted_models,
};
pub use runtime::{init_runtime, init_runtime_from_env};
pub use session::{ModelSession, Provider};
pub use stage::PerceiveStage;
pub use tensor::{Tensor, TensorData};
pub use validation::{ValidationConfig, validate_capture};

#[cfg(test)]
mod geometry_tests;

// Birim ve entegrasyon testlerinin paylaştığı sentetik korumalı paket düzeneği; tek kez dahil edilir.
#[cfg(test)]
#[path = "../tests/common/protected.rs"]
mod protected_fixture;
