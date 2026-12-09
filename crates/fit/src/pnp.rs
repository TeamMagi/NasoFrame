//! PnP başlangıcı: zayıf perspektif doğrusal çözüm + tam perspektif LM.
//!
//! [`pnp_init`] önce normalize görüntü koordinatlarında afin bir çözüm kurar
//! (`x_n = A·X + b`), ölçekten `t_z`'yi çıkarır, rotasyonu SVD ile en yakın dik
//! matrise yansıtır ve ardından yalnız `(R, t)` üzerinde birkaç
//! Levenberg–Marquardt adımıyla tam perspektif reprojeksiyon hatasını
//! küçültür. En az 6 nokta gerekir.

use nalgebra::{DMatrix, DVector, Matrix2x3, Matrix3, Vector3};

use crate::error::FitError;
use crate::problem::{check_intrinsics, mat3_from_array, mat3_to_array, skew};

/// PnP doğrulaması için gereken en az nokta sayısı.
const MIN_POINTS: usize = 6;

/// Yalnız `(R, t)` üzerinde bir değerlendirme.
struct PoseEvaluation {
    residuals: DVector<f64>,
    jacobian: DMatrix<f64>,
    cost: f64,
}

/// `(R, t)` için tam perspektif reprojeksiyon artıkları ve Jacobian'ı.
fn evaluate_pose(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    intr: (f64, f64, f64, f64),
    rotation: &Matrix3<f64>,
    translation: &Vector3<f64>,
) -> Option<PoseEvaluation> {
    let (fx, fy, cx, cy) = intr;
    let count = points.len();
    let mut residuals = DVector::zeros(2 * count);
    let mut jacobian = DMatrix::zeros(2 * count, 6);
    let mut cost = 0.0;

    for (index, (point, target)) in points.iter().zip(targets).enumerate() {
        let position = Vector3::from_row_slice(point);
        let rotated = rotation * position;
        let camera = rotated + translation;
        let z = camera[2];
        if !z.is_finite() || z <= 1e-9 {
            return None;
        }
        let error = [
            fx * camera[0] / z + cx - target[0],
            fy * camera[1] / z + cy - target[1],
        ];
        residuals[2 * index] = error[0];
        residuals[2 * index + 1] = error[1];
        cost += error[0] * error[0] + error[1] * error[1];

        let jacobian_projection = Matrix2x3::new(
            fx / z,
            0.0,
            -fx * camera[0] / (z * z),
            0.0,
            fy / z,
            -fy * camera[1] / (z * z),
        );
        let jacobian_rotation = jacobian_projection * (-skew(&rotated));
        for row in 0..2 {
            for column in 0..3 {
                jacobian[(2 * index + row, column)] = jacobian_rotation[(row, column)];
                jacobian[(2 * index + row, 3 + column)] = jacobian_projection[(row, column)];
            }
        }
    }

    Some(PoseEvaluation {
        residuals,
        jacobian,
        cost,
    })
}

