//! Ölçek tahmini (SER-7): iris / IPD önseli ve `estimated` bayrağı.
//!
//! Tek görüntüde ölçek gözlenemez: sahne `s` ile ölçeklenip öteleme de `s`
//! ile çarpılırsa (`X' = s·X`, `t' = s·t`) izdüşüm aynı kalır. Fit şekil
//! uzayının ortalama ölçeğini seçer; metrik ölçek dış bilgiyle belirlenir.
//!
//! Ürün kuralı: ölçü (mm) yalnız gerçek bir ölçümle (bilinen IPD) doğrulanmışsa
//! `estimated = false` olur. Nüfus önseliyle (iris çapı, IPD) bulunan ölçek
//! `estimated = true` taşır ve arayüz bunu "tahmini" göstermek zorundadır.
//!
//! Geometri metredir; önsel ve girdi mesafeleri mm'dir, dönüşüm burada yapılır.

use crate::error::FitError;
use crate::problem::check_intrinsics;

/// Gözün göz çifti içindeki tarafı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eye {
    /// Sol göz.
    Left,
    /// Sağ göz.
    Right,
}

/// Ölçeğin hangi bilgiden çıkarıldığı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleSource {
    /// Ölçülmüş gerçek IPD.
    KnownIpd,
    /// Yalnız iris gözlem(ler)i.
    Iris,
    /// Nüfus IPD önseli (iris gözlemi yok).
    IpdPrior,
    /// İris ve IPD önseli log-ölçekte ters varyansla birleştirildi.
    Combined,
}

/// Nüfus önselleri.
///
/// Değerler genel antropometri literatürüne dayanan yaklaşık değerlerdir;
/// kesin kaynak ve belirsizlikler SER-7 ADR'sinde netleşecek.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScalePriors {
    /// Görünür iris (horizontal visible iris diameter) çapı, mm (yaklaşık 11,7).
    pub iris_diameter_mm: f64,
    /// İris çapı standart sapması, mm (yaklaşık 0,5).
    pub iris_sigma_mm: f64,
    /// Yetişkin göz merkezleri arası mesafe (IPD), mm (yaklaşık 63).
    pub ipd_mm: f64,
    /// IPD standart sapması, mm (yaklaşık 3,5).
    pub ipd_sigma_mm: f64,
    /// İris gözlemi varken IPD önseli de log-ölçekte birleştirilsin mi.
    pub combine_ipd_prior: bool,
}

impl Default for ScalePriors {
    fn default() -> Self {
        Self {
            iris_diameter_mm: 11.7,
            iris_sigma_mm: 0.5,
            ipd_mm: 63.0,
            ipd_sigma_mm: 3.5,
            combine_ipd_prior: true,
        }
    }
}

/// Görüntüde ölçülen iris yarıçapı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IrisObservation {
    /// Göz tarafı.
    pub eye: Eye,
    /// İris yarıçapı, piksel.
    pub radius_px: f64,
}

/// Ölçek tahmini girdisi.
///
/// Göz merkezleri fit'in (ölçeksiz) model uzayındadır, metre. Kamera dönüşümü
/// `p_c = R·p + t`.
#[derive(Debug, Clone, Copy)]
pub struct ScaleInput<'a> {
    /// İçsel parametreler `(fx, fy, cx, cy)`.
    pub intrinsics: (f64, f64, f64, f64),
    /// Fit'in kamera dönüşü.
    pub rotation: [[f64; 3]; 3],
    /// Fit'in kamera ötelemesi, metre.
    pub translation: [f64; 3],
    /// Sol göz merkezi, model uzayı.
    pub left_eye_model: [f64; 3],
    /// Sağ göz merkezi, model uzayı.
    pub right_eye_model: [f64; 3],
    /// İris gözlemleri (boş olabilir).
    pub iris: &'a [IrisObservation],
    /// Ölçülmüş gerçek IPD, mm.
    pub known_ipd_mm: Option<f64>,
}

