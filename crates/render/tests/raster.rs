//! Rasterizer testleri: silüet, derinlik, perspektif, UV, culling ve normaller.

mod common;

use common::{cube, direct_camera, square, uv_square};
use naso_mesh::TriMesh;
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

const PI: f64 = std::f64::consts::PI;

#[test]
fn front_square_covers_exact_rectangle_without_gaps() {
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let mesh = square(2.0);
    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    assert_eq!(out.depth.len(), 64 * 64);
    let covered = out.silhouette.iter().filter(|&&s| s == 1).count();
    assert_eq!(covered, 16 * 16, "kare tam 256 piksel kaplamalı");

    let mut counts = vec![0usize; mesh.faces.len()];
    for y in 0..64 {
        for x in 0..64 {
            let i = out.index(x, y);
            let inside = (24..40).contains(&x) && (24..40).contains(&y);
            if inside {
                assert_eq!(out.silhouette[i], 1, "piksel ({x},{y}) kaplı olmalı");
                assert_eq!(out.depth[i], 2.0, "derinlik sabit ve doğru");
                let face = out.face_id[i];
                assert_ne!(face, u32::MAX);
                counts[face as usize] += 1;
                let b = out.barycentric[i];
                assert!((b[0] + b[1] + b[2] - 1.0).abs() < 1e-5);
            } else {
                assert_eq!(out.silhouette[i], 0, "piksel ({x},{y}) boş olmalı");
                assert_eq!(out.face_id[i], u32::MAX);
                assert_eq!(out.barycentric[i], [0.0, 0.0, 0.0]);
                assert!(out.depth[i].is_infinite());
            }
        }
    }

    // Köşegen tam bir üçgene aittir: ne çift boyama ne boşluk.
    counts.sort_unstable();
    assert_eq!(counts, vec![120, 136], "köşegen fill rule ile tek yüze ait");
}

#[test]
fn tilted_plane_is_perspective_correct() {
    let cam = direct_camera(20.0, 20.0, 50.0, 50.0, 100, 100);
    let mesh = TriMesh::new(
        vec![[-2.0, -2.0, 2.0], [2.0, -2.0, 2.5], [-2.0, 2.0, 3.0]],
        vec![[0, 1, 2]],
    )
    .expect("geçerli üçgen");
    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    let mut checked = 0;
    for y in 0..100 {
        for x in 0..100 {
            let i = out.index(x, y);
            if out.silhouette[i] == 0 {
                continue;
            }
            let face = mesh.faces[out.face_id[i] as usize];
            let pa = mesh.positions[face[0] as usize];
            let pb = mesh.positions[face[1] as usize];
            let pc = mesh.positions[face[2] as usize];
            let b = out.barycentric[i];
            let (la, lb, lc) = (b[0] as f64, b[1] as f64, b[2] as f64);
            let p = [
                la * pa[0] + lb * pb[0] + lc * pc[0],
                la * pa[1] + lb * pb[1] + lc * pc[1],
                la * pa[2] + lb * pb[2] + lc * pc[2],
            ];

            // Perspektif-doğru barycentric, piksel merkezini geri vermeli.
            let (pixel, z) = cam.project(p).expect("nokta önde");
            assert!(
                (pixel[0] - (x as f64 + 0.5)).abs() < 1e-5,
                "piksel ({x},{y}) u={} beklenen {}",
                pixel[0],
                x as f64 + 0.5
            );
            assert!(
                (pixel[1] - (y as f64 + 0.5)).abs() < 1e-5,
                "piksel ({x},{y}) v={} beklenen {}",
                pixel[1],
                y as f64 + 0.5
            );
            assert!((z - out.depth[i] as f64).abs() < 1e-5);
            checked += 1;
        }
    }
    assert!(checked > 100, "yeterli piksel denetlendi: {checked}");
}

#[test]
fn uv_map_matches_analytic_values() {
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let mesh = uv_square(2.0);
    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    let uvs = out.uv.as_ref().expect("uv haritası üretilmeli");
    let mut checked = 0;
    for y in 0..64 {
        for x in 0..64 {
            let i = out.index(x, y);
            if out.silhouette[i] == 0 {
                continue;
            }
            // Düzlem z=2: u = 16x+32, v = 16y+32 ve uv = (x+0.5, y+0.5).
            let expected_u = ((x as f64 + 0.5) - 32.0) / 16.0 + 0.5;
            let expected_v = ((y as f64 + 0.5) - 32.0) / 16.0 + 0.5;
            assert!((uvs[i][0] as f64 - expected_u).abs() < 1e-4);
            assert!((uvs[i][1] as f64 - expected_v).abs() < 1e-4);
            checked += 1;
        }
    }
    assert_eq!(checked, 256);

    let opts = RenderOptions {
        want_uv: false,
        want_normals: false,
        ..RenderOptions::default()
    };
    let bare = CpuRenderer
        .render(&mesh, &cam, &opts)
        .expect("render başarılı");
    assert!(bare.uv.is_none());
    assert!(bare.normal.is_none());
}

