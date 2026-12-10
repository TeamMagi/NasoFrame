//! Laplacian ve seyrek matris testleri.

mod common;

use common::{cube, grid_5x5, single_triangle, square, tetrahedron};
use naso_mesh::{SparseMatrix, TriMesh, apply_laplacian, cotangent_laplacian, uniform_laplacian};

const ROW_SUM_EPS: f64 = 1e-12;

fn assert_row_sums_zero(matrix: &SparseMatrix) {
    let dense = matrix.to_dense();
    for (row_index, row) in dense.iter().enumerate() {
        let sum: f64 = row.iter().sum();
        assert!(
            sum.abs() <= ROW_SUM_EPS,
            "satır {row_index} toplamı {sum}, sıfır beklenirdi"
        );
    }
}

fn assert_symmetric(matrix: &SparseMatrix, tolerance: f64) {
    let dense = matrix.to_dense();
    for (i, row) in dense.iter().enumerate() {
        for (j, value) in row.iter().enumerate() {
            assert!(
                (value - dense[j][i]).abs() <= tolerance,
                "matris simetrik değil: ({i},{j}) = {value}, ({j},{i}) = {}",
                dense[j][i]
            );
        }
    }
}

fn assert_all_finite(matrix: &SparseMatrix) {
    for &(_, _, value) in &matrix.triplets {
        assert!(value.is_finite(), "NaN/sonsuz ağırlık: {value}");
    }
}

#[test]
fn sparse_matrix_sums_duplicate_triplets() {
    let matrix = SparseMatrix {
        n: 2,
        triplets: vec![(0, 1, 2.0), (0, 1, 3.0), (1, 0, -1.0)],
    };
    assert_eq!(matrix.mul_vec(&[1.0, 2.0]), vec![10.0, -1.0]);
    assert_eq!(matrix.to_dense(), vec![vec![0.0, 5.0], vec![-1.0, 0.0]]);
}

#[test]
fn uniform_laplacian_tetrahedron_matches_expected_dense() {
    let matrix = uniform_laplacian(&tetrahedron());
    assert_eq!(matrix.n, 4);
    assert_eq!(
        matrix.to_dense(),
        vec![
            vec![3.0, -1.0, -1.0, -1.0],
            vec![-1.0, 3.0, -1.0, -1.0],
            vec![-1.0, -1.0, 3.0, -1.0],
            vec![-1.0, -1.0, -1.0, 3.0],
        ]
    );
}

#[test]
fn uniform_laplacian_rows_and_symmetry() {
    for mesh in [tetrahedron(), cube(), grid_5x5()] {
        let matrix = uniform_laplacian(&mesh);
        assert_eq!(matrix.n, mesh.vertex_count());
        assert_row_sums_zero(&matrix);
        assert_symmetric(&matrix, 0.0);
    }
}

#[test]
fn cotangent_laplacian_rows_and_symmetry() {
    for mesh in [
        single_triangle(),
        square(),
        tetrahedron(),
        cube(),
        grid_5x5(),
    ] {
        let matrix = cotangent_laplacian(&mesh);
        assert_eq!(matrix.n, mesh.vertex_count());
        assert_row_sums_zero(&matrix);
        assert_symmetric(&matrix, ROW_SUM_EPS);
        assert_all_finite(&matrix);
    }
}

#[test]
fn cotangent_laplacian_is_zero_on_flat_grid_interior() {
    let mesh = grid_5x5();
    let delta = apply_laplacian(&cotangent_laplacian(&mesh), &mesh.positions);

    for y in 1..4 {
        for x in 1..4 {
            let vertex = y * 5 + x;
            for (axis, value) in delta[vertex].iter().enumerate() {
                assert!(
                    value.abs() < 1e-9,
                    "iç köşe {vertex} eksen {axis} deltası {value}"
                );
            }
        }
    }
}

#[test]
fn cotangent_laplacian_ignores_degenerate_triangles() {
    let mesh = TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        vec![[0, 1, 2]],
    )
    .unwrap();

    let matrix = cotangent_laplacian(&mesh);
    assert_all_finite(&matrix);
    assert_row_sums_zero(&matrix);
    for row in matrix.to_dense() {
        for value in row {
            assert_eq!(value, 0.0);
        }
    }
}

#[test]
fn apply_laplacian_matches_manual_uniform_result() {
    let mesh = single_triangle();
    let delta = apply_laplacian(&uniform_laplacian(&mesh), &mesh.positions);
    assert_eq!(
        delta,
        vec![[-1.0, -1.0, 0.0], [2.0, -1.0, 0.0], [-1.0, 2.0, 0.0]]
    );
}

#[test]
fn apply_laplacian_matches_dense_multiplication() {
    let mesh = grid_5x5();
    let matrix = cotangent_laplacian(&mesh);
    let dense = matrix.to_dense();
    let delta = apply_laplacian(&matrix, &mesh.positions);

    for (row, values) in dense.iter().enumerate() {
        let mut expected = [0.0_f64; 3];
        for (weight, position) in values.iter().zip(&mesh.positions) {
            expected[0] += weight * position[0];
            expected[1] += weight * position[1];
            expected[2] += weight * position[2];
        }
        for (axis, (actual, want)) in delta[row].iter().zip(expected).enumerate() {
            assert!(
                (actual - want).abs() <= 1e-12,
                "köşe {row} eksen {axis}: {actual} != {want}"
            );
        }
    }
}
