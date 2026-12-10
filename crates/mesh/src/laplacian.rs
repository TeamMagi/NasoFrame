//! Laplacian operatörleri (uniform ve cotangent).

use crate::mesh::{EPS, cross, dot, norm, sub};
use crate::{SparseMatrix, TriMesh, Vec3};

/// Uniform (kombinatoryal) Laplacian: `L = D - A`.
///
/// Köşegen komşu sayısıdır, her komşu için `-1` yazılır. Satır toplamları sıfırdır.
pub fn uniform_laplacian(mesh: &TriMesh) -> SparseMatrix {
    let n = mesh.vertex_count();
    let neighbors = mesh.vertex_neighbors();
    let mut matrix = SparseMatrix {
        n,
        triplets: Vec::with_capacity(n + neighbors.iter().map(Vec::len).sum::<usize>()),
    };

    for (vertex, adjacent) in neighbors.iter().enumerate() {
        let row = vertex as u32;
        matrix.triplets.push((row, row, adjacent.len() as f64));
        for &neighbor in adjacent {
            matrix.triplets.push((row, neighbor, -1.0));
        }
    }

    matrix
}

/// Kenar `(i, j)` için `k` karşısındaki açının kotanjantından gelen ağırlığı ekler.
///
/// Dejenere üçgende (`sin ≈ 0`) katkı eklenmez; böylece NaN/sonsuz üretilmez.
fn add_cotangent_edge(matrix: &mut SparseMatrix, i: u32, j: u32, pi: Vec3, pj: Vec3, pk: Vec3) {
    let a = sub(pi, pk);
    let b = sub(pj, pk);
    let sine = norm(cross(a, b));
    if !sine.is_finite() || sine <= EPS {
        return;
    }
    let cotangent = dot(a, b) / sine;
    if !cotangent.is_finite() {
        return;
    }
    let weight = -0.5 * cotangent;
    matrix.triplets.push((i, j, weight));
    matrix.triplets.push((j, i, weight));
}

/// Cotangent Laplacian.
///
/// Her kenar için `L_ij = -(cot α + cot β) / 2`; sınır kenarında tek açı kullanılır.
/// Köşegen `L_ii = -Σ_{j≠i} L_ij` olarak kurulur, böylece matris simetrik ve satır
/// toplamları sıfırdır. Dejenere üçgenin katkısı sıfırdır.
pub fn cotangent_laplacian(mesh: &TriMesh) -> SparseMatrix {
    let n = mesh.vertex_count();
    let mut matrix = SparseMatrix {
        n,
        triplets: Vec::with_capacity(mesh.face_count() * 6 + n),
    };

    for &[a, b, c] in &mesh.faces {
        let pa = mesh.positions[a as usize];
        let pb = mesh.positions[b as usize];
        let pc = mesh.positions[c as usize];
        add_cotangent_edge(&mut matrix, a, b, pa, pb, pc);
        add_cotangent_edge(&mut matrix, b, c, pb, pc, pa);
        add_cotangent_edge(&mut matrix, c, a, pc, pa, pb);
    }

    let mut row_sums = vec![0.0_f64; n];
    for &(row, column, value) in &matrix.triplets {
        if row != column {
            row_sums[row as usize] += value;
        }
    }
    for (row, sum) in row_sums.iter().enumerate() {
        matrix.triplets.push((row as u32, row as u32, -sum));
    }

    matrix
}

/// Laplacian'ı konumlara uygular; her eksen için ayrı çarpım yapıp delta koordinatları döner.
///
/// # Panikler
///
/// `positions.len() != l.n` ise panikler.
pub fn apply_laplacian(l: &SparseMatrix, positions: &[Vec3]) -> Vec<Vec3> {
    assert_eq!(
        positions.len(),
        l.n,
        "konum sayısı matris boyutuyla eşleşmeli"
    );

    let x: Vec<f64> = positions.iter().map(|p| p[0]).collect();
    let y: Vec<f64> = positions.iter().map(|p| p[1]).collect();
    let z: Vec<f64> = positions.iter().map(|p| p[2]).collect();

    let delta_x = l.mul_vec(&x);
    let delta_y = l.mul_vec(&y);
    let delta_z = l.mul_vec(&z);

    delta_x
        .into_iter()
        .zip(delta_y)
        .zip(delta_z)
        .map(|((dx, dy), dz)| [dx, dy, dz])
        .collect()
}
