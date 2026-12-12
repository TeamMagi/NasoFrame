/// İşleme hattının yapılandırma hatası.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PipelineError {
    /// Hat en az bir adım içermelidir.
    #[error("İşleme hattı boş olamaz.")]
    Empty,
    /// Toplam deneme sayısı sıfır olamaz.
    #[error("Deneme sayısı sıfır olamaz.")]
    ZeroAttempts,
    /// Deneme süresi sıfır olamaz.
    #[error("Aşama süresi sıfır olamaz.")]
    ZeroTimeout,
    /// Yedekler asıl aşamayla aynı türde olmalıdır.
    #[error("Yedek aşamanın türü asıl aşamadan farklı.")]
    FallbackKindMismatch,
    /// Adım türleri kesin artan sırada olmalıdır.
    #[error("Aşamalar kesin artan sırada olmalıdır.")]
    InvalidOrder,
    /// Son adım paketleme olmalıdır.
    #[error("Son aşama paketleme olmalıdır.")]
    MissingPackage,
}
