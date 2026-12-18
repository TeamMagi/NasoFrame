//! Paylaşılan, sürümlü veri sözleşmeleri (serde tipleri, Stage arayüzü, eksen/birim kuralı).
//!
//! Sağ el model sistemi: +Y yukarı, +Z ileri (yüzün baktığı yön), +X kişinin solu.
//! Geometri metre; arayüz ve düzenleme belgeleri mm/derece kullanır.
//! Sağ el kuralıyla yaw +Y etrafında pozitiftir ve yüzü kişinin soluna döndürür.
//! Pitch +X etrafında pozitiftir ve yüzü aşağı döndürür.
//! Roll +Z etrafında pozitiftir ve başı kişinin sağ omzuna eğer.
//! Sol profil yaw yaklaşık -90, sağ profil +90; alttan görünüm pitch negatiftir.
//! Kamera içselleri OpenCV pinhole kuralındadır (docs/adr/0002).

mod capture;
mod edit;
mod error;
mod geometry;
mod job;
mod model;
mod model_keys;
mod patient;
mod perception;
mod recon;
mod stage;
mod units;
mod update;

pub use capture::*;
pub use edit::*;
pub use error::*;
pub use geometry::*;
pub use job::*;
pub use model::*;
pub use model_keys::*;
pub use patient::*;
pub use perception::*;
pub use recon::*;
pub use stage::*;
pub use units::*;
pub use update::*;