/// Ölçek tahmini.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleEstimate {
    /// Ölçek çarpanı `s` (sonlu, > 0).
    pub scale: f64,
    /// Göreli standart sapma (`σ_s / s`, log-ölçekte yaklaşık).
    pub sigma_rel: f64,
    /// Kaynak.
    pub source: ScaleSource,
    /// `true` ise ölçek nüfus önseline dayanır ve "tahmini" gösterilmelidir.
    pub estimated: bool,
}

/// Bilinen IPD kullanıldığında göreli belirsizlik.
const KNOWN_IPD_SIGMA_REL: f64 = 0.01;
/// İris yarıçapı ölçüm belirsizliği, piksel.
const IRIS_RADIUS_SIGMA_PX: f64 = 0.5;
/// Gözler arası en küçük kabul edilen mesafe, metre.
const MIN_EYE_DISTANCE: f64 = 1e-6;

fn finite_vec(values: &[f64], name: &'static str) -> Result<(), FitError> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(FitError::NonFinite { name })
    }
}

fn depth(input: &ScaleInput, point: &[f64; 3]) -> f64 {
    let r = &input.rotation[2];
    r[0] * point[0] + r[1] * point[1] + r[2] * point[2] + input.translation[2]
}

fn positive(value: f64, name: &str) -> Result<(), FitError> {
    if value.is_finite() && value > 0.0 {
        Ok(())
    } else {
        Err(FitError::InvalidConfig {
            reason: format!("{name} sonlu ve > 0 olmalı"),
        })
    }
}

