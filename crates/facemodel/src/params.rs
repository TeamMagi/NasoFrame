//! Değerlendirme parametreleri ve çıktısı.

use crate::FaceModel;

/// Değerlendirme parametreleri.
///
/// `shape` ve `expression` modeldekinden kısa olabilir; eksik bileşenler sıfır
/// sayılır. `pose` tam olarak `J` adet eksen-açı (Rodrigues) vektörü içermelidir.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceParams {
    /// Şekil katsayıları `β`; uzunluk `<= S`.
    pub shape: Vec<f64>,
    /// İfade katsayıları `ψ`; uzunluk `<= E`.
    pub expression: Vec<f64>,
    /// Eklem başına eksen-açı vektörü; uzunluk tam olarak `J`.
    pub pose: Vec<[f64; 3]>,
    /// Tüm modele uygulanan öteleme, metre.
    pub translation: [f64; 3],
}

impl FaceParams {
    /// Modelin boyutlarına uygun sıfır parametreleri üretir.
    ///
    /// Şekil ve ifade vektörleri tam uzunlukta sıfırla doldurulur, tüm pozlar
    /// sıfır vektörüdür, öteleme yoktur.
    pub fn zeros(model: &FaceModel) -> Self {
        Self {
            shape: vec![0.0; model.shape_count()],
            expression: vec![0.0; model.expr_count()],
            pose: vec![[0.0; 3]; model.joint_count()],
            translation: [0.0; 3],
        }
    }
}

/// Değerlendirme çıktısı.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceOutput {
    /// Pozlanmış köşeler `[N,3]`, metre.
    pub vertices: Vec<[f64; 3]>,
    /// Pozlanmış eklem konumları `[J,3]`, metre.
    pub joints: Vec<[f64; 3]>,
}
