//! Eksen kuralı doğrulaması.
//!
//! Kural: birim metre; **+Y yukarı, +Z ileri (yüzün baktığı yön), +X kişinin
//! solu** (sağ el sistemi). FLAME 2023 Open bu kurala uyar.

use naso_mesh::TriMesh;

use crate::topology::error::TopologyError;

/// Bir köşenin koordinatı geçen referansın geçerli olup olmadığını denetler.
fn vertex(mesh: &TriMesh, index: u32, role: &str) -> Result<[f64; 3], TopologyError> {
    mesh.positions
        .get(index as usize)
        .copied()
        .ok_or_else(|| TopologyError::Axis {
            reason: format!(
                "{role} indeksi {index} aralık dışında (köşe sayısı: {})",
                mesh.positions.len()
            ),
        })
}

/// Eksen kuralını mesh üzerinde doğrular.
///
/// Kontroller:
/// - `nose_tip`, en büyük `z` değerine sahip köşelerin ilk %2'si içinde olmalı
///   (yüz +Z yönüne bakar).
/// - `chin`, burun ucunun altında olmalı (`y` daha küçük).
/// - `left_eye.x > right_eye.x` (+X kişinin solu).
/// - Kafa yüksekliği (`max y - min y`) 0.1–0.4 m arasında olmalı.
pub fn check_axes(
    mesh: &TriMesh,
    nose_tip: u32,
    chin: u32,
    left_eye: u32,
    right_eye: u32,
) -> Result<(), TopologyError> {
    let nose = vertex(mesh, nose_tip, "burun ucu")?;
    let chin_point = vertex(mesh, chin, "çene")?;
    let left = vertex(mesh, left_eye, "sol göz")?;
    let right = vertex(mesh, right_eye, "sağ göz")?;

    let (min, max) = mesh.bounding_box().ok_or_else(|| TopologyError::Axis {
        reason: "mesh boş, eksen kuralı doğrulanamaz".to_owned(),
    })?;

    let height = max[1] - min[1];
    if !(0.1..=0.4).contains(&height) {
        return Err(TopologyError::Axis {
            reason: format!("kafa yüksekliği {height:.4} m, 0.1–0.4 m aralığında değil"),
        });
    }

    // En büyük z'lerin ilk %2'si.
    let mut z_values: Vec<f64> = mesh.positions.iter().map(|position| position[2]).collect();
    z_values.sort_by(|a, b| b.total_cmp(a));
    let top_count = ((z_values.len() as f64 * 0.02).ceil() as usize).max(1);
    let threshold = z_values[top_count - 1];
    if nose[2] < threshold - 1e-12 {
        return Err(TopologyError::Axis {
            reason: format!(
                "burun ucu z={:.6}, en büyük %2'lik dilimin eşiği {threshold:.6} altında",
                nose[2]
            ),
        });
    }

    if chin_point[1] >= nose[1] {
        return Err(TopologyError::Axis {
            reason: format!(
                "çene y={:.6}, burun ucu y={:.6} değerinin altında değil",
                chin_point[1], nose[1]
            ),
        });
    }

    if left[0] <= right[0] {
        return Err(TopologyError::Axis {
            reason: format!(
                "sol göz x={:.6}, sağ göz x={:.6} değerinden büyük değil",
                left[0], right[0]
            ),
        });
    }

    Ok(())
}
