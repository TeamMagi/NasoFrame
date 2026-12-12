//! Burun çekirdeğinin kararlı hata kodları.

use thiserror::Error;

/// Rig, geometri, eşleme veya düzenleme hatası.
#[derive(Debug, Error)]
pub enum NoseError {
    /// Sözleşmeye uymayan rig veya JSON.
    #[error("rig geçersiz: {0}")]
    InvalidRig(String),
    /// Zorunlu veya başvurulan ölçüm noktası bulunamadı.
    #[error("ölçüm noktası yok: {0}")]
    MissingLandmark(String),
    /// Düzenlemede adı geçen araç bulunamadı.
    #[error("bilinmeyen araç: {0}")]
    UnknownTool(String),
    /// Aynı araç birden fazla kez tanımlandı veya düzenlendi.
    #[error("araç tekrar ediyor: {0}")]
    DuplicateTool(String),
    /// Değer sonlu değil veya aracın sınırları dışında.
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
    /// Sonlu olmayan veya dejenere geometri.
    #[error("geometri geçersiz: {0}")]
    InvalidGeometry(String),
    /// GLB ile rig arasında tutarsız eşleme.
    #[error("köşe eşlemesi geçersiz: {0}")]
    InvalidMapping(String),
}

impl NoseError {
    /// Dil ve hata metninden bağımsız, kararlı hata kodu.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRig(_) => "invalid_rig",
            Self::MissingLandmark(_) => "missing_landmark",
            Self::UnknownTool(_) => "unknown_tool",
            Self::DuplicateTool(_) => "duplicate_tool",
            Self::ValueOutOfRange { .. } => "value_out_of_range",
            Self::InvalidGeometry(_) => "invalid_geometry",
            Self::InvalidMapping(_) => "invalid_mapping",
        }
    }
}
