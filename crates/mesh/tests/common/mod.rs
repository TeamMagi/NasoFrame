//! Test fikstürleri: sentetik, hasta verisi içermez.

#![allow(dead_code)]

use naso_mesh::TriMesh;

/// Tek üçgen: `(0,0,0)`, `(1,0,0)`, `(0,1,0)`.
pub fn single_triangle() -> TriMesh {
    TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![[0, 1, 2]],
    )
    .unwrap()
}

/// Düzlemsel kare (z = 0), 4 köşe ve 2 üçgen; normal +Z.
pub fn square() -> TriMesh {
    TriMesh::new(
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .unwrap()
}

/// Kapalı tetrahedron: 4 köşe, 4 üçgen, 6 kenar.
pub fn tetrahedron() -> TriMesh {
    TriMesh::new(
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
    )
    .unwrap()
}

/// Kapalı birim küp: 8 köşe, 12 üçgen, 18 benzersiz kenar; dışa dönük sargı.
///
/// Köşegenler, her köşenin üç komşu yüzünde de aynı sayıda üçgene girmesi için
/// seçilmiştir; böylece alan ağırlıklı köşe normalleri tam köşegen yönündedir.
pub fn cube() -> TriMesh {
    TriMesh::new(
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
        ],
        vec![
            // z = 0 (arka)
            [0, 3, 1],
            [0, 2, 3],
            // z = 1 (ön)
            [4, 5, 6],
            [5, 7, 6],
            // y = 0 (alt)
            [0, 1, 5],
            [0, 5, 4],
            // y = 1 (üst)
            [2, 6, 3],
            [3, 6, 7],
            // x = 0 (sol)
            [0, 6, 2],
            [0, 4, 6],
            // x = 1 (sağ)
            [1, 3, 5],
            [3, 7, 5],
        ],
    )
    .unwrap()
}

/// 5x5 köşeli düzlemsel ızgara (z = 0), 32 üçgen.
pub fn grid_5x5() -> TriMesh {
    let side = 5_usize;
    let mut positions = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            positions.push([x as f64, y as f64, 0.0]);
        }
    }

    let mut faces = Vec::with_capacity((side - 1) * (side - 1) * 2);
    for y in 0..side - 1 {
        for x in 0..side - 1 {
            let corner = (y * side + x) as u32;
            let right = corner + 1;
            let up = corner + side as u32;
            let up_right = up + 1;
            faces.push([corner, right, up_right]);
            faces.push([corner, up_right, up]);
        }
    }

    TriMesh::new(positions, faces).unwrap()
}
