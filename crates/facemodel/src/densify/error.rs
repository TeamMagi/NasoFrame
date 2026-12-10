//! Yoğunlaştırma hataları.

use thiserror::Error;

use crate::rig::RigError;
use crate::topology::TopologyError;

/// `densify_nose` hataları.
#[derive(Debug, Error)]
pub enum DensifyError {
    /// Gerekli bölge topolojide yok.
    #[error("bölge bulunamadı: {0}")]
    MissingRegion(String),

    /// Ölçüm noktası yoğun mesh'te yerleştirilemedi.
    #[error("ölçüm noktası yoğun mesh'e taşınamadı: {name}")]
    Landmark {
        /// Ölçüm noktası adı.
        name: String,
    },

    /// Topoloji dosyası/bölge hatası.
    #[error(transparent)]
    Topology(#[from] TopologyError),

    /// Rig hatası.
    #[error(transparent)]
    Rig(#[from] RigError),

    /// Mesh/alt bölümleme hatası.
    #[error(transparent)]
    Mesh(#[from] naso_mesh::MeshError),
}
