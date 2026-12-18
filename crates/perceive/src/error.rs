use naso_contracts::{ErrorCode, ErrorInfo};

/// Algılama ve model yükleme hatası; hassas ayrıntı taşımaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Paket okunamadı veya doğrulanamadı.
    #[error("Model paketi geçersiz veya kullanılamıyor")]
    Package,
    /// Manifest imzası doğrulanamadı.
    #[error("Model imzası doğrulanamadı")]
    Signature,
    /// Model boyutu veya özeti uyuşmuyor.
    #[error("Model bütünlüğü doğrulanamadı")]
    Integrity,
    /// Paket anahtarı kullanılamıyor.
    #[error("Model anahtarı kullanılamıyor")]
    KeyUnavailable,
    /// Güncel lisans model çözmeye izin vermiyor.
    #[error("Lisans model yüklemeye izin vermiyor")]
    LicenseDenied,
    /// Şifreli model zarfı çözülemedi.
    #[error("Model şifresi çözülemedi")]
    Decryption,
    /// Derleme politikası düz model yüklenmesini yasaklıyor.
    #[error("Şifresiz model yüklenmesine izin verilmiyor")]
    PlaintextForbidden,
    /// Model ile sözleşme uyuşmuyor.
    #[error("Model sözleşmesi desteklenmiyor veya uyuşmuyor")]
    Incompatible,
    /// Yarı duyarlıklı tensörler bu sürümde desteklenmiyor.
    #[error("F16 tensörleri henüz desteklenmiyor")]
    UnsupportedType,
    /// Çalışma zamanı açık bir yoldan kurulmalıdır.
    #[error("ONNX Runtime kitaplığı kullanılamıyor")]
    Runtime,
    /// İstenen GPU sağlayıcısı kurulamadı veya çalışamadı.
    #[error("GPU sağlayıcısı kullanılamıyor")]
    Gpu,
    /// Çalıştırmaya verilen tensör geçersiz.
    #[error("Girdi tensörü geçersiz")]
    Input,
    /// CPU çalıştırması veya iç durum hatası.
    #[error("Model çalıştırılamadı")]
    Internal,
}

impl From<Error> for ErrorInfo {
    fn from(error: Error) -> Self {
        let code = match error {
            Error::Gpu => ErrorCode::GpuUnavailable,
            Error::Input | Error::Internal => ErrorCode::Internal,
            _ => ErrorCode::ModelUnavailable,
        };
        Self {
            code,
            message: error.to_string(),
            stage: None,
            file_id: None,
            view: None,
            retryable: error == Error::Gpu,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hata_siniflari_yeniden_deneme_sozlesmesine_uyar() {
        for error in [
            Error::Package,
            Error::Signature,
            Error::Integrity,
            Error::KeyUnavailable,
            Error::LicenseDenied,
            Error::Decryption,
            Error::PlaintextForbidden,
            Error::Incompatible,
            Error::UnsupportedType,
            Error::Runtime,
        ] {
            let info = ErrorInfo::from(error);
            assert_eq!(info.code, ErrorCode::ModelUnavailable);
            assert!(!info.retryable);
            assert!(info.file_id.is_none());
        }
        let gpu = ErrorInfo::from(Error::Gpu);
        assert_eq!(gpu.code, ErrorCode::GpuUnavailable);
        assert!(gpu.retryable);
        for error in [Error::Input, Error::Internal] {
            let info = ErrorInfo::from(error);
            assert_eq!(info.code, ErrorCode::Internal);
            assert!(!info.retryable);
        }
    }
}