/// Ölçeği tahmin eder.
///
/// * `known_ipd_mm` varsa `s = known_ipd / ipd_fit`; `estimated = false`, kaynak
///   [`ScaleSource::KnownIpd`], diğer girdiler yok sayılır.
/// * İris gözlemleri varsa her biri için göz merkezinin fit derinliği
///   `z_fit = (R·eye + t).z` ve ölçülen derinlik `z_iris = fx·(D/2)/radius_px`
///   (kare piksel varsayımı: yalnız `fx` kullanılır) bulunur, `s_i = z_iris /
///   z_fit`. Gözlemler log-ölçekte yalnız bağımsız ölçüm gürültüsüyle
///   (`0,5 px / radius_px`) ters varyans ağırlıklı birleştirilir. İris çapı
///   önseli aynı kişiye ait olduğundan ORTAKTIR: toplam belirsizlik
///   `sqrt(ölçüm² + (σ_D/D)²)`, yani gözlem sayısıyla ortak önselin altına
///   inmez. Yalnız iris kullanıldıysa [`ScaleSource::Iris`].
/// * `combine_ipd_prior` açıksa IPD önseli (iris boyu önselinden bağımsız) da
///   log-ölçekte ters varyansla birleştirilir: [`ScaleSource::Combined`].
/// * İris yoksa `s = ipd_mm / ipd_fit`, belirsizlik `σ_ipd / ipd`
///   ([`ScaleSource::IpdPrior`]).
///
/// `ipd_fit`, model uzayında göz merkezleri arası mesafedir (mm).
///
/// # Errors
///
/// Sonlu olmayan değer, `radius_px <= 0`, çakışık gözler, `z_fit <= 0` veya
/// geçersiz önsel/içsel parametre durumunda [`FitError`].
pub fn estimate_scale(input: &ScaleInput, priors: &ScalePriors) -> Result<ScaleEstimate, FitError> {
    check_intrinsics(input.intrinsics)?;
    finite_vec(&input.translation, "öteleme")?;
    finite_vec(&input.rotation.concat(), "dönüş")?;
    finite_vec(&input.left_eye_model, "sol göz")?;
    finite_vec(&input.right_eye_model, "sağ göz")?;

    let ipd_fit_mm = {
        let d: f64 = (0..3)
            .map(|i| (input.left_eye_model[i] - input.right_eye_model[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        if d < MIN_EYE_DISTANCE {
            return Err(FitError::InvalidConfig {
                reason: "gözler çakışık".to_string(),
            });
        }
        d * 1000.0
    };

    if let Some(known) = input.known_ipd_mm {
        positive(known, "known_ipd_mm")?;
        return Ok(ScaleEstimate {
            scale: known / ipd_fit_mm,
            sigma_rel: KNOWN_IPD_SIGMA_REL,
            source: ScaleSource::KnownIpd,
            estimated: false,
        });
    }

    if input.iris.is_empty() {
        positive(priors.ipd_mm, "ipd_mm")?;
        positive(priors.ipd_sigma_mm, "ipd_sigma_mm")?;
        return Ok(ScaleEstimate {
            scale: priors.ipd_mm / ipd_fit_mm,
            sigma_rel: priors.ipd_sigma_mm / priors.ipd_mm,
            source: ScaleSource::IpdPrior,
            estimated: true,
        });
    }

    positive(priors.iris_diameter_mm, "iris_diameter_mm")?;
    positive(priors.iris_sigma_mm, "iris_sigma_mm")?;
    let fx = input.intrinsics.0;
    let radius_m = priors.iris_diameter_mm * 0.5 * 1e-3;
    let prior_rel = priors.iris_sigma_mm / priors.iris_diameter_mm;

    let (mut weight_sum, mut log_sum) = (0.0, 0.0);
    for obs in input.iris {
        if !(obs.radius_px.is_finite() && obs.radius_px > 0.0) {
            return Err(FitError::InvalidConfig {
                reason: "iris yarıçapı sonlu ve > 0 olmalı".to_string(),
            });
        }
        let eye = match obs.eye {
            Eye::Left => &input.left_eye_model,
            Eye::Right => &input.right_eye_model,
        };
        let z_fit = depth(input, eye);
        if z_fit <= 0.0 {
            return Err(FitError::PointsBehindCamera);
        }
        let z_iris = fx * radius_m / obs.radius_px;
        let sigma = IRIS_RADIUS_SIGMA_PX / obs.radius_px;
        let weight = 1.0 / (sigma * sigma);
        weight_sum += weight;
        log_sum += weight * (z_iris / z_fit).ln();
    }
    let mut log_scale = log_sum / weight_sum;
    let measurement_var = 1.0 / weight_sum;
    let iris_var = measurement_var + prior_rel * prior_rel;
    let mut total_var = iris_var;
    let mut source = ScaleSource::Iris;

    if priors.combine_ipd_prior {
        positive(priors.ipd_mm, "ipd_mm")?;
        positive(priors.ipd_sigma_mm, "ipd_sigma_mm")?;
        let ipd_rel = priors.ipd_sigma_mm / priors.ipd_mm;
        let ipd_var = ipd_rel * ipd_rel;
        let ipd_log = (priors.ipd_mm / ipd_fit_mm).ln();
        let (w_iris, w_ipd) = (1.0 / iris_var, 1.0 / ipd_var);
        log_scale = (w_iris * log_scale + w_ipd * ipd_log) / (w_iris + w_ipd);
        total_var = 1.0 / (w_iris + w_ipd);
        source = ScaleSource::Combined;
    }
    let scale = log_scale.exp();
    if !(scale.is_finite() && scale > 0.0) {
        return Err(FitError::Numerical {
            reason: "ölçek sonlu ve > 0 değil".to_string(),
        });
    }
    Ok(ScaleEstimate {
        scale,
        sigma_rel: total_var.sqrt(),
        source,
        estimated: true,
    })
}

/// Sahneyi ölçekler: `X' = s·X`, `t' = s·t`. Kamera izdüşümü değişmez.
pub fn apply_scale(vertices: &mut [[f64; 3]], translation: &mut [f64; 3], scale: f64) {
    for vertex in vertices {
        for value in vertex {
            *value *= scale;
        }
    }
    for value in translation {
        *value *= scale;
    }
}
