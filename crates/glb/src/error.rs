//! GLB okuma/yazma hataları.

use naso_mesh::MeshError;
use thiserror::Error;

/// GLB okuma/yazma ve doğrulama hataları.
#[derive(Debug, Error)]
pub enum GlbError {
    /// Dosya giriş/çıkış hatası.
    #[error("dosya giriş/çıkış hatası: {0}")]
    Io(#[from] std::io::Error),

    /// JSON üretme/ayrıştırma hatası.
    #[error("JSON hatası: {0}")]
    Json(#[from] serde_json::Error),

    /// Okunan mesh `TriMesh::validate` doğrulamasından geçemedi.
    #[error("mesh doğrulama hatası: {0}")]
    Mesh(#[from] MeshError),

    /// GLB verisi başlık için bile çok kısa.
    #[error("GLB verisi çok kısa: {len} bayt (en az 12 gerekli)")]
    TooShort {
        /// Mevcut bayt sayısı.
        len: usize,
    },

    /// Sihirli sayı `"glTF"` değil.
    #[error("GLB sihirli sayısı hatalı: 0x{found:08X} (beklenen 0x46546C67)")]
    BadMagic {
        /// Bulunan sihirli sayı.
        found: u32,
    },

    /// GLB sürümü 2 değil.
    #[error("desteklenmeyen GLB sürümü: {found} (beklenen 2)")]
    UnsupportedVersion {
        /// Bulunan sürüm numarası.
        found: u32,
    },

    /// Başlıktaki toplam uzunluk gerçek bayt sayısıyla uyuşmuyor.
    #[error("başlıktaki uzunluk {declared}, gerçek uzunluk {actual}")]
    LengthMismatch {
        /// Başlıkta bildirilen uzunluk.
        declared: u32,
        /// Gerçek bayt sayısı.
        actual: usize,
    },

    /// Yazılacak dosya `u32` uzunluk sınırını aşıyor.
    #[error("dosya çok büyük: {len} bayt u32 sınırını aşıyor")]
    FileTooLarge {
        /// Yazılmak istenen toplam uzunluk.
        len: usize,
    },

    /// Chunk başlığı (8 bayt) eksik.
    #[error("chunk başlığı eksik veya kırpılmış (konum {offset})")]
    TruncatedChunk {
        /// Chunk başlığının başladığı konum.
        offset: usize,
    },

    /// Chunk verisi bildirilen uzunluktan kısa.
    #[error("chunk verisi kırpılmış: konum {offset}, uzunluk {length}, kalan {available}")]
    ChunkOutOfBounds {
        /// Chunk verisinin başladığı konum.
        offset: usize,
        /// Bildirilen chunk uzunluğu.
        length: usize,
        /// Gerçekte kalan bayt sayısı.
        available: usize,
    },

    /// Chunk uzunluğu 4'ün katı değil.
    #[error("chunk uzunluğu {length} 4'ün katı değil")]
    UnalignedChunk {
        /// Hatalı chunk uzunluğu.
        length: usize,
    },

    /// İlk chunk JSON değil veya hiç JSON chunk yok.
    #[error("JSON chunk bulunamadı veya ilk chunk JSON değil")]
    MissingJsonChunk,

    /// Birden fazla JSON chunk var.
    #[error("birden fazla JSON chunk var")]
    DuplicateJsonChunk,

    /// JSON chunk ilk chunk değil.
    #[error("JSON chunk ilk chunk olmalı")]
    JsonChunkNotFirst,

    /// Birden fazla BIN chunk var.
    #[error("birden fazla BIN chunk var")]
    DuplicateBinChunk,

    /// Chunk tipi bilinmiyor.
    #[error("bilinmeyen chunk tipi: 0x{found:08X}")]
    UnknownChunk {
        /// Bulunan chunk tipi.
        found: u32,
    },

    /// `asset.version` 2.x değil.
    #[error("desteklenmeyen glTF sürümü: \"{found}\" (2.x bekleniyor)")]
    UnsupportedAssetVersion {
        /// Bulunan sürüm metni.
        found: String,
    },

    /// GLB içinde mesh yok.
    #[error("GLB içinde mesh yok")]
    NoMesh,

    /// Mesh içinde primitive yok.
    #[error("mesh içinde primitive yok")]
    NoPrimitive,

    /// Primitive modu `TRIANGLES` değil.
    #[error("desteklenmeyen primitive modu: {found} (yalnız 4 = TRIANGLES)")]
    UnsupportedMode {
        /// Bulunan mod numarası.
        found: u32,
    },

    /// Zorunlu köşe özniteliği eksik.
    #[error("{name} özniteliği eksik")]
    MissingAttribute {
        /// Eksik özniteliğin adı.
        name: &'static str,
    },

    /// Köşe özniteliğinin tipi beklenenden farklı.
    #[error("{name} özniteliği {expected} olmalı, bulunan {found}")]
    AttributeType {
        /// Özniteliğin adı.
        name: &'static str,
        /// Beklenen glTF tipi.
        expected: &'static str,
        /// Bulunan glTF tipi.
        found: String,
    },

    /// Accessor'ın glTF tipi desteklenmiyor.
    #[error("{what}: desteklenmeyen accessor tipi {found}")]
    UnsupportedAccessorType {
        /// Hangi verinin okunduğu.
        what: &'static str,
        /// Bulunan glTF tipi.
        found: String,
    },

    /// Desteklenmeyen accessor `componentType` değeri.
    #[error("{what}: desteklenmeyen componentType {found}")]
    UnsupportedComponentType {
        /// Hangi verinin okunduğu.
        what: &'static str,
        /// Bulunan `componentType`.
        found: u32,
    },

    /// Sparse accessor desteklenmiyor.
    #[error("{what}: sparse accessor desteklenmiyor")]
    SparseNotSupported {
        /// Hangi verinin okunduğu.
        what: &'static str,
    },

    /// `normalized` accessor desteklenmiyor.
    #[error("{what}: normalized accessor desteklenmiyor")]
    NormalizedNotSupported {
        /// Hangi verinin okunduğu.
        what: &'static str,
    },

    /// Accessor indeksi aralık dışında.
    #[error("{what}: accessor {index} aralık dışında")]
    AccessorOutOfRange {
        /// Hangi verinin okunduğu.
        what: &'static str,
        /// Aralık dışındaki accessor indeksi.
        index: usize,
    },

    /// Accessor bir `bufferView` içermiyor.
    #[error("{what}: accessor bufferView içermiyor")]
    MissingBufferView {
        /// Hangi verinin okunduğu.
        what: &'static str,
    },

    /// BufferView indeksi aralık dışında.
    #[error("bufferView {index} aralık dışında")]
    BufferViewOutOfRange {
        /// Aralık dışındaki bufferView indeksi.
        index: usize,
    },

    /// BufferView BIN chunk sınırlarının dışında.
    #[error(
        "bufferView {index} BIN verisinin dışında (offset {offset}, uzunluk {length}, veri {available})"
    )]
    BufferViewOutOfBounds {
        /// Hatalı bufferView indeksi.
        index: usize,
        /// BufferView byteOffset değeri.
        offset: usize,
        /// BufferView byteLength değeri.
        length: usize,
        /// BIN verisinin uzunluğu.
        available: usize,
    },

    /// `byteStride` bir elemanın boyutundan küçük.
    #[error("byteStride {stride}, eleman boyutu {element} için küçük")]
    InvalidByteStride {
        /// Bildirilen adım.
        stride: usize,
        /// Bir elemanın boyutu.
        element: usize,
    },

    /// Accessor BIN sınırlarının dışında.
    #[error("accessor ({what}) BIN sınırlarını aşıyor")]
    AccessorOutOfBounds {
        /// Hangi verinin okunduğu.
        what: &'static str,
    },

    /// Boyut hesaplaması taştı.
    #[error("boyut hesaplaması taştı")]
    Overflow,

    /// Harici URI (dosya veya `data:`) desteklenmiyor.
    #[error("harici URI desteklenmiyor ({kind}); yalnız gömülü veri okunur")]
    ExternalUri {
        /// URI taşıyan öğenin türü.
        kind: &'static str,
    },

    /// Buffer indeksi 0 değil; yalnız gömülü tek buffer desteklenir.
    #[error("gömülü olmayan buffer indeksi {index} desteklenmiyor")]
    ExternalBuffer {
        /// Bildirilen buffer indeksi.
        index: usize,
    },

    /// İndeks accessor'ı `SCALAR` değil.
    #[error("indeks accessor'ı SCALAR olmalı, bulunan {found}")]
    IndexNotScalar {
        /// Bulunan glTF tipi.
        found: String,
    },

    /// İndeks sayısı üçün katı değil.
    #[error("indeks sayısı {count} üçün katı değil")]
    InvalidIndexCount {
        /// İndeks sayısı.
        count: usize,
    },

    /// İndekssiz mesh köşe sayısı üçün katı değil.
    #[error("indekssiz mesh köşe sayısı {count} üçün katı değil")]
    InvalidVertexCount {
        /// Köşe sayısı.
        count: usize,
    },

    /// Doku var ama UV koordinatı yok.
    #[error("doku var ama UV yok; gömülü doku için TEXCOORD_0 zorunlu")]
    TextureWithoutUvs,

    /// Doku baytları boş.
    #[error("doku baytları boş")]
    EmptyTexture,

    /// Malzeme indeksi aralık dışında.
    #[error("malzeme {index} aralık dışında")]
    MaterialOutOfRange {
        /// Aralık dışındaki malzeme indeksi.
        index: usize,
    },

    /// Doku indeksi aralık dışında.
    #[error("doku {index} aralık dışında")]
    TextureOutOfRange {
        /// Aralık dışındaki doku indeksi.
        index: usize,
    },

    /// Görüntü indeksi aralık dışında.
    #[error("görüntü {index} aralık dışında")]
    ImageOutOfRange {
        /// Aralık dışındaki görüntü indeksi.
        index: usize,
    },

    /// Doku kaynağı (`source`) belirtilmemiş.
    #[error("doku kaynağı (source) belirtilmemiş")]
    MissingTextureSource,

    /// Görüntü bir `bufferView` içermiyor.
    #[error("görüntü bufferView içermiyor")]
    MissingImageBufferView,

    /// Görüntü `mimeType` içermiyor.
    #[error("görüntü mimeType içermiyor")]
    MissingMimeType,

    /// Köşe koordinatı `f32`'ye sığmıyor.
    #[error("f32'ye sığmayan köşe koordinatı: köşe {vertex}")]
    CoordinateOutOfRange {
        /// Hatalı köşenin sırası.
        vertex: usize,
    },

    /// Buffer `byteLength` değeri BIN verisinden büyük.
    #[error("buffer {index} byteLength {declared}, BIN verisi {available}")]
    BufferTooSmall {
        /// Hatalı buffer indeksi.
        index: usize,
        /// Bildirilen uzunluk.
        declared: usize,
        /// BIN verisinin uzunluğu.
        available: usize,
    },
}
