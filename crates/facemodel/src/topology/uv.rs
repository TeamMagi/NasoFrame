//! Silindirik UV üretimi ve arka dikiş bölme.
//!
//! v0 yöntemi: **Y ekseni etrafında silindirik projeksiyon**, dikiş kafanın
//! arkasında (−Z yönü). `u = atan2(x, z) / (2π) + 0.5`; yüz önü `u ≈ 0.5`.
//! `v = 1 − (y − ymin) / (ymax − ymin)` (glTF: v aşağı).
//!
//! Köşe sırası kutsaldır: bölünmüş mesh'in ilk `N` köşesi orijinalle aynı
//! sırada ve aynı konumdadır; dikiş kopyaları sona eklenir.

use std::f64::consts::TAU;

use naso_mesh::{TriMesh, Vec2};

use crate::topology::error::TopologyError;

/// Dikiş bölmesinin sonucu.
#[derive(Debug, Clone)]
pub struct SeamSplit {
    /// Bölünmüş mesh. İlk `N` köşe orijinalle aynı sırada/konumda; kopyalar sonda.
    pub mesh: TriMesh,
    /// Bölünmüş köşe sayısı uzunluğunda kaynak eşlemesi.
    ///
    /// `i < N` için `i`; kopyalar için kaynak köşe indeksi.
    pub source_vertex: Vec<u32>,
}

/// Bir yüzün `u` değerlerinin yayılımı `0.5`'ten büyükse dikişi keser.
const SEAM_SPREAD: f64 = 0.5;

/// Eksen üzerindeki (x ≈ z ≈ 0) köşeleri tanımak için kare uzaklık eşiği.
const AXIS_EPS_SQ: f64 = 1e-24;

/// Bir köşenin ham silindirik `u` değeri.
fn raw_u(position: [f64; 3]) -> f64 {
    let (x, z) = (position[0], position[2]);
    if x * x + z * z < AXIS_EPS_SQ {
        // Kutup: atan2 kararsız; sonlu ve yüz önüne yakın bir değer ver.
        return 0.5;
    }
    (0.5 + x.atan2(z) / TAU).clamp(0.0, 1.0)
}

/// Mesh'i silindirik UV ile böler.
///
/// Dikişi kesen üçgenlerde sarma tarafındaki (`u < 0.5`) köşeler sona
/// kopyalanır ve `u = 1` değerini alır; orijinaller `u ∈ [0, 1)` kalır. Kutup
/// köşeleri (`x ≈ z ≈ 0`) yüz başına ayrı kopyayla, diğer iki köşenin `u`
/// ortalamasına yerleştirilir. Sonuçta hiçbir üçgende `|Δu| > 0.5` yoktur ve
/// tüm `uv ∈ [0, 1]` olur.
pub fn cylindrical_uv_split(mesh: &TriMesh) -> SeamSplit {
    let vertex_count = mesh.positions.len();

    let (ymin, ymax) = mesh
        .bounding_box()
        .map(|(min, max)| (min[1], max[1]))
        .unwrap_or((0.0, 0.0));
    let height = ymax - ymin;
    let v_of = |position: [f64; 3]| -> f64 {
        if height > f64::EPSILON {
            (1.0 - (position[1] - ymin) / height).clamp(0.0, 1.0)
        } else {
            0.5
        }
    };

    let raw: Vec<f64> = mesh.positions.iter().copied().map(raw_u).collect();
    let axis: Vec<bool> = mesh
        .positions
        .iter()
        .map(|position| {
            let (x, z) = (position[0], position[2]);
            x * x + z * z < AXIS_EPS_SQ
        })
        .collect();

    // Dikişi kesen yüzler ve bu yüzlerde sarma tarafında kalan köşeler.
    let mut crossing = vec![false; mesh.faces.len()];
    let mut needs_seam_copy = vec![false; vertex_count];
    for (face_index, &[a, b, c]) in mesh.faces.iter().enumerate() {
        let corners = [a as usize, b as usize, c as usize];
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for &corner in &corners {
            low = low.min(raw[corner]);
            high = high.max(raw[corner]);
        }
        if high - low > SEAM_SPREAD {
            crossing[face_index] = true;
            for &corner in &corners {
                if raw[corner] < SEAM_SPREAD {
                    needs_seam_copy[corner] = true;
                }
            }
        }
    }

    // İlk N köşe aynen korunur, sonra dikiş kopyaları eklenir.
    let mut positions = mesh.positions.clone();
    let mut uvs: Vec<Vec2> = mesh
        .positions
        .iter()
        .enumerate()
        .map(|(index, &position)| [raw[index], v_of(position)])
        .collect();
    let mut source_vertex: Vec<u32> = (0..vertex_count as u32).collect();

    let mut seam_copy: Vec<Option<u32>> = vec![None; vertex_count];
    for index in 0..vertex_count {
        if needs_seam_copy[index] {
            let position = mesh.positions[index];
            seam_copy[index] = Some(positions.len() as u32);
            positions.push(position);
            uvs.push([1.0, v_of(position)]);
            source_vertex.push(index as u32);
        }
    }

    // Yüz indekslerini kopyalara yönlendir.
    let mut faces = mesh.faces.clone();
    for (face_index, face) in faces.iter_mut().enumerate() {
        if !crossing[face_index] {
            continue;
        }
        let corners = [face[0] as usize, face[1] as usize, face[2] as usize];

        // Önce dikiş tarafını (u < 0.5) u = 1 kopyasına yönlendir.
        let mut final_u = [0.0_f64; 3];
        for (slot, &corner) in corners.iter().enumerate() {
            if raw[corner] < SEAM_SPREAD {
                final_u[slot] = 1.0;
                if let Some(copy) = seam_copy[corner] {
                    face[slot] = copy;
                }
            } else {
                final_u[slot] = raw[corner];
            }
        }

        // Kutup köşesi varsa yüz başına kopya açıp komşularının ortasına koy.
        let axis_slots: Vec<usize> = (0..3).filter(|&slot| axis[corners[slot]]).collect();
        if !axis_slots.is_empty() {
            let others: Vec<f64> = (0..3)
                .filter(|slot| !axis_slots.contains(slot))
                .map(|slot| final_u[slot])
                .collect();
            let average = if others.is_empty() {
                0.5
            } else {
                others.iter().sum::<f64>() / others.len() as f64
            };
            for slot in axis_slots {
                let source = corners[slot];
                let position = mesh.positions[source];
                let copy = positions.len() as u32;
                positions.push(position);
                uvs.push([average.clamp(0.0, 1.0), v_of(position)]);
                source_vertex.push(source as u32);
                face[slot] = copy;
            }
        }
    }

    let mut split =
        TriMesh::new(positions, faces).expect("kaynak mesh geçerliyse bölünmüş mesh de geçerlidir");
    split.uvs = Some(uvs);
    debug_assert_eq!(split.positions.len(), source_vertex.len());

    SeamSplit {
        mesh: split,
        source_vertex,
    }
}

/// Üst düzey kullanım için hatasız sarmalayıcı; ayrılmış mesh zaten geçerlidir.
pub(crate) fn split_or_error(mesh: &TriMesh) -> Result<SeamSplit, TopologyError> {
    let split = cylindrical_uv_split(mesh);
    split.mesh.validate()?;
    Ok(split)
}
