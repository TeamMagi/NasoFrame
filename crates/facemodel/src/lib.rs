//! FLAME tarzı şekil modeli: `.nfm` yükleme/yazma, LBS değerlendirmesi ve
//! barycentric landmark hesabı.
//!
//! Model, FLAME 2023 Open ile aynı veri yapısına sahiptir (şablon köşeler,
//! şekil/ifade/poz tabanları, eklem regresörü, iskelet ve deri ağırlıkları).
//! Gerçek model dosyası henüz repoda yok; geliştirme ve testler
//! [`synthetic::tiny_model`] ile yapılır. Tüm uzunluklar metredir.
//!
//! İkili `.nfm` biçimi ve LBS matematiği `ml/facemodel/` altındaki Python
//! referansıyla birebir eşleşir; parite testi `tests/parity.rs` içindedir.

#![deny(missing_docs)]

pub mod densify;
pub(crate) mod error;
pub(crate) mod lbs;
pub(crate) mod model;
pub(crate) mod nfm;
pub(crate) mod params;
pub mod rig;
pub mod synthetic;
pub mod topology;

pub use error::FaceModelError;
pub use lbs::rodrigues;
pub use model::FaceModel;
pub use params::{FaceOutput, FaceParams};
