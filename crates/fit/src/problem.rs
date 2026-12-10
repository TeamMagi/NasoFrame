//! Landmark problemi: model tabanları, artıklar ve analitik Jacobian.
//!
//! Poz sıfırken model köşeleri katsayılarda doğrusaldır:
//! `X = template + shapedirs·β + exprdirs·ψ` (posedirs etkisiz). Bir landmark
//! üçgen içinde barycentric örnek olduğundan landmark konumu da `β, ψ`'de
//! doğrusaldır. [`LandmarkProblem`] bu tabanları bir kez hesaplar; her
//! değerlendirmede yalnız küçük matris çarpımları yapılır.

use nalgebra::{DMatrix, DVector, Matrix2x3, Matrix3, Vector3};
use naso_facemodel::FaceModel;

use crate::embedding::LandmarkEmbedding;
use crate::error::FitError;

/// Fit durumu: kamera dönüşü/ötelemesi ve şekil/ifade katsayıları.
///
/// Dönüş, `p_c = R·X + t` ile dünya (model) uzayından kamera uzayına geçer.
/// `beta` ve `psi`, modelin ilk `n_shape` / `n_expr` bileşenlerine karşılık
/// gelir; kısa vektörlerde eksik katsayılar sıfır sayılır.
#[derive(Debug, Clone, PartialEq)]
pub struct FitState {
    /// Kamera rotasyonu; satırlar kamera eksenleri.
    pub rotation: [[f64; 3]; 3],
    /// Kamera ötelemesi `t`, metre.
    pub translation: [f64; 3],
    /// Şekil katsayıları `β`.
    pub beta: Vec<f64>,
    /// İfade katsayıları `ψ`.
    pub psi: Vec<f64>,
}

impl FitState {
    /// Yeni durum kurar.
    pub fn new(
        rotation: [[f64; 3]; 3],
        translation: [f64; 3],
        beta: Vec<f64>,
        psi: Vec<f64>,
    ) -> Self {
        Self {
            rotation,
            translation,
            beta,
            psi,
        }
    }
}

/// Önceden hesaplanmış landmark tabanları ve düzenleyici ayarları.
///
/// Kurulumda her landmark için
/// `X_l = base_l + Σ_k shapedirs_l,k·β_k + Σ_k exprdirs_l,k·ψ_k` tabanları
/// çıkarılır. Artık vektörü `r = w·(proj − hedef)` (2L satır) ardından
/// `sqrt(shape_reg)·β` ve `sqrt(expr_reg)·ψ` satırlarıdır. Parametre vektörü
/// `[δ(3), t(3), β(n_shape), ψ(n_expr)]`; dönüş güncellemesi soldan
/// `R ← exp([δ]×)·R` biçimindedir.
#[derive(Debug, Clone)]
pub struct LandmarkProblem {
    base: Vec<[f64; 3]>,
    shape_dirs: Vec<f64>,
    expr_dirs: Vec<f64>,
    n_shape: usize,
    n_expr: usize,
    shape_reg: f64,
    expr_reg: f64,
    huber_px: Option<f64>,
}

/// Tek bir değerlendirmenin çıktısı.
pub(crate) struct Evaluation {
    pub residuals: Vec<f64>,
    pub jacobian: DMatrix<f64>,
}

/// `[[f64;3];3]` dizisini nalgebra matrisine çevirir.
pub(crate) fn mat3_from_array(m: &[[f64; 3]; 3]) -> Matrix3<f64> {
    Matrix3::from_row_slice(&m.concat())
}

