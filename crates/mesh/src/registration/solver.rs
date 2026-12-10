//! CSR seyrek matris ve Jacobi önkoşullu eşlenik gradyan çözücü.

use crate::sparse::SparseMatrix;

/// Sıkıştırılmış satır (CSR) seyrek matris; dikdörtgen olabilir.
#[derive(Debug, Clone)]
pub struct Csr {
    /// Satır sayısı.
    pub nrows: usize,
    /// Sütun sayısı.
    pub ncols: usize,
    row_ptr: Vec<usize>,
    col_idx: Vec<u32>,
    values: Vec<f64>,
}

/// Eşlenik gradyan çalışmasının özeti.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CgReport {
    /// Yapılan yineleme sayısı.
    pub iterations: usize,
    /// Son göreli artık `‖r‖ / ‖b‖` (b = 0 ise mutlak artık).
    pub relative_residual: f64,
    /// Tolerans sağlandı mı.
    pub converged: bool,
}

impl Csr {
    /// `(satır, sütun, değer)` üçlülerinden CSR kurar; aynı hücredekiler toplanır.
    ///
    /// # Panikler
    ///
    /// Aralık dışı satır/sütun indeksinde panikler.
    pub fn from_triplets(nrows: usize, ncols: usize, triplets: &[(u32, u32, f64)]) -> Self {
        let mut sorted: Vec<(u32, u32, f64)> = triplets.to_vec();
        for &(r, c, _) in &sorted {
            assert!(
                (r as usize) < nrows && (c as usize) < ncols,
                "üçlü aralık dışı"
            );
        }
        sorted.sort_by_key(|&(r, c, _)| (r, c));
        let mut row_ptr = vec![0_usize; nrows + 1];
        let mut col_idx: Vec<u32> = Vec::with_capacity(sorted.len());
        let mut values: Vec<f64> = Vec::with_capacity(sorted.len());
        let mut last: Option<(u32, u32)> = None;
        for &(r, c, v) in &sorted {
            if last == Some((r, c)) {
                *values.last_mut().expect("önceki değer var") += v;
            } else {
                col_idx.push(c);
                values.push(v);
                row_ptr[r as usize + 1] += 1;
                last = Some((r, c));
            }
        }
        for i in 0..nrows {
            row_ptr[i + 1] += row_ptr[i];
        }
        Self {
            nrows,
            ncols,
            row_ptr,
            col_idx,
            values,
        }
    }

    /// Kare [`SparseMatrix`]'ten CSR kurar.
    pub fn from_sparse(m: &SparseMatrix) -> Self {
        Self::from_triplets(m.n, m.n, &m.triplets)
    }

    /// Saklanan (tekrarsız) girdi sayısı.
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// `y = A x`.
    pub fn mul_vec(&self, x: &[f64], y: &mut [f64]) {
        for (r, out) in y.iter_mut().enumerate().take(self.nrows) {
            let mut s = 0.0;
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                s += self.values[k] * x[self.col_idx[k] as usize];
            }
            *out = s;
        }
    }

    /// `y = Aᵀ x`.
    pub fn mul_t_vec(&self, x: &[f64], y: &mut [f64]) {
        y[..self.ncols].fill(0.0);
        for (r, &xr) in x.iter().enumerate().take(self.nrows) {
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                y[self.col_idx[k] as usize] += self.values[k] * xr;
            }
        }
    }

    /// `AᵀA` köşegeni (sütun kare normları).
    fn normal_diag(&self) -> Vec<f64> {
        let mut d = vec![0.0; self.ncols];
        for (k, &c) in self.col_idx.iter().enumerate() {
            d[c as usize] += self.values[k] * self.values[k];
        }
        d
    }

    fn diag(&self) -> Vec<f64> {
        let mut d = vec![0.0; self.nrows];
        for (r, out) in d.iter_mut().enumerate() {
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                if self.col_idx[k] as usize == r {
                    *out += self.values[k];
                }
            }
        }
        d
    }
}

