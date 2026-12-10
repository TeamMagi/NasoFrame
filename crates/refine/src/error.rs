//! İnce ayar hataları.

use naso_render::RenderError;
use thiserror::Error;

/// `naso-refine` hataları.
#[derive(Debug, Error)]
pub enum RefineError {
    /// Hiç görüntü verilmedi.
    #[error("en az bir görüntü gerekli")]
    NoViews,

    /// Silüet maskesinin uzunluğu kamera boyutuyla uyuşmuyor.
    #[error("görüntü {view}: maske uzunluğu {got}, beklenen {expected}")]
    MaskSize {
        /// Hatalı görüntünün sırası.
        view: usize,
        /// Beklenen uzunluk (`width·height`).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// Hedef maskede sınır yok (tamamen boş veya tamamen dolu).
    #[error("görüntü {view}: maskede sınır yok (boş veya tam dolu)")]
    NoBoundary {
        /// Hatalı görüntünün sırası.
        view: usize,
    },

    /// Bölge kümelerinin köşe sayısı mesh ile uyuşmuyor.
    #[error("bölgelerin köşe sayısı {regions}, mesh köşe sayısı {mesh}")]
    RegionMismatch {
        /// Bölgelerdeki köşe sayısı.
        regions: usize,
        /// Mesh'teki köşe sayısı.
        mesh: usize,
    },

    /// `scalp` bölgesi yok veya yüz bölgesi çıkarılınca serbest köşe kalmadı.
    #[error("saçlı deri bölgesi yok veya tamamı yüz bölgesinde: {0}")]
    NoScalp(&'static str),

    /// Normal haritasının uzunluğu kamera boyutuyla uyuşmuyor.
    #[error("görüntü {view}: normal haritası uzunluğu {got}, beklenen {expected}")]
    NormalMapSize {
        /// Hatalı görüntünün sırası.
        view: usize,
        /// Beklenen uzunluk (`width·height`).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// `nose` bölgesi yok veya boş.
    #[error("burun bölgesi yok veya boş: {0}")]
    NoNose(&'static str),

    /// Geçersiz yapılandırma.
    #[error("geçersiz yapılandırma: {0}")]
    InvalidConfig(&'static str),

    /// Çözücü ilerleyemedi (normal denklemler çözülemedi).
    #[error("doğrusal çözüm başarısız")]
    SolveFailed,

    /// Render hatası (ör. geçersiz kamera).
    #[error("render hatası: {0}")]
    Render(#[from] RenderError),

    /// Mesh geçersiz.
    #[error("mesh hatası: {0}")]
    Mesh(#[from] naso_mesh::MeshError),
}
