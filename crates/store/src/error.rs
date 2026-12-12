/// Depo hatası. İletiler dosya yolu, anahtar ve kayıt içeriği taşımaz.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Kurtarma anahtarı metni geçersiz.
    #[error("Kurtarma anahtarı geçersiz.")]
    InvalidRecoveryKey,
    /// Yedekleme için kurtarma kaydı oluşturulmamış.
    #[error("Kurtarma anahtarı oluşturulmamış.")]
    NoRecoveryKey,
    /// Yedek hedefi veri dizininin içinde.
    #[error("Yedek hedefi uygun değil.")]
    InvalidDestination,
    /// Geri yükleme hedefinde mevcut veri var.
    #[error("Geri yükleme hedefi boş değil.")]
    TargetNotEmpty,
    /// Yedek biçimi veya dosya bütünlüğü geçersiz.
    #[error("Yedek geçersiz veya eksik.")]
    InvalidBackup,
    /// Dizin için farklı bir anahtar kayıtlı.
    #[error("Depo için başka bir anahtar zaten kayıtlı.")]
    KeyExists,
    /// İstenen kayıt bulunamadı veya kimlik geçersiz.
    #[error("Kayıt bulunamadı.")]
    NotFound,
    /// Bekleyen veya çalışan iş silinemez.
    #[error("Etkin iş silinemez.")]
    ActiveJob,
    /// Başka bir süreç veya kuyruk bu depoyu açık tutuyor.
    #[error("Depo zaten açık.")]
    InUse,
    /// İşletim sistemi dosya işlemini tamamlayamadı.
    #[error("Depo dosya işlemi tamamlanamadı ({0:?}).")]
    Io(std::io::ErrorKind),
    /// SQLite işlemi başarısız oldu.
    #[error("Veritabanı işlemi tamamlanamadı ({0:?}).")]
    Database(rusqlite::ErrorCode),
    /// Veritabanı sürümünü bu uygulama okuyamıyor.
    #[error("Veritabanı şema sürümü desteklenmiyor: {0}.")]
    SchemaVersion(u32),
    /// Kaydın biçimi geçersiz.
    #[error("Kayıt okunamadı.")]
    InvalidRecord,
    /// Şifreli kayıt verilen anahtarla doğrulanamadı.
    #[error("Deponun anahtarı veya şifreli kaydı doğrulanamadı.")]
    Authentication,
    /// Kayıt şifrelenemedi.
    #[error("Kayıt şifrelenemedi.")]
    Encryption,
    /// Bu platformda işletim sistemi anahtar deposu bağlantısı yok.
    #[error("Bu platformda işletim sistemi anahtar deposu desteklenmiyor.")]
    UnsupportedKeyStore,
    /// İşletim sistemi anahtar deposuna erişilemiyor.
    #[error("İşletim sistemi anahtar deposuna erişilemedi.")]
    KeyStoreUnavailable,
    /// Mevcut veritabanı için anahtar kaydı bulunamadı.
    #[error("Mevcut deponun anahtarı bulunamadı.")]
    MissingKey,
    /// Anahtar kaydının uzunluğu geçersiz.
    #[error("Deponun anahtar kaydı geçersiz.")]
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
