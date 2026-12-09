//! Mesh doğrulama ve işlem hataları.

use thiserror::Error;

/// Mesh verisiyle ilgili hatalar.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MeshError {
    /// Yüzdeki bir köşe indeksi `positions` aralığının dışında.
    #[error("yüz {face} indeksi {index} aralık dışında (köşe sayısı: {vertex_count})")]
    FaceIndexOutOfRange {
        /// Hatalı yüzün sırası.
        face: usize,
        /// Aralık dışındaki köşe indeksi.
        index: u32,
        /// Mevcut köşe sayısı.
        vertex_count: usize,
    },

    /// Yüz aynı köşe indeksini iki kez kullanıyor.
    #[error("yüz {face} dejenere: aynı köşe indeksi birden fazla kez kullanılmış")]
    DegenerateFace {
        /// Dejenere yüzün sırası.
        face: usize,
    },

    /// Bir köşe özelliğinin uzunluğu köşe sayısıyla uyuşmuyor.
    #[error("{name} uzunluğu {got}, beklenen {expected}")]
    AttributeLength {
        /// Özelliğin adı (`uvs` veya `normals`).
        name: &'static str,
        /// Beklenen uzunluk (köşe sayısı).
        expected: usize,
        /// Bulunan uzunluk.
        got: usize,
    },

    /// Bir köşe koordinatı NaN veya sonsuz.
    #[error("köşe {vertex} koordinatı NaN veya sonsuz")]
    NonFinite {
        /// Hatalı köşenin sırası.
        vertex: usize,
    },
}
