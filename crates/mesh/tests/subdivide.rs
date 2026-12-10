//! Bölgesel alt bölümleme testleri (sentetik, hasta verisi yok).

mod common;

use std::collections::BTreeMap;

use common::{cube, grid_5x5, square, tetrahedron};
use naso_mesh::{MeshError, TriMesh, subdivide_region};

const EPS: f64 = 1e-12;

fn edge_counts(mesh: &TriMesh) -> BTreeMap<[u32; 2], usize> {
    let mut counts = BTreeMap::new();
    for &[a, b, c] in &mesh.faces {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            *counts
                .entry(if i < j { [i, j] } else { [j, i] })
                .or_insert(0) += 1;
        }
    }
    counts
}

fn euler(mesh: &TriMesh) -> i64 {
    mesh.vertex_count() as i64 - mesh.edges().len() as i64 + mesh.face_count() as i64
}

fn assert_manifold(mesh: &TriMesh) {
    for (edge, count) in edge_counts(mesh) {
        assert!((1..=2).contains(&count), "kenar {edge:?} {count} yüze ait");
    }
}

fn assert_close(a: &[[f64; 3]], b: &[[f64; 3]]) {
    assert_eq!(a.len(), b.len());
    for (p, q) in a.iter().zip(b) {
        for k in 0..3 {
            assert!((p[k] - q[k]).abs() <= EPS, "{p:?} != {q:?}");
        }
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[test]
fn square_one_face_selected() {
    let mesh = square();
    let sub = subdivide_region(&mesh, &[true, false], 1, false).unwrap();
    // 3 yeni orta nokta; seçili 1→4, komşu (köşegen bölünmüş) 1→2.
    assert_eq!(sub.mesh.vertex_count(), 7);
    assert_eq!(sub.mesh.face_count(), 6);
    assert_manifold(&sub.mesh);
    // 4 sınır kenarından 2'si bölündü -> 2·2 + 2 = 6.
    assert_eq!(sub.mesh.boundary_edges().len(), 6);
    assert_eq!(&sub.mesh.positions[..4], &mesh.positions[..]);
    assert_eq!(sub.face_parent.iter().filter(|&&p| p == 0).count(), 4);
    assert_eq!(sub.face_parent.iter().filter(|&&p| p == 1).count(), 2);
}

#[test]
fn transition_three_way_has_no_t_junction() {
    // 5x5 ızgarada tek yüz seçilir; komşular 1→2 / 1→3 olur.
    let mesh = grid_5x5();
    let mut mask = vec![false; mesh.face_count()];
    mask[10] = true;
    let sub = subdivide_region(&mesh, &mask, 1, false).unwrap();
    assert_manifold(&sub.mesh);
    // Yüzey alanı korunur (doğrusal bölme, düzlemsel).
    let before: f64 = mesh.face_areas().iter().sum();
    let after: f64 = sub.mesh.face_areas().iter().sum();
    assert!((before - after).abs() <= 1e-12);
    // Sınır kenarı uzunluk toplamı korunur: T-birleşimi/çatlak yok.
    assert_eq!(euler(&sub.mesh), euler(&mesh));
}

#[test]
fn closed_meshes_stay_watertight() {
    for mesh in [cube(), tetrahedron()] {
        for mask_all in [false, true] {
            let mut mask = vec![false; mesh.face_count()];
            mask[0] = true;
            mask[1] = true;
            if mask_all {
                mask.iter_mut().for_each(|m| *m = true);
            }
            for smooth in [false, true] {
                for levels in [1, 2] {
                    let sub = subdivide_region(&mesh, &mask, levels, smooth).unwrap();
                    assert!(sub.mesh.boundary_edges().is_empty());
                    assert_manifold(&sub.mesh);
                    assert_eq!(euler(&sub.mesh), 2);
                    assert!(sub.mesh.face_count() > mesh.face_count());
                }
            }
        }
    }
}

#[test]
fn upsample_reproduces_positions_and_rows_sum_to_one() {
    let mesh = cube();
    let mut mask = vec![false; mesh.face_count()];
    mask[3] = true;
    for smooth in [false, true] {
        let sub = subdivide_region(&mesh, &mask, 2, smooth).unwrap();
        assert_close(&sub.upsample.apply(&mesh.positions), &sub.mesh.positions);
        assert_eq!(sub.upsample.n_dense(), sub.mesh.vertex_count());
        assert_eq!(sub.upsample.n_source, mesh.vertex_count());
        for row in &sub.upsample.rows {
            let s: f64 = row.iter().map(|&(_, w)| w).sum();
            assert!((s - 1.0).abs() <= EPS);
        }
        for (i, row) in sub
            .upsample
            .rows
            .iter()
            .enumerate()
            .take(mesh.vertex_count())
        {
            assert_eq!(row, &vec![(i as u32, 1.0)]);
        }
        assert_eq!(&sub.mesh.positions[..8], &mesh.positions[..]);
        let x: Vec<f64> = (0..8).map(|i| i as f64).collect();
        let xs = sub.upsample.apply_scalar(&x);
        assert_eq!(xs.len(), sub.mesh.vertex_count());
        assert_eq!(&xs[..8], &x[..]);
    }
}

#[test]
fn two_levels_equal_two_single_levels() {
    let mesh = cube();
    let mut mask = vec![false; mesh.face_count()];
    mask[0] = true;
    for smooth in [false, true] {
        let two = subdivide_region(&mesh, &mask, 2, smooth).unwrap();
        let one = subdivide_region(&mesh, &mask, 1, smooth).unwrap();
        let mask2: Vec<bool> = one.face_parent.iter().map(|&p| mask[p as usize]).collect();
        let again = subdivide_region(&one.mesh, &mask2, 1, smooth).unwrap();
        assert_close(&two.mesh.positions, &again.mesh.positions);
        assert_eq!(two.mesh.faces, again.mesh.faces);
        let parents: Vec<u32> = again
            .face_parent
            .iter()
            .map(|&p| one.face_parent[p as usize])
            .collect();
        assert_eq!(two.face_parent, parents);
    }
}

#[test]
fn smooth_keeps_planar_and_originals() {
    let mesh = grid_5x5();
    let mask = vec![true; mesh.face_count()];
    let sub = subdivide_region(&mesh, &mask, 2, true).unwrap();
    for p in &sub.mesh.positions {
        assert!(p[2].abs() <= EPS);
    }
    assert_eq!(
        &sub.mesh.positions[..mesh.vertex_count()],
        &mesh.positions[..]
    );

    // Kapalı mesh'te smooth, doğrusaldan farklı (küp yüzeyinden ayrılır).
    let c = cube();
    let lin = subdivide_region(&c, &[true; 12], 1, false).unwrap();
    let smo = subdivide_region(&c, &[true; 12], 1, true).unwrap();
    assert_ne!(lin.mesh.positions, smo.mesh.positions);
    assert_eq!(&smo.mesh.positions[..8], &c.positions[..]);
}

#[test]
fn face_orientation_is_preserved() {
    let mesh = cube();
    let normals = mesh.face_normals();
    let mut mask = vec![false; mesh.face_count()];
    mask[2] = true;
    mask[5] = true;
    let sub = subdivide_region(&mesh, &mask, 1, false).unwrap();
    for (f, n) in sub.mesh.face_normals().iter().enumerate() {
        let parent = sub.face_parent[f] as usize;
        assert!(dot(*n, normals[parent]) > 0.99, "yüz {f} yönü değişti");
    }
}

#[test]
fn empty_mask_is_identity() {
    let mesh = cube();
    let sub = subdivide_region(&mesh, &vec![false; mesh.face_count()], 3, true).unwrap();
    assert_eq!(sub.mesh.positions, mesh.positions);
    assert_eq!(sub.mesh.faces, mesh.faces);
    assert_eq!(sub.upsample.n_dense(), mesh.vertex_count());
    assert_eq!(sub.upsample.rows, naso_mesh::Upsample::identity(8).rows);
    assert_eq!(sub.face_parent, (0..12).collect::<Vec<u32>>());

    let zero = subdivide_region(&mesh, &[true; 12], 0, false).unwrap();
    assert_eq!(zero.mesh.faces, mesh.faces);
}

#[test]
fn uvs_interpolated_and_normals_recomputed() {
    let mut mesh = square();
    mesh.uvs = Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    mesh.normals = Some(mesh.compute_vertex_normals());
    let sub = subdivide_region(&mesh, &[true, true], 1, false).unwrap();
    let uvs = sub.mesh.uvs.as_ref().unwrap();
    assert_eq!(uvs.len(), sub.mesh.vertex_count());
    // Düzlemsel kare: uv = (x, y).
    for (p, uv) in sub.mesh.positions.iter().zip(uvs) {
        assert!((p[0] - uv[0]).abs() <= EPS && (p[1] - uv[1]).abs() <= EPS);
    }
    let normals = sub.mesh.normals.as_ref().unwrap();
    assert_eq!(normals.len(), sub.mesh.vertex_count());
    assert!(normals.iter().all(|n| (n[2] - 1.0).abs() <= EPS));
}

#[test]
fn mask_length_mismatch_is_error() {
    let err = subdivide_region(&cube(), &[true], 1, false).unwrap_err();
    assert!(matches!(err, MeshError::AttributeLength { .. }));
}
