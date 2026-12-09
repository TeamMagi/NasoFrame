//! Topoloji işlemlerinin hata tipi.

use thiserror::Error;

/// `naso-facemodel::topology` işlemlerinde oluşabilecek hatalar.
///
/// Hiçbir hata yolu panik üretmez; geçersiz eksen kuralı, bölge kümesi, UV
/// bölmesi veya sözleşme dosyası bu tip üzerinden raporlanır.
#[derive(Debug, Error)]
pub enum TopologyError {
    /// Eksen kuralı veya referans köşe doğrulaması başarısız.
    #[error("eksen kuralı ihlali: {reason}")]
    Axis {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// Bölge kümesi geçersiz.
    #[error("bölge hatası: {reason}")]
    Region {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// Sözleşme dosyası geçersiz veya modelle uyuşmuyor.
    #[error("topoloji dosyası hatası: {reason}")]
    File {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// JSON çözme veya yazma hatası.
    #[error("JSON hatası: {0}")]
    Json(#[from] serde_json::Error),

    /// Mesh doğrulama hatası.
    #[error("mesh hatası: {0}")]
    Mesh(#[from] naso_mesh::MeshError),
}
