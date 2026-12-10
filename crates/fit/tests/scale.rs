//! Ölçek tahmini testleri (SER-7).

use naso_facemodel::{FaceModel, synthetic::tiny_model};
use naso_fit::{
    Eye, FitError, IrisObservation, LandmarkFitConfig, ScaleInput, ScalePriors, ScaleSource,
    SyntheticConfig, apply_scale, estimate_scale, fit_landmarks, make_case,
};

const IRIS_MM: f64 = 11.7;

fn model() -> FaceModel {
    tiny_model(42)
}

fn transform(r: &[[f64; 3]; 3], t: &[f64; 3], p: &[f64; 3]) -> [f64; 3] {
    let mut out = *t;
    for i in 0..3 {
        for j in 0..3 {
            out[i] += r[i][j] * p[j];
        }
    }
    out
}

fn project(fx: f64, r: &[[f64; 3]; 3], t: &[f64; 3], p: &[f64; 3]) -> [f64; 2] {
    let c = transform(r, t, p);
    [fx * c[0] / c[2] + 320.0, fx * c[1] / c[2] + 240.0]
}

/// Gerçek iris çapıyla, kameraya `z` uzaklıktaki iris yarıçapı (piksel).
fn iris_radius_px(fx: f64, z: f64) -> f64 {
    fx * (IRIS_MM * 0.5e-3) / z
}

struct Scene {
    rotation: [[f64; 3]; 3],
    translation: [f64; 3],
    left: [f64; 3],
    right: [f64; 3],
}

fn scene() -> Scene {
    Scene {
        rotation: [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
        translation: [0.01, 0.02, 0.55],
        left: [0.031, 0.02, 0.01],
        right: [-0.033, 0.021, 0.012],
    }
}

fn input<'a>(s: &Scene, iris: &'a [IrisObservation], known: Option<f64>) -> ScaleInput<'a> {
    ScaleInput {
        intrinsics: (768.0, 768.0, 320.0, 240.0),
        rotation: s.rotation,
        translation: s.translation,
        left_eye_model: s.left,
        right_eye_model: s.right,
        iris,
        known_ipd_mm: known,
    }
}

fn pure_iris() -> ScalePriors {
    ScalePriors {
        combine_ipd_prior: false,
        ..ScalePriors::default()
    }
}

fn ipd_fit_mm(s: &Scene) -> f64 {
    (0..3)
        .map(|i| (s.left[i] - s.right[i]).powi(2))
        .sum::<f64>()
        .sqrt()
        * 1000.0
}

