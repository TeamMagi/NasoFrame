//! Seyrek kare matris.

/// Seyrek kare matris; üçlü (satır, sütun, değer) listesiyle tutulur.
///
/// Aynı `(i, j)` birden fazla üçlüde geçebilir; değerler toplanır.
#[derive(Debug, Clone)]
pub struct SparseMatrix {
    /// Matrisin boyutu (satır = sütun = `n`).
    pub n: usize,

    /// `(satır, sütun, değer)` üçlüleri; aynı hücreye düşenler toplanır.
    pub triplets: Vec<(u32, u32, f64)>,
}

impl SparseMatrix {
    /// `y = A * x` çarpımı.
    ///
    /// # Panikler
    ///
    /// `x.len() != self.n` ise panikler.
    pub fn mul_vec(&self, x: &[f64]) -> Vec<f64> {
        assert_eq!(x.len(), self.n, "x uzunluğu matris boyutuyla eşleşmeli");
        let mut y = vec![0.0; self.n];
        for &(row, column, value) in &self.triplets {
            y[row as usize] += value * x[column as usize];
        }
        y
    }

    /// Seyrek matrisi yoğun `n x n` matrise çevirir.
    ///
    /// Yalnız testlerdeki küçük matrisler içindir.
    pub fn to_dense(&self) -> Vec<Vec<f64>> {
        let mut dense = vec![vec![0.0; self.n]; self.n];
        for &(row, column, value) in &self.triplets {
            dense[row as usize][column as usize] += value;
        }
        dense
    }
}
