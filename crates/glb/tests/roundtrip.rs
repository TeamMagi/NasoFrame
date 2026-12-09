//! GLB yazma/okuma round-trip testleri.

mod common;

use common::{cube, grid_mesh, texture};
use naso_glb::{GlbScene, read_glb, write_glb};
use naso_mesh::TriMesh;

const POSITION_TOLERANCE: f64 = 1e-5;
const ATTRIBUTE_TOLERANCE: f64 = 1e-6;

fn assert_positions_close(actual: &[[f64; 3]], expected: &[[f64; 3]]) {
    assert_eq!(actual.len(), expected.len(), "köşe sayısı değişti");
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        for axis in 0..3 {
            assert!(
                (a[axis] - e[axis]).abs() < POSITION_TOLERANCE,
                "köşe {index} eksen {axis}: {} != {}",
                a[axis],
                e[axis]
            );
        }
    }
}

fn assert_vec3_close(actual: &[[f64; 3]], expected: &[[f64; 3]]) {
    assert_eq!(actual.len(), expected.len(), "vektör sayısı değişti");
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        for axis in 0..3 {
            assert!(
                (a[axis] - e[axis]).abs() < ATTRIBUTE_TOLERANCE,
                "vektör {index} eksen {axis}: {} != {}",
                a[axis],
                e[axis]
            );
        }
    }
}

fn assert_uvs_close(actual: &[[f64; 2]], expected: &[[f64; 2]]) {
    assert_eq!(actual.len(), expected.len(), "UV sayısı değişti");
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        for axis in 0..2 {
            assert!(
                (a[axis] - e[axis]).abs() < ATTRIBUTE_TOLERANCE,
                "UV {index} eksen {axis}: {} != {}",
                a[axis],
                e[axis]
            );
        }
    }
}

#[test]
fn cube_with_texture_roundtrip_is_lossless() {
    let mesh = cube();
    let scene = GlbScene {
        mesh: mesh.clone(),
        texture: Some(texture()),
        name: Some("test küpü".to_string()),
        extras: Some(serde_json::json!({
            "kaynak": "birim testi",
            "sürüm": 1,
            "etiketler": ["küp", "doku"],
        })),
    };

    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");
    let read = read_glb(&bytes).expect("okuma başarılı olmalı");

    assert_eq!(read.mesh.positions.len(), mesh.positions.len());
    assert_eq!(read.mesh.faces, mesh.faces);
    assert_positions_close(&read.mesh.positions, &mesh.positions);

    let expected_normals = mesh.normals.as_deref().expect("küp normalleri var");
    let actual_normals = read.mesh.normals.as_deref().expect("normaller okunmalı");
    assert_vec3_close(actual_normals, expected_normals);

    let expected_uvs = mesh.uvs.as_deref().expect("küp UV'leri var");
    let actual_uvs = read.mesh.uvs.as_deref().expect("UV'ler okunmalı");
    assert_uvs_close(actual_uvs, expected_uvs);

    let read_texture = read.texture.expect("doku okunmalı");
    assert_eq!(read_texture.mime_type, "image/png");
    assert_eq!(read_texture.bytes, common::PNG_BYTES);

    assert_eq!(read.name.as_deref(), Some("test küpü"));
    assert_eq!(read.extras, scene.extras);
}

#[test]
fn mesh_without_texture_or_normals_roundtrips() {
    let mut mesh = cube();
    mesh.normals = None;

    let scene = GlbScene {
        mesh: mesh.clone(),
        texture: None,
        name: None,
        extras: None,
    };

    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");
    let read = read_glb(&bytes).expect("okuma başarılı olmalı");

    assert_eq!(read.mesh.faces, mesh.faces);
    assert_positions_close(&read.mesh.positions, &mesh.positions);
    assert_uvs_close(
        read.mesh.uvs.as_deref().expect("UV'ler okunmalı"),
        mesh.uvs.as_deref().expect("küp UV'leri var"),
    );
    assert!(read.mesh.normals.is_none(), "normal yazılmamalıydı");
    assert!(read.texture.is_none(), "doku yazılmamalıydı");
    assert!(read.name.is_none());
    assert!(read.extras.is_none());
}

#[test]
fn mesh_without_uvs_or_texture_roundtrips() {
    let mut mesh = cube();
    mesh.normals = None;
    mesh.uvs = None;

    let scene = GlbScene {
        mesh: mesh.clone(),
        texture: None,
        name: Some("çıplak küp".to_string()),
        extras: None,
    };

    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");
    let read = read_glb(&bytes).expect("okuma başarılı olmalı");

    assert_eq!(read.mesh.faces, mesh.faces);
    assert_positions_close(&read.mesh.positions, &mesh.positions);
    assert!(read.mesh.uvs.is_none());
    assert!(read.mesh.normals.is_none());
    assert_eq!(read.name.as_deref(), Some("çıplak küp"));
}

#[test]
fn large_grid_preserves_vertex_order() {
    let mesh = grid_mesh(71, 71);
    assert!(
        mesh.positions.len() >= 5000,
        "ızgara yeterince büyük olmalı: {}",
        mesh.positions.len()
    );

    let scene = GlbScene {
        mesh: mesh.clone(),
        texture: Some(texture()),
        name: Some("ızgara".to_string()),
        extras: None,
    };

    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");
    let read = read_glb(&bytes).expect("okuma başarılı olmalı");

    assert_eq!(read.mesh.positions.len(), mesh.positions.len());
    assert_eq!(read.mesh.faces, mesh.faces);
    assert_positions_close(&read.mesh.positions, &mesh.positions);
    assert_vec3_close(
        read.mesh.normals.as_deref().expect("normaller okunmalı"),
        mesh.normals.as_deref().expect("normaller var"),
    );
    assert_uvs_close(
        read.mesh.uvs.as_deref().expect("UV'ler okunmalı"),
        mesh.uvs.as_deref().expect("UV'ler var"),
    );

    let read_texture = read.texture.expect("doku okunmalı");
    assert_eq!(read_texture.bytes, common::PNG_BYTES);
}

#[test]
fn empty_mesh_roundtrips() {
    let mesh = TriMesh::new(Vec::new(), Vec::new()).expect("boş mesh geçerli");
    let scene = GlbScene {
        mesh,
        texture: None,
        name: None,
        extras: None,
    };

    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");
    let read = read_glb(&bytes).expect("okuma başarılı olmalı");

    assert!(read.mesh.positions.is_empty());
    assert!(read.mesh.faces.is_empty());
}
