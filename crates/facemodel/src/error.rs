//! Şekil modeli hataları.

use thiserror::Error;

/// `naso-facemodel` işlemlerinde oluşabilecek hatalar.
///
/// Hiçbir hata yolu panik üretmez; bozuk `.nfm` dosyası veya geçersiz
/// parametreler bu tip üzerinden raporlanır.
#[derive(Debug, Error)]
pub enum FaceModelError {
    /// Dosya okunamadı veya yazılamadı.
    #[error("dosya erişim hatası: {0}")]
    Io(#[from] std::io::Error),

    /// `.nfm` başlığındaki JSON çözülemedi.
    #[error("başlık JSON'u çözülemedi: {0}")]
    Json(#[from] serde_json::Error),

    /// Dosya, başlığı barındırmak için bile çok kısa.
    #[error("dosya çok kısa: en az {needed} bayt gerekli, {got} bayt var")]
    TooShort {
        /// Gereken en az bayt sayısı.
        needed: usize,
        /// Dosyadaki bayt sayısı.
        got: usize,
    },

    /// Dosyanın ilk 8 baytı beklenen magic ile eşleşmiyor.
    #[error("magic yanlış: beklenen {expected:?}, bulunan {got:?}")]
    BadMagic {
        /// Beklenen magic baytları.
        expected: [u8; 8],
        /// Dosyada bulunan ilk 8 bayt.
        got: [u8; 8],
    },

    /// Başlıktaki `format_version` desteklenmiyor.
    #[error("desteklenmeyen format sürümü: {0}")]
    UnsupportedFormatVersion(u64),

    /// Zorunlu bir dizi başlıkta yok.
    #[error("zorunlu dizi eksik: {name}")]
    MissingArray {
        /// Eksik dizinin adı.
        name: String,
    },

    /// Bir dizinin `offset + nbytes` aralığı veri bölümünün dışında.
    #[error("dizi {name}: {offset}+{nbytes} bayt, {data_len} baytlık veri bölümünü aşıyor")]
    ArrayOutOfBounds {
        /// Dizinin adı.
        name: String,
        /// Veri bölümü başından bayt cinsinden başlangıç.
        offset: u64,
        /// Dizinin bayt cinsinden uzunluğu.
        nbytes: u64,
        /// Veri bölümünün bayt cinsinden uzunluğu.
        data_len: usize,
    },

    /// Bir dizinin `dtype` alanı tanınmıyor.
    #[error("dizi {name}: desteklenmeyen dtype {dtype:?}")]
    UnsupportedDtype {
        /// Dizinin adı.
        name: String,
        /// Başlıkta yazılı dtype metni.
        dtype: String,
    },

    /// Bir dizinin `dtype` alanı beklenen türle uyuşmuyor.
    #[error("dizi {name}: dtype {got:?}, beklenen {expected:?}")]
    DtypeMismatch {
        /// Dizinin adı.
        name: String,
        /// Beklenen dtype metni.
        expected: &'static str,
        /// Başlıkta yazılı dtype metni.
        got: String,
    },

    /// Bir dizinin `nbytes` alanı `shape × dtype boyu` ile uyuşmuyor.
    #[error("dizi {name}: {got} bayt, şekil için {expected} bayt bekleniyordu")]
    ByteLength {
        /// Dizinin adı.
        name: String,
        /// Şekilden hesaplanan bayt sayısı.
        expected: usize,
        /// Başlıkta yazılı bayt sayısı.
        got: usize,
    },

    /// Bir dizinin şekli beklenen biçimle uyuşmuyor.
    #[error("dizi {name}: şekil {got:?}, beklenen {expected}")]
    InvalidShape {
        /// Dizinin adı.
        name: String,
        /// Beklenen biçimin sözel açıklaması (ör. `[N,3]`).
        expected: String,
        /// Başlıkta yazılı şekil.
        got: Vec<usize>,
    },

    /// Bir sayısal dizide NaN veya sonsuz değer var.
    #[error("dizi {name}: {index}. düz öğe NaN veya sonsuz")]
    NonFinite {
        /// Dizinin adı.
        name: String,
        /// Dizinin düz (satır ana) indeksi.
        index: usize,
    },

    /// Bir yüz, köşe sayısı dışında bir indeks kullanıyor.
    #[error("yüz {face}: köşe indeksi {index} aralık dışında (köşe sayısı: {vertex_count})")]
    FaceIndexOutOfRange {
        /// Yüzün sırası.
        face: usize,
        /// Aralık dışındaki köşe indeksi.
        index: u32,
        /// Mevcut köşe sayısı.
        vertex_count: usize,
    },

    /// Bir landmark, yüz sayısı dışında bir yüz indeksi kullanıyor.
    #[error("landmark {landmark}: yüz indeksi {index} aralık dışında (yüz sayısı: {face_count})")]
    LandmarkFaceOutOfRange {
        /// Landmark sırası.
        landmark: usize,
        /// Aralık dışındaki yüz indeksi.
        index: u32,
        /// Mevcut yüz sayısı.
        face_count: usize,
    },

    /// İskelet ebeveyn tablosu geçersiz (kök -1 değil veya ebeveyn kendinden sonra).
    #[error(
        "eklem {joint}: geçersiz ebeveyn {parent} (kök -1, diğerleri 0 <= parent < joint olmalı)"
    )]
    InvalidParent {
        /// Eklem sırası.
        joint: usize,
        /// Yazılı ebeveyn indeksi.
        parent: i32,
    },

    /// Bir köşenin ağırlık satırı toplamı 1'den çok uzak.
    #[error("köşe {vertex}: ağırlık toplamı {sum}, 1.0 bekleniyordu (±1e-3)")]
    WeightsNotNormalized {
        /// Köşenin sırası.
        vertex: usize,
        /// Hesaplanan satır toplamı.
        sum: f64,
    },

    /// Bir landmark'ın barycentric koordinatları toplamı 1'den çok uzak.
    #[error("landmark {landmark}: barycentric toplamı {sum}, 1.0 bekleniyordu")]
    BarycentricNotNormalized {
        /// Landmark sırası.
        landmark: usize,
        /// Hesaplanan toplam.
        sum: f64,
    },

    /// Model topolojik olarak geçersiz (ör. sıfır köşe veya sıfır eklem).
    #[error("model geçersiz: {reason}")]
    InvalidModel {
        /// Hatanın sözel açıklaması.
        reason: String,
    },

    /// Şekil vektörü modeldekinden uzun.
    #[error("şekil vektörü çok uzun: en fazla {max}, verilen {got}")]
    ShapeTooLong {
        /// Modeldeki şekil bileşeni sayısı.
        max: usize,
        /// Verilen vektörün uzunluğu.
        got: usize,
    },

    /// İfade vektörü modeldekinden uzun.
    #[error("ifade vektörü çok uzun: en fazla {max}, verilen {got}")]
    ExpressionTooLong {
        /// Modeldeki ifade bileşeni sayısı.
        max: usize,
        /// Verilen vektörün uzunluğu.
        got: usize,
    },

    /// Poz vektörünün uzunluğu eklem sayısıyla uyuşmuyor.
    #[error("poz vektörü uzunluğu {got}, eklem sayısı {expected} olmalı")]
    PoseLength {
        /// Modeldeki eklem sayısı.
        expected: usize,
        /// Verilen poz uzunluğu.
        got: usize,
    },
}
