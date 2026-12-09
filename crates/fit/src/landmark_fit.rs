//! Tek görüntülü landmark fit'i (SER-6).
//!
//! Bilinmeyenler kamera dönüşü `R` (soldan `R ← exp([δ]×)·R` pertürbasyonu),
//! öteleme `t` ve modelin ilk `n_shape` / `n_expr` katsayılarıdır. İçsel
//! parametreler bilinir. Problem, analitik Jacobian'lı Levenberg–Marquardt
//! (Marquardt ölçekli sönümleme + Cholesky) ile çözülür; istenirse Huber IRLS
//! ağırlıkları uygulanır.

use nalgebra::DVector;
use naso_facemodel::{FaceModel, FaceParams};

use crate::embedding::LandmarkEmbedding;
use crate::error::FitError;
use crate::pnp::pnp_init;
use crate::problem::{
    FitState, LandmarkProblem, check_intrinsics, mat3_from_array, mat3_to_array, residual_vector,
};

/// Fit yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct LandmarkFitConfig {
    /// Kullanılacak şekil bileşeni sayısı (modelin izin verdiği kadar kırpılır).
    pub n_shape: usize,
    /// Kullanılacak ifade bileşeni sayısı (modelin izin verdiği kadar kırpılır).
    pub n_expr: usize,
    /// Şekil düzenleyicisi; piksel² biriminde `shape_reg·|β|²` maliyeti.
    pub shape_reg: f64,
    /// İfade düzenleyicisi; piksel² biriminde `expr_reg·|ψ|²` maliyeti.
    pub expr_reg: f64,
    /// En fazla LM yinelemesi.
    pub max_iters: usize,
    /// Göreli maliyet düşüşü eşiği.
    pub tol: f64,
    /// Huber eşiği (piksel); `None` ise kareler toplamı kullanılır.
    pub huber_px: Option<f64>,
}

impl Default for LandmarkFitConfig {
    fn default() -> Self {
        Self {
            n_shape: 10,
            n_expr: 5,
            shape_reg: 1e-3,
            expr_reg: 1e-3,
            max_iters: 100,
            tol: 1e-10,
            huber_px: None,
        }
    }
}

/// Fit sonucu.
///
/// `params.pose` sıfırdır ve `params.translation` sıfırdır: kamera dönüşü
/// ayrı `rotation` / `translation` alanlarındadır. `params.shape` ve
/// `params.expression`, fit edilen katsayılardır.
#[derive(Debug, Clone, PartialEq)]
pub struct LandmarkFitResult {
    /// Model katsayıları (poz ve öteleme sıfır).
    pub params: FaceParams,
    /// Kamera rotasyonu; satırlar kamera eksenleri.
    pub rotation: [[f64; 3]; 3],
    /// Kamera ötelemesi `t`, metre.
    pub translation: [f64; 3],
    /// Etkin landmark'lar üzerinde piksel RMS hatası.
    pub rms_px: f64,
    /// Yapılan LM yinelemesi sayısı.
    pub iterations: usize,
    /// Göreli maliyet düşüşü eşiğiyle yakınsadı mı.
    pub converged: bool,
}