/// `(R, t)`'yi LM ile iyileştirir; başarısızsa `None`.
fn refine_pose(
    points: &[[f64; 3]],
    targets: &[[f64; 2]],
    intr: (f64, f64, f64, f64),
    rotation: Matrix3<f64>,
    translation: Vector3<f64>,
) -> Option<(Matrix3<f64>, Vector3<f64>, f64)> {
    let mut rotation = rotation;
    let mut translation = translation;
    let mut evaluation = evaluate_pose(points, targets, intr, &rotation, &translation)?;
    let mut mu = 1e-6;

    for _ in 0..60 {
        let normal = evaluation.jacobian.transpose() * &evaluation.jacobian;
        let gradient = evaluation.jacobian.transpose() * &evaluation.residuals;
        let mut damped = normal.clone();
        for index in 0..6 {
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
        let step = cholesky.solve(&(-&gradient));
        if !step.iter().all(|value| value.is_finite()) {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
            continue;
        }

        let increment = mat3_from_array(&naso_facemodel::rodrigues([step[0], step[1], step[2]]));
        let candidate_rotation = increment * rotation;
        let candidate_translation = translation + Vector3::new(step[3], step[4], step[5]);

        let Some(candidate) = evaluate_pose(
            points,
            targets,
            intr,
            &candidate_rotation,
            &candidate_translation,
        ) else {
            mu *= 10.0;
            if mu > 1e18 {
                break;
            }
            continue;
        };

        if candidate.cost <= evaluation.cost {
            let relative = if evaluation.cost > 0.0 {
                (evaluation.cost - candidate.cost) / evaluation.cost
            } else {
                0.0
            };
            rotation = candidate_rotation;
            translation = candidate_translation;
            let step_norm = step.norm();
            evaluation = candidate;
            if relative < 1e-15 || step_norm < 1e-14 || evaluation.cost < 1e-24 {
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

    Some((rotation, translation, evaluation.cost))
}

/// Rotasyonu SVD ile en yakın dik matrise (det `+1`) yansıtır.
fn nearest_rotation(a: Vector3<f64>, b: Vector3<f64>, c: Vector3<f64>) -> Matrix3<f64> {
    let matrix = Matrix3::from_row_slice(&[a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]]);
    let svd = matrix.svd(true, true);
    let (Some(mut u), Some(v_t)) = (svd.u, svd.v_t) else {
        return matrix;
    };
    if (u * v_t).determinant() < 0.0 {
        u.column_mut(2).scale_mut(-1.0);
    }
    u * v_t
}

/// Ortalama şekil (veya verilen 3B noktalar) ile PnP başlangıcı.
///
/// `points_3d` model uzayında, `points_2d` piksel koordinatlarındadır. Önce
/// normalize koordinatlarda afin (zayıf perspektif) en küçük kareler çözümü
/// kurulur, rotasyon SVD ile dikleştirilir, ardından yalnız `(R, t)` üzerinde
/// tam perspektif LM çalıştırılır. Tüm noktalar kameranın önünde değilse
/// işaret/eksen yansımalı adaylar denenir; hiçbiri geçerli değilse
/// [`FitError::PointsBehindCamera`] döner.
pub fn pnp_init(
    points_3d: &[[f64; 3]],
    points_2d: &[[f64; 2]],
    intr: (f64, f64, f64, f64),
) -> Result<([[f64; 3]; 3], [f64; 3]), FitError> {
    check_intrinsics(intr)?;
    if points_3d.len() != points_2d.len() {
        return Err(FitError::LengthMismatch {
            name: "pnp nokta",
            expected: points_3d.len(),
            got: points_2d.len(),
        });
    }
    if points_3d.len() < MIN_POINTS {
        return Err(FitError::NotEnoughPoints {
            min: MIN_POINTS,
            got: points_3d.len(),
        });
    }
    if !points_3d.iter().flatten().all(|value| value.is_finite())
        || !points_2d.iter().flatten().all(|value| value.is_finite())
    {
        return Err(FitError::NonFinite { name: "pnp nokta" });
    }

    let (fx, fy, cx, cy) = intr;
    let count = points_3d.len();

    // 1. Normalize koordinatlarda afin çözüm: x_n ≈ A·X + b.
    let mut design = DMatrix::zeros(2 * count, 8);
    let mut rhs = DVector::zeros(2 * count);
    for (index, (point, target)) in points_3d.iter().zip(points_2d).enumerate() {
        let (x, y, z) = (point[0], point[1], point[2]);
        let u = (target[0] - cx) / fx;
        let v = (target[1] - cy) / fy;
        design[(2 * index, 0)] = x;
        design[(2 * index, 1)] = y;
        design[(2 * index, 2)] = z;
        design[(2 * index, 3)] = 1.0;
        rhs[2 * index] = u;
        design[(2 * index + 1, 4)] = x;
        design[(2 * index + 1, 5)] = y;
        design[(2 * index + 1, 6)] = z;
        design[(2 * index + 1, 7)] = 1.0;
        rhs[2 * index + 1] = v;
    }
    let svd = design.svd(true, true);
    let solution = svd
        .solve(&rhs, 1e-12)
        .map_err(|reason| FitError::Numerical {
            reason: format!("afin çözüm: {reason}"),
        })?;

    let row_x = Vector3::new(solution[0], solution[1], solution[2]);
    let row_y = Vector3::new(solution[4], solution[5], solution[6]);
    let norm_x = row_x.norm();
    let norm_y = row_y.norm();
    if !norm_x.is_finite() || !norm_y.is_finite() || norm_x <= 0.0 || norm_y <= 0.0 {
        return Err(FitError::Numerical {
            reason: "afin çözümün ölçeği sıfır".to_owned(),
        });
    }

    let scale = 2.0 / (norm_x + norm_y);
    let depth = 1.0 / scale;
    let r1 = row_x * scale;
    let r2 = row_y * scale;
    let r3 = r1.cross(&r2);
    let rotation = nearest_rotation(r1, r2, r3);
    let translation = Vector3::new(solution[3] * depth, solution[7] * depth, depth);

    // 2. İşaret/eksen yansımalı adaylar (hepsi det = +1 ve izdüşümü korur).
    let candidates = [
        Matrix3::identity(),
        Matrix3::new(-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0),
        Matrix3::new(1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0),
        Matrix3::new(-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0),
    ];

    let mut best: Option<(Matrix3<f64>, Vector3<f64>, f64)> = None;
    for reflect in candidates {
        let candidate_rotation = reflect * rotation;
        let candidate_translation = reflect * translation;
        let in_front = points_3d.iter().all(|point| {
            let camera =
                candidate_rotation * Vector3::from_row_slice(point) + candidate_translation;
            camera[2].is_finite() && camera[2] > 0.0
        });
        if !in_front {
            continue;
        }
        if let Some((rotation, translation, cost)) = refine_pose(
            points_3d,
            points_2d,
            intr,
            candidate_rotation,
            candidate_translation,
        ) {
            let all_in_front = points_3d.iter().all(|point| {
                let camera = rotation * Vector3::from_row_slice(point) + translation;
                camera[2].is_finite() && camera[2] > 0.0
            });
            if !all_in_front {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(_, _, best_cost)| cost < *best_cost)
            {
                best = Some((rotation, translation, cost));
            }
        }
    }

    let Some((rotation, translation, _)) = best else {
        return Err(FitError::PointsBehindCamera);
    };
    if !rotation.iter().all(|value| value.is_finite()) || rotation.determinant() <= 0.0 {
        return Err(FitError::Numerical {
            reason: "PnP rotasyonu geçersiz".to_owned(),
        });
    }

    Ok((
        mat3_to_array(&rotation),
        [translation[0], translation[1], translation[2]],
    ))
}
