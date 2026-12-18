/// Koltuk istemcisinin gizli değer taşımayan hataları.
#[derive(Debug, thiserror::Error)]
pub enum SeatError {
    /// Yerel dinleyici veya sunucu ilkesi hazırlanamadı.
    #[error("yerel koltuk sunucusu başlatılamadı")]
    Listener,
    /// Güvenli kabuk belirteci üretilemedi.
    #[error("güvenli kabuk belirteci üretilemedi")]
    Token,
    /// Cihaz adı 1–64 karakter olmalı ve kontrol karakteri içermemelidir.
    #[error("cihaz adı geçersiz")]
    InvalidName,
    /// Eşleştirme kodu geçersiz, kullanılmış veya süresi dolmuştur.
    #[error("eşleştirme kodu kabul edilmedi")]
    CodeRejected,
    /// Sunucu istek hız sınırına ulaşmıştır.
    #[error("çok fazla deneme yapıldı")]
    RateLimited,
    /// Klinikte kullanılabilir koltuk kalmamıştır.
    #[error("koltuk sınırına ulaşıldı")]
    SeatLimit,
    /// Cihaz belirteci iptal edilmiş veya süresi dolmuştur.
    #[error("cihaz yetkisi geçersiz veya süresi dolmuş")]
    Revoked,
    /// HTTP yanıtı veya sunucu kimliği beklenen sözleşmeye uymamıştır.
    #[error("ana bilgisayarın yanıtı geçersiz")]
    Protocol,
    /// Teklifin biçimi veya alanları geçersizdir.
    #[error("eşleştirme teklifi geçersiz")]
    InvalidOffer,
    /// Teklif koltuk eşleştirmesine ait değildir.
    #[error("eşleştirme teklifi koltuk türünde değil")]
    WrongOfferKind,
    /// Teklifin geçerlilik süresi bitmiştir.
    #[error("eşleştirme teklifinin süresi doldu")]
    OfferExpired,
    /// Hiçbir adreste TLS bağlantısı kurulamadı.
    #[error("ana bilgisayara ulaşılamadı")]
    Unreachable,
    /// Sunucu anahtarı sabitlenen kimlikle uyuşmadı.
    #[error("ana bilgisayarın kimliği değişti")]
    IdentityChanged,
    /// Kalıcı kayıt geçersizdir.
    #[error("koltuk kaydı geçersiz")]
    InvalidRecord,
    /// Kalıcı kip işareti geçersizdir.
    #[error("uygulama kip işareti geçersiz")]
    InvalidMode,
    /// Şifreli depolama işlemi başarısızdır.
    #[error("koltuk deposu işlemi başarısız")]
    Store(#[from] naso_store::StoreError),
    /// Yerel dosya veya ağ işlemi başarısızdır.
    #[error("girdi/çıktı işlemi başarısız")]
    Io(#[from] std::io::Error),
}