#[test]
fn nearer_plane_wins_over_farther_plane() {
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let positions = vec![
        [-0.75, -0.75, 3.0],
        [0.75, -0.75, 3.0],
        [0.75, 0.75, 3.0],
        [-0.75, 0.75, 3.0],
        [-0.5, -0.5, 2.0],
        [0.5, -0.5, 2.0],
        [0.5, 0.5, 2.0],
        [-0.5, 0.5, 2.0],
    ];
    let faces = vec![[0, 2, 1], [0, 3, 2], [4, 6, 5], [4, 7, 6]];
    let mesh = TriMesh::new(positions, faces).expect("geçerli mesh");

    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    let mut covered = 0;
    for y in 24..40 {
        for x in 24..40 {
            let i = out.index(x, y);
            assert_eq!(out.silhouette[i], 1);
            assert_eq!(out.depth[i], 2.0, "yakın düzlem kazanmalı");
            assert!(
                out.face_id[i] == 2 || out.face_id[i] == 3,
                "görünen yüz yakın düzlemin üçgeni olmalı"
            );
            covered += 1;
        }
    }
    assert_eq!(covered, 256);
}

#[test]
fn cube_shows_only_front_face_and_culling_matches() {
    let cam = Camera::look_at(
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 3.0,
        128,
        128,
    );
    let mesh = cube();

    let unculled = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");
    let opts = RenderOptions {
        cull_backfaces: true,
        ..RenderOptions::default()
    };
    let culled = CpuRenderer
        .render(&mesh, &cam, &opts)
        .expect("render başarılı");

    // Kapalı mesh'te culling görünür sonucu değiştirmez.
    assert_eq!(unculled.depth, culled.depth);
    assert_eq!(unculled.face_id, culled.face_id);
    assert_eq!(unculled.silhouette, culled.silhouette);
    assert_eq!(unculled.barycentric, culled.barycentric);

    let mut covered = 0;
    for y in 0..128 {
        for x in 0..128 {
            let i = unculled.index(x, y);
            if unculled.silhouette[i] == 0 {
                continue;
            }
            covered += 1;
            assert!(unculled.face_id[i] <= 1, "yalnız ön yüz görünür");
            assert!((unculled.depth[i] - 3.0).abs() < 1e-6);

            if (62..=66).contains(&x) && (62..=66).contains(&y) {
                let n = unculled.normal.as_ref().expect("normal haritası")[i];
                assert!(n[2] < -0.9, "ön yüz normali kameraya bakmalı: {n:?}");
                assert!(n[0].abs() < 0.25 && n[1].abs() < 0.25);
            }
        }
    }
    assert!(covered > 4000, "küp yeterli piksel kaplamalı: {covered}");
}

#[test]
fn computed_vertex_normals_face_camera_on_flat_square() {
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let mesh = square(2.0);
    assert!(mesh.normals.is_none(), "normal hesaplama yolu sınanmalı");

    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");
    let normals = out.normal.as_ref().expect("normal haritası");
    for y in 24..40 {
        for x in 24..40 {
            let n = normals[out.index(x, y)];
            assert!((n[2] + 1.0).abs() < 1e-5, "normal {n:?}");
            assert!(n[0].abs() < 1e-5 && n[1].abs() < 1e-5);
        }
    }
}

#[test]
fn mesh_behind_camera_gives_empty_output() {
    // Kamera +z'ye bakıyor, kare ise -z'de.
    let cam = Camera::look_at(
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0],
        PI / 2.0,
        64,
        64,
    );
    let mesh = square(-2.0);
    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    assert!(out.silhouette.iter().all(|&s| s == 0));
    assert!(out.depth.iter().all(|d| d.is_infinite()));
    assert!(out.face_id.iter().all(|&f| f == u32::MAX));
    assert!(out.barycentric.iter().all(|&b| b == [0.0, 0.0, 0.0]));
    assert!(
        out.normal
            .as_ref()
            .expect("normal haritası")
            .iter()
            .all(|&n| n == [0.0, 0.0, 0.0])
    );
}
