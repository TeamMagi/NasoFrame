/// İş deposu hatası. İletiler dosya yolu, anahtar ve iş içeriği taşımaz.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Başka bir süreç veya kuyruk bu depoyu açık tutuyor.
    #[error("İş deposu zaten açık.")]
    InUse,
    /// İşletim sistemi dosya işlemini tamamlayamadı.
    #[error("İş deposu dosya işlemi tamamlanamadı ({0:?}).")]
    Io(std::io::ErrorKind),
    /// SQLite işlemi başarısız oldu.
    #[error("İş veritabanı işlemi tamamlanamadı ({0:?}).")]
    Database(rusqlite::ErrorCode),
    /// Veritabanı sürümünü bu uygulama okuyamıyor.
    #[error("İş veritabanı şema sürümü desteklenmiyor: {0}.")]
    SchemaVersion(u32),
    /// İş kaydının biçimi geçersiz.
    #[error("İş kaydı okunamadı.")]
    InvalidRecord,
    /// Şifreli kayıt verilen anahtarla doğrulanamadı.
    #[error("İş deposunun anahtarı veya şifreli kaydı doğrulanamadı.")]
    Authentication,
    /// Kayıt şifrelenemedi.
    #[error("İş kaydı şifrelenemedi.")]
    Encryption,
    /// Bu platformda işletim sistemi anahtar deposu bağlantısı yok.
    #[error("Bu platformda işletim sistemi anahtar deposu desteklenmiyor.")]
    UnsupportedKeyStore,
    /// İşletim sistemi anahtar deposuna erişilemiyor.
    #[error("İşletim sistemi anahtar deposuna erişilemedi.")]
    KeyStoreUnavailable,
    /// Mevcut veritabanı için anahtar kaydı bulunamadı.
    #[error("Mevcut iş deposunun anahtarı bulunamadı.")]
    MissingKey,
    /// Anahtar kaydının uzunluğu geçersiz.
    #[error("İş deposunun anahtar kaydı geçersiz.")]
    InvalidKey,
    /// İşletim sisteminden güvenli rastgele baytlar alınamadı.
    #[error("İşletim sisteminden güvenli rastgele baytlar alınamadı.")]
    RandomKey,
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        error
            .sqlite_error_code()
            .map_or(Self::InvalidRecord, Self::Database)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(_: serde_json::Error) -> Self {
        Self::InvalidRecord
    }
}
