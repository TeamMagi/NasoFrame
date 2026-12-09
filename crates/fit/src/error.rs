//! Fit hata tipi.

/// Landmark fit'i ve PnP başlangıcında oluşabilecek hatalar.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FitError {
    /// İki girdi dizisinin uzunlukları uyuşmuyor.
    #[error("uzunluk uyuşmazlığı: {name}: beklenen {expected}, alınan {got}")]
    LengthMismatch {
        /// Dizinin adı.
        name: &'static str,
        /// Beklenen uzunluk.
        expected: usize,
        /// Gerçek uzunluk.
        got: usize,
    },
    /// Bir girdide NaN veya sonsuz değer var.
    #[error("sonlu olmayan değer: {name}")]
    NonFinite {
        /// Değerin bulunduğu dizinin adı.
        name: &'static str,
    },
    /// Çözüm için yeterli nokta yok.
    #[error("yetersiz nokta: en az {min} gerekli, {got} etkin nokta var")]
    NotEnoughPoints {
        /// Gereken en az nokta sayısı.
        min: usize,
        /// Etkin (ağırlığı sıfırdan büyük) nokta sayısı.
        got: usize,
    },
    /// Kamera içsel parametreleri geçersiz.
    #[error("geçersiz içsel parametre: {reason}")]
    InvalidIntrinsics {
        /// Açıklama.
        reason: String,
    },
    /// Yapılandırma geçersiz.
    #[error("geçersiz yapılandırma: {reason}")]
    InvalidConfig {
        /// Açıklama.
        reason: String,
    },
    /// Model ile landmark gömme birbiriyle uyumsuz.
    #[error("model/gömme uyumsuz: {reason}")]
    Incompatible {
        /// Açıklama.
        reason: String,
    },
    /// Noktaların en az biri kameranın önünde değil (`z <= 0`).
    #[error("nokta kameranın önünde değil (z <= 0)")]
    PointsBehindCamera,
    /// Sayısal çözüm başarısız oldu.
    #[error("sayısal çözüm başarısız: {reason}")]
    Numerical {
        /// Açıklama.
        reason: String,
    },
}