#[test]
fn apply_scale_keeps_projection() {
    let s = scene();
    let mut pts: Vec<[f64; 3]> = (0..50)
        .map(|i| {
            let a = i as f64;
            [
                0.05 * (a * 0.7).sin(),
                0.06 * (a * 1.3).cos(),
                0.04 * (a * 0.3).sin(),
            ]
        })
        .collect();
    let before: Vec<[f64; 2]> = pts
        .iter()
        .map(|p| project(768.0, &s.rotation, &s.translation, p))
        .collect();
    let mut t = s.translation;
    apply_scale(&mut pts, &mut t, 1.37);
    for (p, b) in pts.iter().zip(&before) {
        let a = project(768.0, &s.rotation, &t, p);
        assert!((a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    }
}

#[test]
fn iris_recovers_true_scale() {
    let s_true = 1.08;
    let truth = scene();
    // Fit sahnesi gerçek sahnenin 1/s_true ölçekli hâlidir.
    let mut fit = scene();
    let mut eyes = [fit.left, fit.right];
    let mut t = fit.translation;
    apply_scale(&mut eyes, &mut t, 1.0 / s_true);
    fit.left = eyes[0];
    fit.right = eyes[1];
    fit.translation = t;
    let z_true = transform(&truth.rotation, &truth.translation, &truth.left)[2];
    let obs = [IrisObservation {
        eye: Eye::Left,
        radius_px: iris_radius_px(768.0, z_true),
    }];
    let est = estimate_scale(&input(&fit, &obs, None), &pure_iris()).unwrap();
    assert!((est.scale - s_true).abs() < 1e-6, "s = {}", est.scale);
    assert_eq!(est.source, ScaleSource::Iris);
    assert!(est.estimated);
    assert!(est.sigma_rel > 0.0 && est.sigma_rel < 0.1);
}

#[test]
fn known_ipd_is_exact_and_not_estimated() {
    let s = scene();
    let obs = [IrisObservation {
        eye: Eye::Left,
        radius_px: 10.0,
    }];
    let est = estimate_scale(&input(&s, &obs, Some(61.0)), &ScalePriors::default()).unwrap();
    assert_eq!(est.source, ScaleSource::KnownIpd);
    assert!(!est.estimated);
    assert!((est.scale - 61.0 / ipd_fit_mm(&s)).abs() < 1e-12);
    assert!(est.sigma_rel <= 0.011);
}

#[test]
fn prior_only_is_estimated() {
    let s = scene();
    let est = estimate_scale(&input(&s, &[], None), &ScalePriors::default()).unwrap();
    assert_eq!(est.source, ScaleSource::IpdPrior);
    assert!(est.estimated);
    assert!((est.scale - 63.0 / ipd_fit_mm(&s)).abs() < 1e-12);
    assert!((est.sigma_rel - 3.5 / 63.0).abs() < 1e-12);
}

#[test]
fn iris_plus_ipd_prior_is_combined() {
    let s = scene();
    let obs = [IrisObservation {
        eye: Eye::Left,
        radius_px: 14.0,
    }];
    let iris = estimate_scale(&input(&s, &obs, None), &pure_iris()).unwrap();
    let ipd = estimate_scale(&input(&s, &[], None), &ScalePriors::default()).unwrap();
    let both = estimate_scale(&input(&s, &obs, None), &ScalePriors::default()).unwrap();
    assert_eq!(iris.source, ScaleSource::Iris);
    assert_eq!(both.source, ScaleSource::Combined);
    assert!(both.estimated);
    let (lo, hi) = (iris.scale.min(ipd.scale), iris.scale.max(ipd.scale));
    assert!(
        both.scale > lo && both.scale < hi,
        "{lo} {} {hi}",
        both.scale
    );
    assert!(both.sigma_rel < iris.sigma_rel && both.sigma_rel < ipd.sigma_rel);
}

#[test]
fn shared_iris_prior_is_not_shrunk() {
    let s = scene();
    let p = pure_iris();
    let prior_rel = p.iris_sigma_mm / p.iris_diameter_mm;
    let one = [IrisObservation {
        eye: Eye::Left,
        radius_px: 12.0,
    }];
    let two = [
        one[0],
        IrisObservation {
            eye: Eye::Right,
            radius_px: 12.5,
        },
    ];
    let e1 = estimate_scale(&input(&s, &one, None), &p).unwrap();
    let e2 = estimate_scale(&input(&s, &two, None), &p).unwrap();
    assert_eq!(e2.source, ScaleSource::Iris);
    assert!(e2.sigma_rel >= prior_rel);
    assert!(e2.sigma_rel <= e1.sigma_rel);
}

#[test]
fn invalid_inputs_error() {
    let s = scene();
    let p = ScalePriors::default();
    let obs = |r: f64| {
        [IrisObservation {
            eye: Eye::Left,
            radius_px: r,
        }]
    };
    for r in [0.0, -3.0, f64::NAN, f64::INFINITY] {
        assert!(estimate_scale(&input(&s, &obs(r), None), &p).is_err());
    }
    let mut same = scene();
    same.right = same.left;
    assert!(estimate_scale(&input(&same, &[], None), &p).is_err());
    let mut behind = scene();
    behind.translation[2] = -1.0;
    assert_eq!(
        estimate_scale(&input(&behind, &obs(10.0), None), &p),
        Err(FitError::PointsBehindCamera)
    );
    let mut nan = scene();
    nan.left[0] = f64::NAN;
    assert!(estimate_scale(&input(&nan, &[], None), &p).is_err());
    assert!(estimate_scale(&input(&s, &[], Some(-1.0)), &p).is_err());
    assert!(estimate_scale(&input(&s, &[], Some(f64::NAN)), &p).is_err());
}

#[test]
fn end_to_end_scaling_reduces_vertex_error() {
    let m = model();
    let case = make_case(
        &m,
        &SyntheticConfig {
            pixel_noise: 1.5,
            landmark_count: 12,
            ..SyntheticConfig::default()
        },
    );
    let cam = &case.camera;
    let fit = fit_landmarks(
        &m,
        &case.embedding,
        (cam.fx, cam.fy, cam.cx, cam.cy),
        &case.landmarks_2d,
        None,
        &LandmarkFitConfig {
            n_shape: 2,
            n_expr: 0,
            shape_reg: 1.0,
            ..LandmarkFitConfig::default()
        },
    )
    .unwrap();
    let out = m.evaluate(&fit.params).unwrap();
    let truth = m.evaluate(&case.truth).unwrap();
    // Gerçek iris yarıçapı gerçek geometriden.
    let obs: Vec<IrisObservation> = [(Eye::Left, 3), (Eye::Right, 4)]
        .iter()
        .map(|&(eye, j)| {
            let z = transform(&cam.rotation, &cam.translation, &truth.joints[j])[2];
            IrisObservation {
                eye,
                radius_px: iris_radius_px(cam.fx, z),
            }
        })
        .collect();
    let est = estimate_scale(
        &ScaleInput {
            intrinsics: (cam.fx, cam.fy, cam.cx, cam.cy),
            rotation: fit.rotation,
            translation: fit.translation,
            left_eye_model: out.joints[3],
            right_eye_model: out.joints[4],
            iris: &obs,
            known_ipd_mm: None,
        },
        &pure_iris(),
    )
    .unwrap();

    let error = |verts: &[[f64; 3]], t: &[f64; 3]| -> f64 {
        verts
            .iter()
            .zip(&case.true_vertices)
            .map(|(e, g)| {
                let a = transform(&fit.rotation, t, e);
                let b = transform(&cam.rotation, &cam.translation, g);
                (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
            })
            .sum::<f64>()
            / verts.len() as f64
    };
    let unscaled = error(&out.vertices, &fit.translation);
    let mut verts = out.vertices.clone();
    let mut t = fit.translation;
    apply_scale(&mut verts, &mut t, est.scale);
    let scaled = error(&verts, &t);
    println!(
        "s = {}, sigma_rel = {}, hata ölçeksiz = {unscaled:.6e} m, ölçekli = {scaled:.6e} m",
        est.scale, est.sigma_rel
    );
    assert!(scaled < unscaled, "{scaled} !< {unscaled}");
}
