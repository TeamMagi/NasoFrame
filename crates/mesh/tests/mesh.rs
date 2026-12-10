//! `TriMesh` public API testleri.

mod common;

use common::{cube, single_triangle, square, tetrahedron};
use naso_mesh::cotangent_laplacian;
use naso_mesh::uniform_laplacian;
use naso_mesh::{MeshError, TriMesh, apply_laplacian};

const EPS: f64 = 1e-12;

fn assert_approx(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= EPS,
        "beklenen {expected}, bulunan {actual}"
    );
}

#[test]
fn new_preserves_vertex_and_face_order() {
    let positions = vec![[3.0, 1.0, 2.0], [0.0, 0.0, 0.0], [1.0, 2.0, 3.0]];
    let faces = vec![[2, 0, 1]];
    let mesh = TriMesh::new(positions.clone(), faces.clone()).unwrap();
    assert_eq!(mesh.positions, positions);
    assert_eq!(mesh.faces, faces);
    assert!(mesh.uvs.is_none());
    assert!(mesh.normals.is_none());
}

#[test]
fn counts_and_bounding_box() {
    let mesh = cube();
    assert_eq!(mesh.vertex_count(), 8);
    assert_eq!(mesh.face_count(), 12);
    assert_eq!(mesh.bounding_box(), Some(([0.0; 3], [1.0; 3])));
}

#[test]
fn empty_mesh_has_no_bounding_box() {
    let mesh = TriMesh::new(Vec::new(), Vec::new()).unwrap();
    assert_eq!(mesh.vertex_count(), 0);
    assert_eq!(mesh.face_count(), 0);
    assert_eq!(mesh.bounding_box(), None);
    assert!(mesh.face_normals().is_empty());
    assert!(mesh.edges().is_empty());
}

#[test]
fn validate_rejects_face_index_out_of_range() {
    let error = TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![[0, 1, 3]],
    )
    .unwrap_err();
    assert_eq!(
        error,
        MeshError::FaceIndexOutOfRange {
            face: 0,
            index: 3,
            vertex_count: 3,
        }
    );
}

#[test]
fn validate_rejects_degenerate_face() {
    let error = TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![[0, 1, 1]],
    )
    .unwrap_err();
    assert_eq!(error, MeshError::DegenerateFace { face: 0 });
}

#[test]
fn validate_rejects_attribute_length_mismatch() {
    let mut mesh = square();
    mesh.uvs = Some(vec![[0.0, 0.0]]);
    assert_eq!(
        mesh.validate(),
        Err(MeshError::AttributeLength {
            name: "uvs",
            expected: 4,
            got: 1,
        })
    );

    mesh.uvs = None;
    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 3]);
    assert_eq!(
        mesh.validate(),
        Err(MeshError::AttributeLength {
            name: "normals",
            expected: 4,
            got: 3,
        })
    );

    mesh.normals = Some(vec![[0.0, 0.0, 1.0]; 4]);
    assert_eq!(mesh.validate(), Ok(()));
}

#[test]
fn validate_rejects_non_finite_position() {
    let mut mesh = square();
    mesh.positions[1][0] = f64::NAN;
    assert_eq!(mesh.validate(), Err(MeshError::NonFinite { vertex: 1 }));

    mesh.positions[1][0] = 0.0;
    mesh.positions[2][2] = f64::INFINITY;
    assert_eq!(mesh.validate(), Err(MeshError::NonFinite { vertex: 2 }));
}

#[test]
fn face_normals_are_unit_z_on_flat_square() {
    let normals = square().face_normals();
    assert_eq!(normals.len(), 2);
    for normal in normals {
        assert_approx(normal[0], 0.0);
        assert_approx(normal[1], 0.0);
        assert_approx(normal[2], 1.0);
    }
}

#[test]
fn degenerate_face_has_zero_normal_and_area() {
    let mesh = TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
        vec![[0, 1, 2]],
    )
    .unwrap();
    assert_eq!(mesh.face_normals(), vec![[0.0, 0.0, 0.0]]);
    assert_eq!(mesh.face_areas(), vec![0.0]);
    assert_eq!(mesh.compute_vertex_normals(), vec![[0.0, 0.0, 0.0]; 3]);
}

