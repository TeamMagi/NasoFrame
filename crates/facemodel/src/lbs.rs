//! Doğrusal karma harmanlama (LBS) ve Rodrigues dönüşü.
//!
//! FLAME/SMPL standardı izlenir:
//!
//! 1. `v_shaped = v_template + shapedirs·β + exprdirs·ψ`
//! 2. `J = j_regressor · v_shaped`
//! 3. `pose_feature = concat_{i=1..J-1} (R_i − I)`, satır ana 9 değer
//! 4. `v_posed = v_shaped + posedirs·pose_feature`
//! 5. İleri kinematik: `G_0 = [R_0 | J_0]`, `G_i = G_parent · [R_i | J_i − J_parent]`
//! 6. `A_i = G_i · [I | −J_i]`
//! 7. `v_out = Σ_j w_{v,j} · A_j · v_posed + t`, `joints_out = G_i ötelemesi + t`

use crate::error::FaceModelError;
use crate::model::FaceModel;
use crate::params::{FaceOutput, FaceParams};

/// 3×3 dönüş matrisi (satır ana).
type Mat3 = [[f64; 3]; 3];

/// Küçük açı eşiği; bunun altında Taylor açılımı kullanılır.
const SMALL_ANGLE: f64 = 1e-8;

/// `r` vektörünün çapraz çarpım matrisi.
fn skew(r: [f64; 3]) -> Mat3 {
    [[0.0, -r[2], r[1]], [r[2], 0.0, -r[0]], [-r[1], r[0], 0.0]]
}

