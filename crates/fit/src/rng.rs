//! Sabit tohumlu, dış bağımlılıksız küçük rastgelelik kaynağı.
//!
//! `SplitMix64` üreteci ve Box–Muller dönüşümü ile normal dağılım. Aynı tohum
//! her zaman aynı diziyi verir; sentetik fikstürlerin determinizmi buna dayanır.

use std::f64::consts::TAU;

/// SplitMix64 üreteci.
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Tohumdan üreteç kurar.
    pub(crate) fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// 64 bit değer üretir.
    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `[0, 1)` aralığında düzgün dağılmış değer.
    pub(crate) fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Ortalaması 0, standart sapması 1 olan normal değer (Box–Muller).
    pub(crate) fn normal(&mut self) -> f64 {
        let u1 = self.uniform().max(f64::MIN_POSITIVE);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (TAU * u2).cos()
    }

    /// Verilen standart sapmayla normal değer.
    pub(crate) fn normal_scaled(&mut self, sigma: f64) -> f64 {
        sigma * self.normal()
    }
}
