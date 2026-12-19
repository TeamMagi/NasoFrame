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

    /// Derinlik haritasının uzunluğu kamera boyutuyla uyuşmuyor.
    #[error("görüntü {view}: derinlik haritası uzunluğu {got}, beklenen {expected}")]
    DepthMapSize {
        /// Hatalı görüntünün sırası.
        view: usize,
        /// Beklenen uzunluk (`width·height`).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// Güven haritasının uzunluğu kamera boyutuyla uyuşmuyor.
    #[error("görüntü {view}: güven haritası uzunluğu {got}, beklenen {expected}")]
    ConfidenceMapSize {
        /// Hatalı görüntünün sırası.
        view: usize,
        /// Beklenen uzunluk (`width·height`).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// İstenen bölge yok veya serbest köşe kümesi boş.
    #[error("bölge yok veya serbest köşe kalmadı: {0}")]
    EmptyRegion(String),

    /// Derinlik hizalaması için yeterli güvenilir ortak piksel yok.
    #[error("yetersiz ortak derinlik pikseli: {got} (en az {needed} gerekli)")]
    InsufficientDepthPixels {
        /// Bulunan güvenilir ortak piksel sayısı.
        got: usize,
        /// Gereken en az sayı.
        needed: usize,
    },

    /// Hizalanan ölçek `a` pozitif değil (ağ çıktısı mesh derinliğiyle ters ilişkili).
    #[error("derinlik hizalama ölçeği pozitif değil: a = {a}")]
    InvalidDepthScale {
        /// Bulunan ölçek.
        a: f64,
    },

    /// Çözücü ilerleyemedi (normal denklemler çözülemedi).
    #[error("doğrusal çözüm başarısız")]
    SolveFailed,

    /// Render hatası (ör. geçersiz kamera).
    #[error("render hatası: {0}")]
    Render(#[from] RenderError),

    /// Füzyon sonucunda yüzey çıkmadı (derinlikler kutuyla kesişmiyor).
    #[error("rekonstrüksiyon boş: füzyon hacminde yüzey bulunamadı")]
    EmptyReconstruction,

    /// NICP kaydı başarısız.
    #[error("kayıt hatası: {0}")]
    Registration(#[from] naso_mesh::registration::RegistrationError),

    /// Mesh geçersiz.
    #[error("mesh hatası: {0}")]
    Mesh(#[from] naso_mesh::MeshError),

    /// Görüntü uzunluğu kamera boyutuyla uyuşmuyor.
    #[error("görüntü {view}: piksel sayısı {got}, beklenen {expected}")]
    ImageSize {
        /// Hatalı karenin sırası.
        view: usize,
        /// Beklenen uzunluk (`width·height`).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// Referans kare indeksi aralık dışı.
    #[error("referans indeksi {reference} aralık dışı ({frames} kare)")]
    ReferenceIndex {
        /// İstenen referans indeksi.
        reference: usize,
        /// Kare sayısı.
        frames: usize,
    },

    /// Referans için 5°–30° aralığında komşu kare yok.
    #[error("kare {reference}: 5°–30° aralığında komşu kare yok")]
    NoNeighbors {
        /// Komşusuz referans karenin sırası.
        reference: usize,
    },

    /// GPU arka ucu hatası (adapter/cihaz yok, tampon sınırı, okuma hatası).
    #[error("gpu hatası: {0}")]
    Gpu(String),

    /// Kare seçimi sonunda yeterli kare kalmadı.
    #[error("kare seçimi: {selected} kare seçildi, en az {needed} gerekli")]
    TooFewFrames {
        /// Seçilen kare sayısı.
        selected: usize,
        /// Gereken en az sayı.
        needed: usize,
    },

    /// İşlem dışarıdan durduruldu (iptal veya zaman aşımı).
    #[error("işlem durduruldu")]
    Cancelled,
}