/// Tek görüntülü landmark fit'i.
///
/// Hedefler `lmk_2d` (piksel), içsel parametreler `intr = (fx, fy, cx, cy)`.
/// `weights` verilirse her landmark için taban ağırlık (0 = kullanma);
/// `huber_px` verilirse IRLS Huber ağırlıkları uygulanır. En az 6 etkin nokta
/// gerekir.
pub fn fit_landmarks(
    model: &FaceModel,
    emb: &LandmarkEmbedding,
    intr: (f64, f64, f64, f64),
    lmk_2d: &[[f64; 2]],
    weights: Option<&[f64]>,
    cfg: &LandmarkFitConfig,
) -> Result<LandmarkFitResult, FitError> {
    check_intrinsics(intr)?;
    if lmk_2d.len() != emb.len() {
        return Err(FitError::LengthMismatch {
            name: "hedef landmark",
            expected: emb.len(),
            got: lmk_2d.len(),
        });
    }
    if emb.is_empty() {
        return Err(FitError::NotEnoughPoints { min: 6, got: 0 });
    }
    if !lmk_2d.iter().flatten().all(|value| value.is_finite()) {
        return Err(FitError::NonFinite {
            name: "hedef landmark",
        });
    }

    let base_weights: Vec<f64> = match weights {
        Some(values) => {
            if values.len() != emb.len() {
                return Err(FitError::LengthMismatch {
                    name: "ağırlık",
                    expected: emb.len(),
                    got: values.len(),
                });
            }
            if !values
                .iter()
                .all(|weight| weight.is_finite() && *weight >= 0.0)
            {
                return Err(FitError::NonFinite { name: "ağırlık" });
            }
            values.to_vec()
        }
        None => vec![1.0; emb.len()],
    };

    let active: Vec<usize> = base_weights
        .iter()
        .enumerate()
        .filter(|(_, weight)| **weight > 0.0)
        .map(|(index, _)| index)
        .collect();
    if active.len() < 6 {
        return Err(FitError::NotEnoughPoints {
            min: 6,
            got: active.len(),
        });
    }

    let n_shape = cfg.n_shape.min(model.shape_count());
    let n_expr = cfg.n_expr.min(model.expr_count());
    let problem = LandmarkProblem::new(
        model,
        emb,
        n_shape,
        n_expr,
        cfg.shape_reg,
        cfg.expr_reg,
        cfg.huber_px,
    )?;

    // Başlangıç: ortalama şekil üzerinde PnP.
    let mean_positions = problem.landmark_positions(&[], &[]);
    let points_3d: Vec<[f64; 3]> = active.iter().map(|&index| mean_positions[index]).collect();
    let points_2d: Vec<[f64; 2]> = active.iter().map(|&index| lmk_2d[index]).collect();
    let (rotation, translation) = pnp_init(&points_3d, &points_2d, intr)?;

    let mut state = FitState::new(rotation, translation, vec![0.0; n_shape], vec![0.0; n_expr]);
    let mut cost = problem.cost(intr, lmk_2d, Some(&base_weights), &state)?;
    let mut mu = 1e-3;
    let mut iterations = 0;
    let mut converged = false;

    for _ in 0..cfg.max_iters {
        iterations += 1;
        let evaluation = problem
            .evaluate(intr, lmk_2d, Some(&base_weights), &state)
            .ok_or(FitError::PointsBehindCamera)?;
        let residuals = residual_vector(evaluation.residuals);
        let jacobian = evaluation.jacobian;
        let normal = jacobian.transpose() * &jacobian;
        let gradient = jacobian.transpose() * &residuals;
        let parameter_count = problem.parameter_count();
        let mut damped = normal.clone();
        for index in 0..parameter_count {
            let diagonal = damped[(index, index)];
            damped[(index, index)] = diagonal + mu * (diagonal + 1e-12);
        }
        let Some(cholesky) = damped.cholesky() else {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
            continue;
        };
        let step: DVector<f64> = cholesky.solve(&(-&gradient));
        if !step.iter().all(|value| value.is_finite()) {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
            continue;
        }

        let increment = mat3_from_array(&naso_facemodel::rodrigues([step[0], step[1], step[2]]));
        let mut candidate = state.clone();
        candidate.rotation = mat3_to_array(&(increment * mat3_from_array(&state.rotation)));
        candidate.translation = [
            state.translation[0] + step[3],
            state.translation[1] + step[4],
            state.translation[2] + step[5],
        ];
        for (component, value) in candidate.beta.iter_mut().enumerate() {
            *value += step[6 + component];
        }
        for (component, value) in candidate.psi.iter_mut().enumerate() {
            *value += step[6 + n_shape + component];
        }

        let candidate_cost = problem.cost(intr, lmk_2d, Some(&base_weights), &candidate)?;
        if candidate_cost.is_finite() && candidate_cost <= cost {
            let relative = if cost > 0.0 {
                (cost - candidate_cost) / cost
            } else {
                0.0
            };
            state = candidate;
            cost = candidate_cost;
            if relative < cfg.tol || step.norm() < 1e-14 {
                converged = true;
                break;
            }
            mu = (mu * 0.3).max(1e-12);
        } else {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
        }
    }

    let pixel_errors = problem.pixel_errors(intr, lmk_2d, &state)?;
    let mut sum = 0.0;
    let mut count = 0;
    for &index in &active {
        sum += pixel_errors[index] * pixel_errors[index];
        count += 1;
    }
    let rms_px = if count > 0 {
        (sum / count as f64).sqrt()
    } else {
        0.0
    };

    Ok(LandmarkFitResult {
        params: FaceParams {
            shape: state.beta,
            expression: state.psi,
            pose: vec![[0.0; 3]; model.joint_count()],
            translation: [0.0; 3],
        },
        rotation: state.rotation,
        translation: state.translation,
        rms_px,
        iterations,
        converged,
    })
}
