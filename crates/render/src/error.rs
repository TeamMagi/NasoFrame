//! Render hataları.

use thiserror::Error;

/// Kamera doğrulaması ve render işlemlerinde oluşan hatalar.
#[derive(Debug, Error, PartialEq)]
pub enum RenderError {
    /// Kamera rotasyon matrisi dik (ortonormal) değil.
    #[error("kamera rotasyon matrisi dik değil")]
    RotationNotOrthonormal,

    /// Kamera rotasyon matrisinin determinantı +1 değil (yansıma içeriyor).
    #[error("kamera rotasyon matrisinin determinantı +1 değil: {0}")]
    RotationDeterminant(f64),

    /// Odak uzaklıkları sonlu ve pozitif olmalı.
    #[error("geçersiz odak uzaklığı: fx={fx}, fy={fy}")]
    InvalidFocal {
        /// Yatay odak uzaklığı (piksel).
        fx: f64,
        /// Dikey odak uzaklığı (piksel).
        fy: f64,
    },

    /// Görüntü boyutu sıfır olamaz.
    #[error("geçersiz görüntü boyutu: {width}x{height}")]
    InvalidSize {
        /// Görüntü genişliği (piksel).
        width: u32,
        /// Görüntü yüksekliği (piksel).
        height: u32,
    },

    /// Kamera alanlarında NaN veya sonsuz değer var.
    #[error("kamera alanlarında NaN veya sonsuz değer var")]
    NonFiniteCamera,

    /// GPU arka ucu başlatılamadı veya çalıştırılamadı.
    #[error("GPU hatası: {0}")]
    Gpu(String),
}
