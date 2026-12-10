//! Rig işlemlerinin hata tipi.

use thiserror::Error;

/// `naso-facemodel::rig` işlemlerinde oluşabilecek hatalar.
///
/// Hiçbir hata yolu panik üretmez.
#[derive(Debug, Error)]
pub enum RigError {
    /// Rig üretimi başarısız (örn. bölge eksik, geometri uygun değil).
    #[error("rig üretim hatası: {reason}")]
    Build {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// Rig dosyası geçersiz veya modelle uyuşmuyor.
    #[error("rig dosyası geçersiz: {reason}")]
    Invalid {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// Bilinmeyen araç adı.
    #[error("bilinmeyen araç: {0}")]
    UnknownTool(String),

    /// Zorunlu veya başvurulan ölçüm noktası yok.
    #[error("ölçüm noktası yok: {0}")]
    MissingLandmark(String),

    /// Araç değeri sınır dışı veya sonlu değil.
    #[error("{tool} değeri {value} sınır dışında ({min}..{max})")]
    ValueOutOfRange {
        /// Araç adı.
        tool: String,
        /// İstenen değer.
        value: f64,
        /// Alt sınır.
        min: f64,
        /// Üst sınır.
        max: f64,
    },

    /// Eksen veya geometri dejenere (sıfır uzunluklu vektör, aralık dışı indeks).
    #[error("dejenere geometri: {reason}")]
    Degenerate {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// JSON çözme veya yazma hatası.
    #[error("JSON hatası: {0}")]
    Json(#[from] serde_json::Error),
}
