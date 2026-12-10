//! Kamera modeli testleri: izdüşüm, look_at, merkez ve doğrulama.

mod common;

use common::{cube, direct_camera};
use naso_render::{Camera, CpuRenderer, RenderError, RenderOptions, Renderer};

const PI: f64 = std::f64::consts::PI;

#[test]
fn project_agrees_with_world_to_camera() {
    let cam = Camera::look_at(
        [0.3, -1.2, 4.0],
        [0.1, 0.2, 0.0],
        [0.0, 1.0, 0.0],
        1.0,
        640,
        480,
    );
    let p = [0.2, 0.4, 0.5];
    let c = cam.world_to_camera(p);

    // R · p + t bağımsız olarak da doğrulanır.
    for row in 0..3 {
        let expected = cam.rotation[row][0] * p[0]
            + cam.rotation[row][1] * p[1]
            + cam.rotation[row][2] * p[2]
            + cam.translation[row];
        assert!((c[row] - expected).abs() < 1e-12);
    }

    let (pixel, depth) = cam.project(p).expect("nokta kameranın önünde");
    assert!((depth - c[2]).abs() < 1e-12);
    let expected_u = cam.fx * c[0] / c[2] + cam.cx;
    let expected_v = cam.fy * c[1] / c[2] + cam.cy;
    assert!((pixel[0] - expected_u).abs() < 1e-9);
    assert!((pixel[1] - expected_v).abs() < 1e-9);
}

#[test]
fn look_at_puts_target_at_center_and_up_points_up() {
    let eye = [0.5, -2.0, 3.0];
    let target = [0.1, 0.2, -0.4];
    let cam = Camera::look_at(eye, target, [0.0, 1.0, 0.0], 0.9, 320, 240);

    let (center, _) = cam.project(target).expect("hedef önde");
    assert!((center[0] - 160.0).abs() < 1e-9);
    assert!((center[1] - 120.0).abs() < 1e-9);

    // Dünya yukarısındaki nokta görüntüde yukarıda (v azalır) görünür.
    let above = [target[0], target[1] + 0.1, target[2]];
    let (up_pixel, _) = cam.project(above).expect("üst nokta önde");
    assert!(up_pixel[1] < center[1], "up görüntüde yukarı olmalı");
    assert!((up_pixel[0] - center[0]).abs() < 1e-6);

    // Kamera y ekseni (aşağı) dünya yukarısıyla negatif iç çarpım vermeli.
    let down = cam.rotation[1];
    assert!(down[1] < 0.0);
}

#[test]
fn camera_center_matches_eye() {
    let eye = [-1.5, 0.25, 2.75];
    let cam = Camera::look_at(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.1, 128, 128);
    let center = cam.camera_center();
    for axis in 0..3 {
        assert!((center[axis] - eye[axis]).abs() < 1e-9);
    }
}

#[test]
fn focal_follows_vertical_fov() {
    let fov = 0.9;
    let cam = Camera::look_at(
        [0.0, 0.0, -2.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        fov,
        320,
        240,
    );
    let expected = 120.0 / (fov * 0.5).tan();
    assert!((cam.fy - expected).abs() < 1e-9);
    assert!((cam.fx - cam.fy).abs() < 1e-12);
    assert!((cam.cx - 160.0).abs() < 1e-12);
    assert!((cam.cy - 120.0).abs() < 1e-12);
}

#[test]
fn behind_camera_projects_to_none() {
    let cam = Camera::look_at(
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0],
        PI / 2.0,
        64,
        64,
    );
    assert!(cam.project([0.0, 0.0, -1.0]).is_none());
    assert!(cam.project([0.0, 0.0, 0.0]).is_none());
    assert!(cam.project([1.0, 0.0, 1.0]).is_some());
}

#[test]
fn invalid_cameras_are_rejected() {
    let good = direct_camera(50.0, 50.0, 32.0, 32.0, 64, 64);

    let mut bad = good.clone();
    bad.fx = 0.0;
    assert!(matches!(
        bad.validate(),
        Err(RenderError::InvalidFocal { .. })
    ));

    let mut bad = good.clone();
    bad.fy = -1.0;
    assert!(matches!(
        bad.validate(),
        Err(RenderError::InvalidFocal { .. })
    ));

    let mut bad = good.clone();
    bad.width = 0;
    assert!(matches!(
        bad.validate(),
        Err(RenderError::InvalidSize { .. })
    ));

    let mut bad = good.clone();
    bad.rotation[0] = [2.0, 0.0, 0.0];
    assert!(matches!(
        bad.validate(),
        Err(RenderError::RotationNotOrthonormal)
    ));

    // Dik ama determinant -1 (yansıma).
    let mut bad = good.clone();
    bad.rotation[2] = [0.0, 0.0, -1.0];
    assert!(matches!(
        bad.validate(),
        Err(RenderError::RotationDeterminant(_))
    ));

    let mut bad = good.clone();
    bad.translation[1] = f64::NAN;
    assert!(matches!(bad.validate(), Err(RenderError::NonFiniteCamera)));

    // Renderer da aynı doğrulamayı uygular.
    let mesh = cube();
    let mut bad = good.clone();
    bad.fx = -3.0;
    assert!(
        CpuRenderer
            .render(&mesh, &bad, &RenderOptions::default())
            .is_err()
    );
}