/// nalgebra matrisini `[[f64;3];3]` dizisine çevirir.
pub(crate) fn mat3_to_array(m: &Matrix3<f64>) -> [[f64; 3]; 3] {
    [
        [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
        [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
        [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
    ]
}

/// `v` vektörünün çapraz çarpım matrisi `[v]×`.
pub(crate) fn skew(v: &Vector3<f64>) -> Matrix3<f64> {
    Matrix3::new(0.0, -v[2], v[1], v[2], 0.0, -v[0], -v[1], v[0], 0.0)
}

/// Kamera içsel parametrelerini doğrular.
pub(crate) fn check_intrinsics(intr: (f64, f64, f64, f64)) -> Result<(), FitError> {
    let (fx, fy, cx, cy) = intr;
    if ![fx, fy, cx, cy].iter().all(|value| value.is_finite()) {
        return Err(FitError::NonFinite {
            name: "içsel parametre",
        });
    }
    if fx <= 0.0 || fy <= 0.0 {
        return Err(FitError::InvalidIntrinsics {
            reason: format!("fx/fy pozitif olmalı (fx={fx}, fy={fy})"),
        });
    }
    Ok(())
}

/// Huber etki fonksiyonunun maliyeti `ρ(e)`.
fn huber_cost(e: f64, delta: f64) -> f64 {
    if e <= delta {
        e * e
    } else {
        2.0 * delta * e - delta * delta
    }
}

impl LandmarkProblem {
    /// Modelden ve gömmeden tabanları çıkarır.
    ///
    /// `n_shape` / `n_expr`, modelin bileşen sayısını aşamaz (fit tarafında
    /// kırpılır). Düzenleyici katsayıları negatif olamaz; `huber_px` verilirse
    /// pozitif olmalıdır.
    pub fn new(
        model: &FaceModel,
        emb: &LandmarkEmbedding,
        n_shape: usize,
        n_expr: usize,
        shape_reg: f64,
        expr_reg: f64,
        huber_px: Option<f64>,
    ) -> Result<Self, FitError> {
        if n_shape > model.shape_count() || n_expr > model.expr_count() {
            return Err(FitError::InvalidConfig {
                reason: format!(
                    "istenen bileşen sayısı modeli aşıyor: n_shape={n_shape}/{} n_expr={n_expr}/{}",
                    model.shape_count(),
                    model.expr_count()
                ),
            });
        }
        if !shape_reg.is_finite() || shape_reg < 0.0 || !expr_reg.is_finite() || expr_reg < 0.0 {
            return Err(FitError::InvalidConfig {
                reason: format!("düzenleyici negatif veya sonlu değil ({shape_reg}, {expr_reg})"),
            });
        }
        if let Some(delta) = huber_px
            && (!delta.is_finite() || delta <= 0.0)
        {
            return Err(FitError::InvalidConfig {
                reason: format!("huber_px pozitif olmalı ({delta})"),
            });
        }
        if emb.faces.len() != emb.corners.len() || emb.faces.len() != emb.bary.len() {
            return Err(FitError::Incompatible {
                reason: "gömme alanlarının uzunlukları eşit değil".to_owned(),
            });
        }

        let landmark_count = emb.faces.len();
        let template = model.template();
        let vertex_count = model.vertex_count();
        let shape_count = model.shape_count();
        let expr_count = model.expr_count();
        let shapedirs = model.shapedirs();
        let exprdirs = model.exprdirs();

        let mut base = vec![[0.0_f64; 3]; landmark_count];
        let mut shape_dirs = vec![0.0_f64; landmark_count * 3 * n_shape];
        let mut expr_dirs = vec![0.0_f64; landmark_count * 3 * n_expr];

        for landmark in 0..landmark_count {
            let corners = emb.corners[landmark];
            let weight = emb.bary[landmark];
            if !weight.iter().all(|value| value.is_finite()) {
                return Err(FitError::NonFinite {
                    name: "barycentric koordinat",
                });
            }
            if corners.iter().any(|&index| index as usize >= vertex_count) {
                return Err(FitError::Incompatible {
                    reason: format!("landmark {landmark} köşe indeksi model dışında"),
                });
            }
            for axis in 0..3 {
                let mut value = 0.0;
                for (k, &corner) in corners.iter().enumerate() {
                    value += weight[k] * template[corner as usize][axis];
                }
                base[landmark][axis] = value;

                for component in 0..n_shape {
                    let mut deriv = 0.0;
                    for (k, &corner) in corners.iter().enumerate() {
                        deriv += weight[k]
                            * shapedirs[(corner as usize * 3 + axis) * shape_count + component];
                    }
                    shape_dirs[(landmark * 3 + axis) * n_shape + component] = deriv;
                }
                for component in 0..n_expr {
                    let mut deriv = 0.0;
                    for (k, &corner) in corners.iter().enumerate() {
                        deriv += weight[k]
                            * exprdirs[(corner as usize * 3 + axis) * expr_count + component];
                    }
                    expr_dirs[(landmark * 3 + axis) * n_expr + component] = deriv;
                }
            }
        }

        Ok(Self {
            base,
            shape_dirs,
            expr_dirs,
            n_shape,
            n_expr,
            shape_reg,
            expr_reg,
            huber_px,
        })
    }

    /// Kullanılan şekil bileşen sayısı.
    pub fn n_shape(&self) -> usize {
        self.n_shape
    }

    /// Kullanılan ifade bileşen sayısı.
    pub fn n_expr(&self) -> usize {
        self.n_expr
    }

    /// Landmark sayısı `L`.
    pub fn landmark_count(&self) -> usize {
        self.base.len()
    }

    /// Parametre vektörünün boyutu: `6 + n_shape + n_expr`.
    pub fn parameter_count(&self) -> usize {
        6 + self.n_shape + self.n_expr
    }

    /// Verilen katsayılarla model uzayındaki landmark konumları.
    ///
    /// Kısa `beta` / `psi` dizilerinde eksik katsayılar sıfır sayılır.
    pub fn landmark_positions(&self, beta: &[f64], psi: &[f64]) -> Vec<[f64; 3]> {
        let mut positions = self.base.clone();
        for (landmark, point) in positions.iter_mut().enumerate() {
            for (axis, coordinate) in point.iter_mut().enumerate() {
                let shape_base = (landmark * 3 + axis) * self.n_shape;
                for component in 0..self.n_shape {
                    *coordinate += self.shape_dirs[shape_base + component]
                        * beta.get(component).copied().unwrap_or(0.0);
                }
                let expr_base = (landmark * 3 + axis) * self.n_expr;
                for component in 0..self.n_expr {
                    *coordinate += self.expr_dirs[expr_base + component]
                        * psi.get(component).copied().unwrap_or(0.0);
                }
            }
        }
        positions
    }

    /// Ölçümleri (hedef noktalar ve ağırlıklar) doğrular.
    fn check_measurements(
        &self,
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
    ) -> Result<(), FitError> {
        if targets.len() != self.landmark_count() {
            return Err(FitError::LengthMismatch {
                name: "hedef landmark",
                expected: self.landmark_count(),
                got: targets.len(),
            });
        }
        if !targets.iter().flatten().all(|value| value.is_finite()) {
            return Err(FitError::NonFinite {
                name: "hedef landmark",
            });
        }
        if let Some(weights) = weights {
            if weights.len() != self.landmark_count() {
                return Err(FitError::LengthMismatch {
                    name: "ağırlık",
                    expected: self.landmark_count(),
                    got: weights.len(),
                });
            }
            if !weights
                .iter()
                .all(|weight| weight.is_finite() && *weight >= 0.0)
            {
                return Err(FitError::NonFinite { name: "ağırlık" });
            }
        }
        Ok(())
    }

    /// Tek bir landmark'ın kamera uzayı konumu ve derinliği.
    fn project_landmark(
        &self,
        intr: (f64, f64, f64, f64),
        rotation: &Matrix3<f64>,
        translation: &Vector3<f64>,
        position: Vector3<f64>,
    ) -> Option<(Vector3<f64>, [f64; 2])> {
        let (fx, fy, cx, cy) = intr;
        let camera = rotation * position + translation;
        let z = camera[2];
        if !z.is_finite() || z <= 1e-9 {
            return None;
        }
        Some((camera, [fx * camera[0] / z + cx, fy * camera[1] / z + cy]))
    }

    /// Temel (düzenleyicisiz) artıkları ve toplam maliyeti hesaplar.
    fn residuals_and_cost(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
        state: &FitState,
    ) -> Option<(Vec<f64>, f64)> {
        let landmark_count = self.landmark_count();
        let shape_count = self.n_shape;
        let expr_count = self.n_expr;
        let rotation = mat3_from_array(&state.rotation);
        let translation = Vector3::from_row_slice(&state.translation);
        let positions = self.landmark_positions(&state.beta, &state.psi);

        let mut residuals = vec![0.0_f64; 2 * landmark_count + shape_count + expr_count];
        let mut cost = 0.0;
        for (landmark, &point) in positions.iter().enumerate() {
            let weight = weights.map_or(1.0, |weights| weights[landmark]);
            if weight == 0.0 {
                continue;
            }
            let (_, projection) = self.project_landmark(
                intr,
                &rotation,
                &translation,
                Vector3::from_row_slice(&point),
            )?;
            let error = [
                projection[0] - targets[landmark][0],
                projection[1] - targets[landmark][1],
            ];
            let magnitude = (error[0] * error[0] + error[1] * error[1]).sqrt();
            let robust = match self.huber_px {
                Some(delta) if magnitude > delta => (delta / magnitude).sqrt(),
                _ => 1.0,
            };
            let effective = weight * robust;
            residuals[2 * landmark] = effective * error[0];
            residuals[2 * landmark + 1] = effective * error[1];

            cost += weight
                * weight
                * match self.huber_px {
                    Some(delta) => huber_cost(magnitude, delta),
                    None => magnitude * magnitude,
                };
        }

        let shape_sqrt = self.shape_reg.sqrt();
        let expr_sqrt = self.expr_reg.sqrt();
        for component in 0..shape_count {
            let value = state.beta.get(component).copied().unwrap_or(0.0);
            residuals[2 * landmark_count + component] = shape_sqrt * value;
            cost += self.shape_reg * value * value;
        }
        for component in 0..expr_count {
            let value = state.psi.get(component).copied().unwrap_or(0.0);
            residuals[2 * landmark_count + shape_count + component] = expr_sqrt * value;
            cost += self.expr_reg * value * value;
        }

        Some((residuals, cost))
    }

    /// Artıkları, analitik Jacobian'ı ve robust maliyeti hesaplar.
    pub(crate) fn evaluate(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
        state: &FitState,
    ) -> Option<Evaluation> {
        let landmark_count = self.landmark_count();
        let shape_count = self.n_shape;
        let expr_count = self.n_expr;
        let parameter_count = self.parameter_count();
        let (residuals, _) = self.residuals_and_cost(intr, targets, weights, state)?;

        let (fx, fy, _, _) = intr;
        let rotation = mat3_from_array(&state.rotation);
        let translation = Vector3::from_row_slice(&state.translation);
        let positions = self.landmark_positions(&state.beta, &state.psi);
        let mut jacobian = DMatrix::zeros(
            2 * landmark_count + shape_count + expr_count,
            parameter_count,
        );

        for (landmark, &point) in positions.iter().enumerate() {
            let weight = weights.map_or(1.0, |weights| weights[landmark]);
            if weight == 0.0 {
                continue;
            }
            let position = Vector3::from_row_slice(&point);
            let (camera, projection) =
                self.project_landmark(intr, &rotation, &translation, position)?;
            let error = [
                projection[0] - targets[landmark][0],
                projection[1] - targets[landmark][1],
            ];
            let magnitude = (error[0] * error[0] + error[1] * error[1]).sqrt();
            let robust = match self.huber_px {
                Some(delta) if magnitude > delta => (delta / magnitude).sqrt(),
                _ => 1.0,
            };
            let effective = weight * robust;

            let z = camera[2];
            let jacobian_projection = Matrix2x3::new(
                fx / z,
                0.0,
                -fx * camera[0] / (z * z),
                0.0,
                fy / z,
                -fy * camera[1] / (z * z),
            );
            // ∂p_c/∂δ = −[R·X]× (soldan R ← exp([δ]×)·R).
            let rotated = rotation * position;
            let jacobian_rotation = jacobian_projection * (-skew(&rotated));
            let jacobian_translation = jacobian_projection;

            let shape_basis = DMatrix::from_fn(3, shape_count, |row, column| {
                self.shape_dirs[(landmark * 3 + row) * shape_count + column]
            });
            let expr_basis = DMatrix::from_fn(3, expr_count, |row, column| {
                self.expr_dirs[(landmark * 3 + row) * expr_count + column]
            });
            let jacobian_shape = jacobian_projection * (rotation * shape_basis);
            let jacobian_expr = jacobian_projection * (rotation * expr_basis);

            for row in 0..2 {
                jacobian[(2 * landmark + row, 0)] = effective * jacobian_rotation[(row, 0)];
                jacobian[(2 * landmark + row, 1)] = effective * jacobian_rotation[(row, 1)];
                jacobian[(2 * landmark + row, 2)] = effective * jacobian_rotation[(row, 2)];
                jacobian[(2 * landmark + row, 3)] = effective * jacobian_translation[(row, 0)];
                jacobian[(2 * landmark + row, 4)] = effective * jacobian_translation[(row, 1)];
                jacobian[(2 * landmark + row, 5)] = effective * jacobian_translation[(row, 2)];
                for component in 0..shape_count {
                    jacobian[(2 * landmark + row, 6 + component)] =
                        effective * jacobian_shape[(row, component)];
                }
                for component in 0..expr_count {
                    jacobian[(2 * landmark + row, 6 + shape_count + component)] =
                        effective * jacobian_expr[(row, component)];
                }
            }
        }

        let shape_sqrt = self.shape_reg.sqrt();
        let expr_sqrt = self.expr_reg.sqrt();
        for component in 0..shape_count {
            jacobian[(2 * landmark_count + component, 6 + component)] = shape_sqrt;
        }
        for component in 0..expr_count {
            jacobian[(
                2 * landmark_count + shape_count + component,
                6 + shape_count + component,
            )] = expr_sqrt;
        }

        Some(Evaluation {
            residuals,
            jacobian,
        })
    }

    /// Analitik artık vektörünü döndürür.
    ///
    /// Satırlar `w·(proj − hedef)` (2L) ardından düzenleyici satırlarıdır.
    /// Testlerde sonlu fark Jacobian doğrulaması için kullanılır.
    pub fn residuals(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
        state: &FitState,
    ) -> Result<Vec<f64>, FitError> {
        check_intrinsics(intr)?;
        self.check_measurements(targets, weights)?;
        self.residuals_and_cost(intr, targets, weights, state)
            .map(|(residuals, _)| residuals)
            .ok_or(FitError::PointsBehindCamera)
    }

    /// Robust maliyet (`huber_px` yoksa kareler toplamı).
    pub fn cost(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
        state: &FitState,
    ) -> Result<f64, FitError> {
        check_intrinsics(intr)?;
        self.check_measurements(targets, weights)?;
        self.residuals_and_cost(intr, targets, weights, state)
            .map(|(_, cost)| cost)
            .ok_or(FitError::PointsBehindCamera)
    }

    /// Analitik artık vektörü ve Jacobian'ı.
    ///
    /// Jacobian satırları [`Self::residuals`] ile aynı sıradadır; sütunlar
    /// `[δ(3), t(3), β(n_shape), ψ(n_expr)]`. Dönüş sütunları soldan
    /// `exp([δ]×)·R` güncellemesine göredir.
    pub fn residuals_and_jacobian(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        weights: Option<&[f64]>,
        state: &FitState,
    ) -> Result<(Vec<f64>, DMatrix<f64>), FitError> {
        check_intrinsics(intr)?;
        self.check_measurements(targets, weights)?;
        self.evaluate(intr, targets, weights, state)
            .map(|evaluation| (evaluation.residuals, evaluation.jacobian))
            .ok_or(FitError::PointsBehindCamera)
    }

    /// Her landmark için piksel artık büyüklüğü (görünürlük/ağırlıktan bağımsız).
    pub fn pixel_errors(
        &self,
        intr: (f64, f64, f64, f64),
        targets: &[[f64; 2]],
        state: &FitState,
    ) -> Result<Vec<f64>, FitError> {
        check_intrinsics(intr)?;
        if targets.len() != self.landmark_count() {
            return Err(FitError::LengthMismatch {
                name: "hedef landmark",
                expected: self.landmark_count(),
                got: targets.len(),
            });
        }
        if !targets.iter().flatten().all(|value| value.is_finite()) {
            return Err(FitError::NonFinite {
                name: "hedef landmark",
            });
        }
        let rotation = mat3_from_array(&state.rotation);
        let translation = Vector3::from_row_slice(&state.translation);
        let (fx, fy, cx, cy) = intr;
        let positions = self.landmark_positions(&state.beta, &state.psi);
        let mut errors = Vec::with_capacity(positions.len());
        for (landmark, &point) in positions.iter().enumerate() {
            let camera = rotation * Vector3::from_row_slice(&point) + translation;
            let z = camera[2];
            if !z.is_finite() || z <= 1e-9 {
                return Err(FitError::PointsBehindCamera);
            }
            let u = fx * camera[0] / z + cx;
            let v = fy * camera[1] / z + cy;
            let du = u - targets[landmark][0];
            let dv = v - targets[landmark][1];
            errors.push((du * du + dv * dv).sqrt());
        }
        Ok(errors)
    }
}

/// Artık vektörünü `DVector` olarak döndürür (iç kullanım).
pub(crate) fn residual_vector(residuals: Vec<f64>) -> DVector<f64> {
    DVector::from_column_slice(&residuals)
}