/// İki 3×3 matrisin çarpımı.
fn mat_mul(a: Mat3, b: Mat3) -> Mat3 {
    let mut out = [[0.0_f64; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

/// 3×3 matris ile vektör çarpımı.
fn mat_vec(m: Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Eksen-açı vektörünü dönüş matrisine çevirir (Rodrigues formülü).
///
/// `|r| < 1e-8` iken Taylor açılımı (`R ≈ I + K + K²/2`) kullanılır; bu, küçük
/// açılarda `sin θ / θ` bölümünün sayısal kaybını önler. `θ ≈ π` civarında da
/// kararlıdır.
pub fn rodrigues(r: [f64; 3]) -> Mat3 {
    let theta_sq = r[0] * r[0] + r[1] * r[1] + r[2] * r[2];
    let theta = theta_sq.sqrt();
    let k = skew(r);
    let k_sq = mat_mul(k, k);

    let (coef_sin, coef_cos) = if theta < SMALL_ANGLE {
        (1.0, 0.5)
    } else {
        (theta.sin() / theta, (1.0 - theta.cos()) / theta_sq)
    };

    let mut out = [[0.0_f64; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            let mut value = coef_sin * k[i][j] + coef_cos * k_sq[i][j];
            if i == j {
                value += 1.0;
            }
            *cell = value;
        }
    }
    out
}

/// Parametreleri modele uygular.
pub(crate) fn evaluate(
    model: &FaceModel,
    params: &FaceParams,
) -> Result<FaceOutput, FaceModelError> {
    if params.shape.len() > model.shape_count() {
        return Err(FaceModelError::ShapeTooLong {
            max: model.shape_count(),
            got: params.shape.len(),
        });
    }
    if params.expression.len() > model.expr_count() {
        return Err(FaceModelError::ExpressionTooLong {
            max: model.expr_count(),
            got: params.expression.len(),
        });
    }
    if params.pose.len() != model.joint_count() {
        return Err(FaceModelError::PoseLength {
            expected: model.joint_count(),
            got: params.pose.len(),
        });
    }

    let vertex_count = model.vertex_count();
    let joint_count = model.joint_count();
    let shape_count = model.shape_count();
    let expr_count = model.expr_count();
    let posedir_count = 9 * (joint_count - 1);

    // 1. v_shaped = v_template + shapedirs·β + exprdirs·ψ
    let mut v_shaped = model.template().to_vec();
    let shapedirs = model.shapedirs();
    let exprdirs = model.exprdirs();
    for (vi, vertex) in v_shaped.iter_mut().enumerate() {
        for (c, value) in vertex.iter_mut().enumerate() {
            let base = (vi * 3 + c) * shape_count;
            let mut delta = 0.0;
            for (k, &beta) in params.shape.iter().enumerate() {
                delta += shapedirs[base + k] * beta;
            }
            let expr_base = (vi * 3 + c) * expr_count;
            for (k, &psi) in params.expression.iter().enumerate() {
                delta += exprdirs[expr_base + k] * psi;
            }
            *value += delta;
        }
    }

    // 2. J = j_regressor · v_shaped
    let regressor = model.j_regressor();
    let mut joints = vec![[0.0_f64; 3]; joint_count];
    for (joint, target) in joints.iter_mut().enumerate() {
        let row = &regressor[joint * vertex_count..(joint + 1) * vertex_count];
        let mut acc = [0.0_f64; 3];
        for (&weight, vertex) in row.iter().zip(&v_shaped) {
            for (value, &coordinate) in acc.iter_mut().zip(vertex) {
                *value += weight * coordinate;
            }
        }
        *target = acc;
    }

    // 3. Yerel dönüşler ve poz özellik vektörü
    let rotations: Vec<Mat3> = params.pose.iter().map(|&r| rodrigues(r)).collect();
    let mut pose_feature = vec![0.0_f64; posedir_count];
    for (joint, rotation) in rotations.iter().enumerate().skip(1) {
        let base = (joint - 1) * 9;
        for (row, values) in rotation.iter().enumerate() {
            for (col, &value) in values.iter().enumerate() {
                let identity = if row == col { 1.0 } else { 0.0 };
                pose_feature[base + row * 3 + col] = value - identity;
            }
        }
    }

    // 4. v_posed = v_shaped + posedirs·pose_feature
    let posedirs = model.posedirs();
    let mut v_posed = v_shaped;
    if posedir_count > 0 {
        for (vi, vertex) in v_posed.iter_mut().enumerate() {
            for (c, value) in vertex.iter_mut().enumerate() {
                let base = (vi * 3 + c) * posedir_count;
                let mut delta = 0.0;
                for (k, &feature) in pose_feature.iter().enumerate() {
                    delta += posedirs[base + k] * feature;
                }
                *value += delta;
            }
        }
    }

    // 5. İleri kinematik: dünya dönüşü (dönüş + öteleme)
    let parents = model.parents();
    let mut world_rot: Vec<Mat3> = Vec::with_capacity(joint_count);
    let mut world_pos: Vec<[f64; 3]> = Vec::with_capacity(joint_count);
    for (joint, &local) in rotations.iter().enumerate() {
        let parent = parents[joint];
        if parent < 0 {
            world_rot.push(local);
            world_pos.push(joints[joint]);
        } else {
            let parent = parent as usize;
            let parent_rot = world_rot[parent];
            let parent_pos = world_pos[parent];
            let offset = sub(joints[joint], joints[parent]);
            let rotated = mat_vec(parent_rot, offset);
            world_rot.push(mat_mul(parent_rot, local));
            world_pos.push(add(rotated, parent_pos));
        }
    }

    // 6. A_i = [R_i^world | G_i ötelemesi − R_i^world · J_i]
    let mut skin_translation = Vec::with_capacity(joint_count);
    for (joint, rotation) in world_rot.iter().enumerate() {
        let rotated = mat_vec(*rotation, joints[joint]);
        skin_translation.push(sub(world_pos[joint], rotated));
    }

    // 7. v_out = Σ_j w_{v,j} · (R_j^world · v_posed + t_j) + translation
    let weights = model.weights();
    let mut vertices = vec![[0.0_f64; 3]; vertex_count];
    for (vi, output) in vertices.iter_mut().enumerate() {
        let posed = v_posed[vi];
        let mut acc = [0.0_f64; 3];
        for joint in 0..joint_count {
            let weight = weights[vi * joint_count + joint];
            if weight == 0.0 {
                continue;
            }
            let transformed = add(mat_vec(world_rot[joint], posed), skin_translation[joint]);
            for (value, coordinate) in acc.iter_mut().zip(transformed) {
                *value += weight * coordinate;
            }
        }
        *output = add(acc, params.translation);
    }

    let joints_out = world_pos
        .into_iter()
        .map(|position| add(position, params.translation))
        .collect();

    Ok(FaceOutput {
        vertices,
        joints: joints_out,
    })
}

/// Vektör farkı.
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Vektör toplamı.
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
