//! Köşe görünürlüğü testleri.

mod common;

use common::cube;
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

const PI: f64 = std::f64::consts::PI;

#[test]
fn cube_front_vertices_visible_back_vertices_hidden() {
    let cam = Camera::look_at(
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 3.0,
        128,
        128,
    );
    let mesh = cube();
    let out = CpuRenderer
        .render(&mesh, &cam, &RenderOptions::default())
        .expect("render başarılı");

    let visible = out.visible_vertices(&mesh, &cam, 1e-3);
    assert_eq!(visible.len(), 8);
    for (index, &flag) in visible.iter().enumerate() {
        if index < 4 {
            assert!(flag, "ön köşe {index} görünmeli");
        } else {
            assert!(!flag, "arka köşe {index} görünmemeli");
        }
    }
}
