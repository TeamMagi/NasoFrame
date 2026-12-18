//! Hasta verisi almayan SQLite lisans sunucusu ve yönetim yardımcıları.

mod database;
mod http;
pub mod key_file;
mod model_vault;
pub mod pack;
pub use model_vault::ModelVault;

pub use database::{Database, Installation, LicenseSummary};
pub use http::{AppState, router};

/// Ayrıntı veya sır taşımayan sunucu ve yönetim hatası.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Depo işlemi tamamlanamadı.
    #[error("Lisans deposu işlemi başarısız")]
    Storage,
    /// Yönetim girdisi geçersizdir.
    #[error("Lisans alanları geçersiz")]
    InvalidInput,
    /// Güvenli anahtar üretimi veya imzalama başarısızdır.
    #[error("Kriptografik işlem başarısız")]
    Crypto,
    /// İstek kimliği doğrulanamamıştır.
    #[error("İstek doğrulanamadı")]
    Unauthorized,
    /// Lisans veya etkin kurulum bulunamadı.
    #[error("Lisans işlemi yapılamadı")]
    NotFound,
    /// Lisans iptal edilmiştir veya süresi dolmuştur.
    #[error("Lisans işlemi yapılamadı")]
    Forbidden,
    /// Koltuk sınırı işlemi engelledi.
    #[error("Lisans işlemi yapılamadı")]
    Conflict,
    /// Aynı imzalı istek daha önce işlendi (tekrar oynatma koruması).
    #[error("Lisans işlemi yapılamadı")]
    Replay,
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

fn now() -> Result<i64, Error> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Storage)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| Error::Storage)
}
