use nalgebra::{Matrix3, Vector3};
use naso_contracts::FaceLandmarks;

/// Sözleşmenin eksen ve işaret kurallarına göre başın yönelimi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadPose {
    /// Kişinin soluna doğru pozitif dönüş, derece.
    pub yaw_deg: f64,
    /// Aşağı bakışta pozitif eğim, derece.
    pub pitch_deg: f64,
    /// Kişinin sağ omzuna doğru pozitif yatış, derece.
    pub roll_deg: f64,
}

// Kaynak: MediaPipe face_landmarker.task içindeki
// geometry_pipeline_metadata_landmarks.binarypb Procrustes tabanı (Apache-2.0).
// +X kişinin solu, +Y yukarı, +Z ileri; birim ölçeği Kabsch dönüşünü etkilemez.
const CANONICAL: [(usize, f64, [f64; 3]); 33] = [
    (4, 0.070910, [0.000000, -0.463170, 7.586580]),
    (6, 0.032100, [0.000000, 2.473255, 5.788627]),
    (10, 0.008447, [0.000000, 8.261778, 4.481535]),
    (33, 0.058724, [-4.445859, 2.663991, 3.173422]),
    (54, 0.007667, [-6.279331, 6.615427, 1.425850]),
    (67, 0.009078, [-3.523964, 8.005976, 3.729163]),
    (117, 0.009792, [-5.258659, 0.945811, 2.974312]),
    (119, 0.014565, [-3.300681, 0.861641, 3.872784]),
    (121, 0.018591, [-1.820731, 1.467954, 4.224124]),
    (127, 0.005198, [-7.743095, 2.364999, -2.005167]),
    (129, 0.120625, [-1.785794, -0.978284, 4.850470]),
    (132, 0.005560, [-7.270895, -2.890917, -2.252455]),
    (133, 0.053286, [-1.856432, 2.585245, 3.757904]),
    (136, 0.066890, [-5.085276, -7.178590, 0.714711]),
    (143, 0.014817, [-6.407571, 2.236021, 1.560843]),
    (147, 0.014263, [-6.234883, -1.944430, 1.663542]),
    (198, 0.025462, [-1.246815, 0.230297, 5.681036]),
    (205, 0.047252, [-3.832928, -1.537326, 4.137731]),
    (263, 0.058724, [4.445859, 2.663991, 3.173422]),
    (284, 0.007667, [6.279331, 6.615427, 1.425850]),
    (297, 0.009078, [3.523964, 8.005976, 3.729163]),
    (346, 0.009792, [5.258659, 0.945811, 2.974312]),
    (348, 0.014565, [3.300681, 0.861641, 3.872784]),
    (350, 0.018591, [1.820731, 1.467954, 4.224124]),
    (356, 0.005198, [7.743095, 2.364999, -2.005167]),
    (358, 0.120625, [1.785794, -0.978284, 4.850470]),
    (361, 0.005560, [7.270895, -2.890917, -2.252455]),
    (362, 0.053286, [1.856432, 2.585245, 3.757904]),
    (365, 0.066890, [5.085276, -7.178590, 0.714711]),
    (372, 0.014817, [6.407571, 2.236021, 1.560843]),
    (376, 0.014263, [6.234883, -1.944430, 1.663542]),
    (420, 0.025462, [1.246815, 0.230297, 5.681036]),
    (425, 0.047252, [3.832928, -1.537326, 4.137731]),
];

/// Ağırlıklı Kabsch ile baş pozunu hesaplar; eksik, sonlu olmayan veya
/// doğrusal/dejenere kullanılan noktalarda sonuç üretmez.
pub fn head_pose(landmarks: &FaceLandmarks) -> Option<HeadPose> {
    if landmarks.points.len() < 468 {
        return None;
    }
    let mut observed = Vec::with_capacity(CANONICAL.len());
    let mut mean_o = Vector3::zeros();
    let mut mean_c = Vector3::zeros();
    let mut total = 0.0;
    for &(index, weight, canonical) in &CANONICAL {
        let [x, y, z] = landmarks.points[index];
        if ![x, y, z].iter().all(|v| v.is_finite()) {
            return None;
        }
        let o = Vector3::new(f64::from(x), -f64::from(y), -f64::from(z));
        let c = Vector3::from(canonical);
        mean_o += weight * o;
        mean_c += weight * c;
        total += weight;
        observed.push((weight, o, c));
    }
    mean_o /= total;
    mean_c /= total;
    let mut h = Matrix3::zeros();
    for (weight, o, c) in observed {
        h += weight * (o - mean_o) * (c - mean_c).transpose();
    }
    let svd = h.svd(true, true);
    // İkinci tekil değer de sıfırsa noktalar en çok bir doğruyu tanımlar.
    if svd.singular_values[0] <= 0.0 || svd.singular_values[1] <= svd.singular_values[0] * 1e-10 {
        return None;
    }
    let u = svd.u?;
    let vt = svd.v_t?;
    let mut correction = Matrix3::identity();
    correction[(2, 2)] = (u * vt).determinant().signum();
    let r = u * correction * vt;
    Some(HeadPose {
        yaw_deg: r[(0, 2)].atan2(r[(2, 2)]).to_degrees(),
        pitch_deg: (-r[(1, 2)]).clamp(-1.0, 1.0).asin().to_degrees(),
        roll_deg: r[(1, 0)].atan2(r[(1, 1)]).to_degrees(),
    })
}

#[cfg(test)]
#[path = "pose_tests.rs"]
pub(crate) mod tests;