fn dotp(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Jacobi önkoşullu CG: `apply(x, y)` SPD operatörü `y = S x` hesaplar.
fn pcg<F: FnMut(&[f64], &mut [f64])>(
    mut apply: F,
    diag: &[f64],
    rhs: &[f64],
    x: &mut [f64],
    tol: f64,
    max_iter: usize,
) -> CgReport {
    let n = rhs.len();
    let inv: Vec<f64> = diag
        .iter()
        .map(|&d| if d.abs() > 1e-300 { 1.0 / d } else { 1.0 })
        .collect();
    let bnorm = dotp(rhs, rhs).sqrt();
    let scale = if bnorm > 0.0 { bnorm } else { 1.0 };
    let mut sx = vec![0.0; n];
    apply(x, &mut sx);
    let mut r: Vec<f64> = rhs.iter().zip(&sx).map(|(b, s)| b - s).collect();
    let mut rel = dotp(&r, &r).sqrt() / scale;
    if rel < tol {
        return CgReport {
            iterations: 0,
            relative_residual: rel,
            converged: true,
        };
    }
    let mut z: Vec<f64> = r.iter().zip(&inv).map(|(a, b)| a * b).collect();
    let mut p = z.clone();
    let mut rz = dotp(&r, &z);
    let mut sp = vec![0.0; n];
    for it in 1..=max_iter {
        apply(&p, &mut sp);
        let psp = dotp(&p, &sp);
        if psp <= 0.0 || !psp.is_finite() {
            return CgReport {
                iterations: it - 1,
                relative_residual: rel,
                converged: false,
            };
        }
        let alpha = rz / psp;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * sp[i];
        }
        rel = dotp(&r, &r).sqrt() / scale;
        if rel < tol {
            return CgReport {
                iterations: it,
                relative_residual: rel,
                converged: true,
            };
        }
        for i in 0..n {
            z[i] = r[i] * inv[i];
        }
        let rz_new = dotp(&r, &z);
        let beta = rz_new / rz;
        rz = rz_new;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
    }
    CgReport {
        iterations: max_iter,
        relative_residual: rel,
        converged: false,
    }
}

/// Simetrik pozitif tanımlı `A x = b` sistemini Jacobi önkoşullu CG ile çözer.
///
/// `x` girişte başlangıç tahminidir (ısıl başlangıç), çıkışta çözümdür.
/// Göreli artık `< tol` veya `max_iter` ile durur.
pub fn solve_spd(a: &Csr, b: &[f64], x: &mut [f64], tol: f64, max_iter: usize) -> CgReport {
    assert_eq!(a.nrows, a.ncols, "SPD sistem kare olmalı");
    assert_eq!(b.len(), a.nrows);
    assert_eq!(x.len(), a.nrows);
    let diag = a.diag();
    pcg(|v, out| a.mul_vec(v, out), &diag, b, x, tol, max_iter)
}

/// `min ‖A x − b‖²` problemini normal denklemlerle (`AᵀA x = Aᵀb`) çözer.
///
/// `AᵀA` açıkça kurulmaz; operatör `Aᵀ(A v)` olarak uygulanır, Jacobi önkoşulu
/// `AᵀA` köşegenidir. `x` ısıl başlangıç tahminidir; çıkışta çözümdür.
pub fn solve_least_squares(
    a: &Csr,
    b: &[f64],
    x: &mut [f64],
    tol: f64,
    max_iter: usize,
) -> CgReport {
    assert_eq!(b.len(), a.nrows);
    assert_eq!(x.len(), a.ncols);
    let diag = a.normal_diag();
    let mut rhs = vec![0.0; a.ncols];
    a.mul_t_vec(b, &mut rhs);
    let mut tmp = vec![0.0; a.nrows];
    pcg(
        |v, out| {
            a.mul_vec(v, &mut tmp);
            a.mul_t_vec(&tmp, out);
        },
        &diag,
        &rhs,
        x,
        tol,
        max_iter,
    )
}