#[test]
fn face_areas_are_half_of_unit_square() {
    assert_eq!(single_triangle().face_areas(), vec![0.5]);
    assert_eq!(square().face_areas(), vec![0.5, 0.5]);
}

#[test]
fn vertex_normals_on_flat_square_point_up() {
    let normals = square().compute_vertex_normals();
    assert_eq!(normals.len(), 4);
    for normal in normals {
        assert_approx(normal[0], 0.0);
        assert_approx(normal[1], 0.0);
        assert_approx(normal[2], 1.0);
    }
}

#[test]
fn vertex_normals_on_cube_point_along_diagonals() {
    let expected = 1.0 / 3.0_f64.sqrt();
    let normals = cube().compute_vertex_normals();
    assert_eq!(normals.len(), 8);
    for normal in normals {
        assert_approx(normal[0].abs(), expected);
        assert_approx(normal[1].abs(), expected);
        assert_approx(normal[2].abs(), expected);
    }
}

#[test]
fn with_vertex_normals_fills_normals_only() {
    let mesh = cube();
    let positions = mesh.positions.clone();
    let faces = mesh.faces.clone();

    let mesh = mesh.with_vertex_normals();
    let normals = mesh.normals.expect("normaller doldurulmalı");
    assert_eq!(normals.len(), 8);
    assert_eq!(mesh.positions, positions);
    assert_eq!(mesh.faces, faces);
}

#[test]
fn edges_are_sorted_and_unique() {
    let mesh = cube();
    let edges = mesh.edges();
    for edge in &edges {
        assert!(edge[0] < edge[1], "kenar sıralı olmalı: {edge:?}");
    }
    let mut sorted = edges.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(edges, sorted);
}

#[test]
fn edges_counts_match_topology() {
    assert_eq!(single_triangle().edges().len(), 3);
    assert_eq!(square().edges().len(), 5);
    assert_eq!(tetrahedron().edges().len(), 6);
    assert_eq!(cube().edges().len(), 18);
}

#[test]
fn boundary_edges_of_closed_and_open_meshes() {
    assert!(cube().boundary_edges().is_empty());
    assert!(tetrahedron().boundary_edges().is_empty());
    assert_eq!(
        square().boundary_edges(),
        vec![[0, 1], [0, 3], [1, 2], [2, 3]]
    );
}

#[test]
fn vertex_neighbors_are_sorted_and_unique() {
    let tetrahedron = tetrahedron();
    let expected = vec![vec![1, 2, 3], vec![0, 2, 3], vec![0, 1, 3], vec![0, 1, 2]];
    assert_eq!(tetrahedron.vertex_neighbors(), expected);

    for neighbors in square().vertex_neighbors() {
        let mut sorted = neighbors.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(neighbors, sorted);
    }
}

#[test]
fn no_operation_changes_vertex_order() {
    let mut mesh = cube();
    mesh.uvs = Some(vec![[0.0, 0.0]; 8]);
    mesh.validate().unwrap();

    let positions = mesh.positions.clone();
    let faces = mesh.faces.clone();
    let uvs = mesh.uvs.clone();

    let _ = mesh.bounding_box();
    let _ = mesh.face_normals();
    let _ = mesh.face_areas();
    let _ = mesh.compute_vertex_normals();
    let _ = mesh.edges();
    let _ = mesh.boundary_edges();
    let _ = mesh.vertex_neighbors();
    let _ = apply_laplacian(&uniform_laplacian(&mesh), &mesh.positions);
    let _ = apply_laplacian(&cotangent_laplacian(&mesh), &mesh.positions);

    let with_normals = mesh.clone().with_vertex_normals();

    assert_eq!(mesh.positions, positions);
    assert_eq!(mesh.faces, faces);
    assert_eq!(mesh.uvs, uvs);
    assert_eq!(with_normals.positions, positions);
    assert_eq!(with_normals.faces, faces);
    assert_eq!(with_normals.uvs, uvs);
}
