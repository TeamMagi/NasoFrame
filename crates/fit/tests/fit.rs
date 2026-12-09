//! Landmark fit, PnP ve sentetik fikstür testleri.

use naso_facemodel::{FaceModel, FaceParams, rodrigues, synthetic::tiny_model};
use naso_fit::{
    FitError, FitState, LandmarkEmbedding, LandmarkFitConfig, LandmarkFitResult, LandmarkProblem,
    SyntheticCase, SyntheticConfig, fit_landmarks, make_case, pnp_init,
};

fn model() -> FaceModel {
    tiny_model(42)
}

fn intrinsics(case: &SyntheticCase) -> (f64, f64, f64, f64) {
    let c = &case.camera;
    (c.fx, c.fy, c.cx, c.cy)
}

fn matmul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            for k in 0..3 {
                out[i][j] += a[i][k] * b[k][j];
            }
        }
    }
    out
}

/// `R_a · R_bᵀ` dönüşünün açısı (derece).
fn rotation_error_deg(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    let mut bt = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            bt[i][j] = b[j][i];
        }
    }
    let m = matmul(a, &bt);
    let trace = m[0][0] + m[1][1] + m[2][2];
    ((trace - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees()
}

fn apply(r: &[[f64; 3]; 3], t: &[f64; 3], p: &[f64; 3]) -> [f64; 3] {
    let mut out = *t;
    for i in 0..3 {
        for j in 0..3 {
            out[i] += r[i][j] * p[j];
        }
    }
    out
}

/// Kamera uzayında ortalama köşe hatası (metre).
fn vertex_error(model: &FaceModel, case: &SyntheticCase, fit: &LandmarkFitResult) -> f64 {
    let estimated = model.evaluate(&fit.params).unwrap().vertices;
    let cam = &case.camera;
    let sum: f64 = estimated
        .iter()
        .zip(&case.true_vertices)
        .map(|(e, g)| {
            let a = apply(&fit.rotation, &fit.translation, e);
            let b = apply(&cam.rotation, &cam.translation, g);
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum();
    sum / estimated.len() as f64
}

fn run(model: &FaceModel, case: &SyntheticCase, cfg: &LandmarkFitConfig) -> LandmarkFitResult {
    fit_landmarks(
        model,
        &case.embedding,
        intrinsics(case),
        &case.landmarks_2d,
        None,
        cfg,
    )
    .unwrap()
}

#[test]
fn make_case_is_deterministic() {
    let m = model();
    let cfg = SyntheticConfig {
        pixel_noise: 1.0,
        yaw_deg: 20.0,
        ..SyntheticConfig::default()
    };
    let a = make_case(&m, &cfg);
    let b = make_case(&m, &cfg);
    assert_eq!(a.truth, b.truth);
    assert_eq!(a.embedding, b.embedding);
    assert_eq!(a.landmarks_2d, b.landmarks_2d);
    assert_eq!(a.visible, b.visible);
    assert_eq!(a.silhouette, b.silhouette);
    assert_eq!(a.true_vertices, b.true_vertices);
    let other = make_case(
        &m,
        &SyntheticConfig {
            seed: 2,
            ..cfg.clone()
        },
    );
    assert_ne!(a.truth, other.truth);
}

#[test]
fn make_case_noise_free_matches_projection() {
    let m = model();
    let case = make_case(&m, &SyntheticConfig::default());
    assert_eq!(case.landmarks_2d.len(), 68);
    assert_eq!(case.visible.len(), 68);
    assert_eq!(case.silhouette.len(), 640 * 480);
    assert!(case.silhouette.contains(&1));
    println!("görünür: {}", case.visible.iter().filter(|&&v| v).count());
    assert!(case.visible.iter().filter(|&&v| v).count() > 40);
    let positions = case.embedding.positions(&case.true_vertices);
    for (position, pixel) in positions.iter().zip(&case.landmarks_2d) {
        let (projected, depth) = case.camera.project(*position).unwrap();
        assert!(depth > 0.3 && depth < 0.7, "derinlik {depth}");
        assert_eq!(projected, *pixel);
    }
    case.camera.validate().unwrap();
}

#[test]
fn embedding_random_is_valid() {
    let m = model();
    let e = LandmarkEmbedding::random(&m, 30, 5);
    assert_eq!(e.len(), 30);
    assert_eq!(e, LandmarkEmbedding::random(&m, 30, 5));
    for b in &e.bary {
        assert!((b.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        assert!(b.iter().all(|&w| (0.0..=1.0).contains(&w)));
    }
    let own = LandmarkEmbedding::from_model(&m).unwrap();
    assert_eq!(own.len(), 3);
}

#[test]
fn jacobian_matches_central_differences() {
    let m = model();
    let case = make_case(
        &m,
        &SyntheticConfig {
            pixel_noise: 2.0,
            ..SyntheticConfig::default()
        },
    );
    let intr = intrinsics(&case);
    let problem = LandmarkProblem::new(&m, &case.embedding, 10, 5, 1e-3, 2e-3, None).unwrap();
    let weights: Vec<f64> = (0..68).map(|i| 0.5 + (i % 5) as f64 * 0.25).collect();
    let rot = rodrigues([0.1, -0.2, 0.05]);
    let base_rot = matmul(&rot, &case.camera.rotation);
    let state = FitState::new(
        base_rot,
        [0.01, -0.02, case.camera.translation[2] + 0.02],
        (0..10).map(|i| 0.3 * (i as f64 - 4.0) * 0.5).collect(),
        (0..5).map(|i| 0.2 - 0.1 * i as f64).collect(),
    );
    let (_, jac) = problem
        .residuals_and_jacobian(intr, &case.landmarks_2d, Some(&weights), &state)
        .unwrap();
    assert_eq!(jac.ncols(), 6 + 10 + 5);

    let eval = |s: &FitState| {
        problem
            .residuals(intr, &case.landmarks_2d, Some(&weights), s)
            .unwrap()
    };
    let h = 1e-6;
    for col in 0..jac.ncols() {
        let perturb = |sign: f64| {
            let mut s = state.clone();
            let d = sign * h;
            match col {
                0..=2 => {
                    let mut v = [0.0; 3];
                    v[col] = d;
                    s.rotation = matmul(&rodrigues(v), &state.rotation);
                }
                3..=5 => s.translation[col - 3] += d,
                6..=15 => s.beta[col - 6] += d,
                _ => s.psi[col - 16] += d,
            }
            eval(&s)
        };
        let plus = perturb(1.0);
        let minus = perturb(-1.0);
        let scale = jac.column(col).amax().max(1e-9);
        let mut worst = 0.0_f64;
        for row in 0..jac.nrows() {
            let numeric = (plus[row] - minus[row]) / (2.0 * h);
            worst = worst.max((numeric - jac[(row, col)]).abs());
        }
        assert!(
            worst / scale < 1e-6,
            "sütun {col}: göreli hata {}",
            worst / scale
        );
    }
}

#[test]
fn pnp_recovers_pose_with_true_shape() {
    let m = model();
    let case = make_case(&m, &SyntheticConfig::default());
    let points: Vec<[f64; 3]> = case.embedding.positions(&case.true_vertices);
    let (r, t) = pnp_init(&points, &case.landmarks_2d, intrinsics(&case)).unwrap();
    let rot_err = rotation_error_deg(&r, &case.camera.rotation);
    let trans_err = (0..3)
        .map(|i| (t[i] - case.camera.translation[i]).powi(2))
        .sum::<f64>()
        .sqrt();
    println!(
        "pnp: dönüş {rot_err:.3e} derece, öteleme {:.3e} mm",
        trans_err * 1e3
    );
    assert!(rot_err < 0.1);
    assert!(trans_err < 1e-4);

    let posed = make_case(
        &m,
        &SyntheticConfig {
            yaw_deg: 25.0,
            pitch_deg: -10.0,
            ..SyntheticConfig::default()
        },
    );
    let pts = posed.embedding.positions(&posed.true_vertices);
    let (r, t) = pnp_init(&pts, &posed.landmarks_2d, intrinsics(&posed)).unwrap();
    assert!(rotation_error_deg(&r, &posed.camera.rotation) < 0.1);
    assert!(t[2] > 0.0);
}

#[test]
fn noise_free_fit_recovers_everything() {
    let m = model();
    let case = make_case(&m, &SyntheticConfig::default());
    let fit = run(&m, &case, &LandmarkFitConfig::default());
    let rot = rotation_error_deg(&fit.rotation, &case.camera.rotation);
    let vert = vertex_error(&m, &case, &fit) * 1e3;
    println!(
        "gürültüsüz: rms {:.3e} px, dönüş {rot:.4} derece, köşe {vert:.4} mm, iter {}",
        fit.rms_px, fit.iterations
    );
    assert!(fit.rms_px < 1e-3, "rms {}", fit.rms_px);
    assert!(rot < 0.5);
    assert!(vert < 0.5);
    assert!(fit.params.pose.iter().all(|p| *p == [0.0; 3]));
}

#[test]
fn posed_fits_converge() {
    let m = model();
    for (yaw, pitch) in [(30.0, 0.0), (-30.0, 0.0), (0.0, 15.0), (0.0, -15.0)] {
        let case = make_case(
            &m,
            &SyntheticConfig {
                yaw_deg: yaw,
                pitch_deg: pitch,
                ..SyntheticConfig::default()
            },
        );
        let fit = run(&m, &case, &LandmarkFitConfig::default());
        let rot = rotation_error_deg(&fit.rotation, &case.camera.rotation);
        let vert = vertex_error(&m, &case, &fit) * 1e3;
        println!(
            "yaw {yaw} pitch {pitch}: rms {:.3e} px, dönüş {rot:.4} derece, köşe {vert:.4} mm, iter {}",
            fit.rms_px, fit.iterations
        );
        assert!(fit.converged);
        assert!(fit.rms_px < 1e-3, "rms {}", fit.rms_px);
    }
}

#[test]
fn one_pixel_noise() {
    let m = model();
    let mut rms = Vec::new();
    for seed in 1..=5 {
        let case = make_case(
            &m,
            &SyntheticConfig {
                seed,
                pixel_noise: 1.0,
                ..SyntheticConfig::default()
            },
        );
        let fit = run(&m, &case, &LandmarkFitConfig::default());
        let vert = vertex_error(&m, &case, &fit) * 1e3;
        println!(
            "gürültü 1 px seed {seed}: rms {:.3} px, köşe {vert:.3} mm",
            fit.rms_px
        );
        assert!(fit.rms_px > 0.5 && fit.rms_px < 1.5);
        assert!(vert < 3.0, "köşe hatası {vert} mm");
        rms.push(fit.rms_px);
    }
}

#[test]
fn huber_resists_outliers() {
    let m = model();
    let mut better = 0;
    for seed in 1..=4 {
        let mut case = make_case(
            &m,
            &SyntheticConfig {
                seed,
                pixel_noise: 0.3,
                ..SyntheticConfig::default()
            },
        );
        for (k, index) in [3usize, 17, 29, 41, 55].into_iter().enumerate() {
            let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
            case.landmarks_2d[index][0] += 30.0 * sign;
        }
        let plain = run(&m, &case, &LandmarkFitConfig::default());
        let robust = run(
            &m,
            &case,
            &LandmarkFitConfig {
                huber_px: Some(2.0),
                ..LandmarkFitConfig::default()
            },
        );
        let e_plain = vertex_error(&m, &case, &plain) * 1e3;
        let e_robust = vertex_error(&m, &case, &robust) * 1e3;
        println!("aykırı seed {seed}: huber'siz {e_plain:.3} mm, huber {e_robust:.3} mm");
        assert!(e_robust < 0.7 * e_plain, "{e_robust} vs {e_plain}");
        better += 1;
    }
    assert_eq!(better, 4);
}

#[test]
fn zero_weight_ignores_landmarks() {
    let m = model();
    let mut case = make_case(&m, &SyntheticConfig::default());
    let mut weights = vec![1.0; 68];
    for index in [0usize, 10, 20] {
        case.landmarks_2d[index][1] += 80.0;
        weights[index] = 0.0;
    }
    let fit = fit_landmarks(
        &m,
        &case.embedding,
        intrinsics(&case),
        &case.landmarks_2d,
        Some(&weights),
        &LandmarkFitConfig::default(),
    )
    .unwrap();
    assert!(fit.rms_px < 1e-3);
}

#[test]
fn fit_is_bit_deterministic() {
    let m = model();
    let case = make_case(
        &m,
        &SyntheticConfig {
            pixel_noise: 1.0,
            yaw_deg: 10.0,
            ..SyntheticConfig::default()
        },
    );
    let a = run(&m, &case, &LandmarkFitConfig::default());
    let b = run(&m, &case, &LandmarkFitConfig::default());
    assert_eq!(a, b);
}

#[test]
fn invalid_inputs_are_errors() {
    let m = model();
    let case = make_case(&m, &SyntheticConfig::default());
    let intr = intrinsics(&case);
    let cfg = LandmarkFitConfig::default();

    let short = &case.landmarks_2d[..60];
    assert!(matches!(
        fit_landmarks(&m, &case.embedding, intr, short, None, &cfg),
        Err(FitError::LengthMismatch { .. })
    ));
    let mut nan = case.landmarks_2d.clone();
    nan[4][0] = f64::NAN;
    assert!(matches!(
        fit_landmarks(&m, &case.embedding, intr, &nan, None, &cfg),
        Err(FitError::NonFinite { .. })
    ));
    let mut few = vec![0.0; 68];
    few[..5].iter_mut().for_each(|w| *w = 1.0);
    assert!(matches!(
        fit_landmarks(
            &m,
            &case.embedding,
            intr,
            &case.landmarks_2d,
            Some(&few),
            &cfg
        ),
        Err(FitError::NotEnoughPoints { .. })
    ));
    assert!(matches!(
        fit_landmarks(
            &m,
            &case.embedding,
            intr,
            &case.landmarks_2d,
            Some(&few[..10]),
            &cfg
        ),
        Err(FitError::LengthMismatch { .. })
    ));
    assert!(matches!(
        fit_landmarks(
            &m,
            &case.embedding,
            (0.0, 1.0, 0.0, 0.0),
            &case.landmarks_2d,
            None,
            &cfg
        ),
        Err(FitError::InvalidIntrinsics { .. })
    ));

    let pts: Vec<[f64; 3]> = case.embedding.positions(&case.true_vertices);
    assert!(matches!(
        pnp_init(&pts[..5], &case.landmarks_2d[..5], intr),
        Err(FitError::NotEnoughPoints { .. })
    ));
    assert!(matches!(
        pnp_init(&pts[..10], &case.landmarks_2d[..9], intr),
        Err(FitError::LengthMismatch { .. })
    ));
    let mut bad = pts.clone();
    bad[2][1] = f64::INFINITY;
    assert!(matches!(
        pnp_init(&bad, &case.landmarks_2d, intr),
        Err(FitError::NonFinite { .. })
    ));
    let _ = FaceParams::zeros(&m);
}
