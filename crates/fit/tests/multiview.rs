//! Çok görüntülü fit (SER-8) testleri: DT, silüet Jacobian'ı, ortak kimlik,
//! ön ayarlar ve hata yolları.

use nalgebra::DVector;
use naso_facemodel::{FaceModel, FaceParams, rodrigues, synthetic::tiny_model};
use naso_fit::{
    FitError, LandmarkFitConfig, MultiViewCase, MultiViewConfig, MultiViewProblem, MultiViewResult,
    MultiViewState, QualityPreset, SyntheticConfig, ViewInput, ViewState, distance_transform,
    fit_landmarks, fit_multiview, make_multiview_case, signed_distance_transform,
};

fn model() -> FaceModel {
    tiny_model(42)
}

// ---------------------------------------------------------------- DT

fn mask_from(rows: &[&str]) -> (Vec<u8>, u32, u32) {
    let h = rows.len();
    let w = rows[0].len();
    let mut mask = Vec::new();
    for row in rows {
        assert_eq!(row.len(), w);
        mask.extend(row.bytes().map(|b| u8::from(b == b'#')));
    }
    (mask, w as u32, h as u32)
}

fn at(dt: &[f32], w: u32, x: u32, y: u32) -> f64 {
    f64::from(dt[(y * w + x) as usize])
}

#[test]
fn dt_square_exact_values() {
    let (mask, w, h) = mask_from(&[
        ".......", ".......", "..###..", "..###..", "..###..", ".......", ".......",
    ]);
    let dt = distance_transform(&mask, w, h);
    let s5 = 5.0_f64.sqrt();
    // Sınır halkaları (iç ve dış) 0.
    assert_eq!(at(&dt, w, 2, 2), 0.0);
    assert_eq!(at(&dt, w, 3, 2), 0.0);
    assert_eq!(at(&dt, w, 1, 3), 0.0);
    assert_eq!(at(&dt, w, 3, 5), 0.0);
    // Merkez piksel, 4-komşusu sınır.
    assert_eq!(at(&dt, w, 3, 3), 1.0);
    assert_eq!(at(&dt, w, 1, 1), 1.0);
    assert_eq!(at(&dt, w, 0, 3), 1.0);
    assert_eq!(at(&dt, w, 6, 3), 1.0);
    assert!((at(&dt, w, 0, 0) - s5).abs() < 1e-6);
    assert!((at(&dt, w, 6, 6) - s5).abs() < 1e-6);
    assert!((at(&dt, w, 0, 6) - s5).abs() < 1e-6);
}

#[test]
fn dt_single_pixel_exact_values() {
    let (mask, w, h) = mask_from(&[
        ".......", ".......", ".......", "...#...", ".......", ".......", ".......",
    ]);
    let dt = distance_transform(&mask, w, h);
    assert_eq!(at(&dt, w, 3, 3), 0.0);
    assert_eq!(at(&dt, w, 2, 3), 0.0);
    assert_eq!(at(&dt, w, 3, 2), 0.0);
    assert_eq!(at(&dt, w, 1, 3), 1.0);
    assert_eq!(at(&dt, w, 2, 2), 1.0);
    assert!((at(&dt, w, 1, 1) - 5.0_f64.sqrt()).abs() < 1e-6);
    assert!((at(&dt, w, 0, 0) - 13.0_f64.sqrt()).abs() < 1e-6);
}

#[test]
fn dt_edge_cases() {
    // Boş ve dolu maske: sınır yok.
    let empty = distance_transform(&[0; 12], 4, 3);
    assert!(empty.iter().all(|v| v.is_infinite()));
    let full = distance_transform(&[1; 12], 4, 3);
    assert!(full.iter().all(|v| v.is_infinite()));
    assert!(distance_transform(&[], 0, 0).is_empty());
    // Tek satır.
    let (mask, w, h) = mask_from(&["..##."]);
    let dt = distance_transform(&mask, w, h);
    assert_eq!(dt, vec![1.0, 0.0, 0.0, 0.0, 0.0]);
    // Tek piksel görüntü.
    assert!(distance_transform(&[1], 1, 1)[0].is_infinite());
    // Görüntü kenarındaki maske: kenar sınır sayılmaz.
    let (mask, w, h) = mask_from(&["##...", "##...", "....."]);
    let dt = distance_transform(&mask, w, h);
    assert_eq!(at(&dt, w, 1, 0), 0.0);
    assert_eq!(at(&dt, w, 0, 0), 1.0);
}

#[test]
fn dt_matches_brute_force_on_random_masks() {
    let mut state = 0x1234_5678_9abc_def0_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32
    };
    for trial in 0..6 {
        let (w, h) = (23 + trial, 17 + 2 * trial);
        let density = [2, 3, 5, 8, 12, 20][trial as usize];
        let mask: Vec<u8> = (0..w * h)
            .map(|_| u8::from(next() % 100 < density * 5))
            .collect();
        let dt = distance_transform(&mask, w, h);

        let inside = |x: i64, y: i64| mask[(y * w as i64 + x) as usize];
        let mut boundary = Vec::new();
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                let v = inside(x, y);
                let differs = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (x + dx, y + dy);
                    nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64 && inside(nx, ny) != v
                });
                if differs {
                    boundary.push((x, y));
                }
            }
        }
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                let expected = boundary
                    .iter()
                    .map(|(bx, by)| (((x - bx).pow(2) + (y - by).pow(2)) as f64).sqrt())
                    .fold(f64::INFINITY, f64::min);
                let got = f64::from(dt[(y * w as i64 + x) as usize]);
                if expected.is_infinite() {
                    assert!(got.is_infinite());
                } else {
                    assert!(
                        (got - expected).abs() < 1e-4,
                        "({x},{y}) {got} vs {expected}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- SDT

#[test]
fn sdt_half_plane_is_exactly_signed_pixel_distance() {
    let (w, h, edge) = (40_u32, 9_u32, 17_u32);
    let mask: Vec<u8> = (0..h * w).map(|i| u8::from(i % w >= edge)).collect();
    let sdt = signed_distance_transform(&mask, w, h);
    for y in 0..h {
        for x in 0..w {
            let expected = f64::from(edge) - (f64::from(x) + 0.5);
            assert!(
                (at(&sdt, w, x, y) - expected).abs() < 1e-6,
                "({x},{y}) {} vs {expected}",
                at(&sdt, w, x, y)
            );
        }
    }
}

#[test]
fn sdt_square_signs_and_values() {
    let (mask, w, h) = mask_from(&[
        ".......", ".......", "..###..", "..###..", "..###..", ".......", ".......",
    ]);
    let sdt = signed_distance_transform(&mask, w, h);
    assert_eq!(at(&sdt, w, 2, 2), -0.5);
    assert_eq!(at(&sdt, w, 3, 3), -1.5);
    assert_eq!(at(&sdt, w, 1, 3), 0.5);
    assert_eq!(at(&sdt, w, 5, 3), 0.5);
    assert_eq!(at(&sdt, w, 0, 3), 1.5);
    assert!((at(&sdt, w, 1, 1) - (2.0_f64.sqrt() - 0.5)).abs() < 1e-6);
    assert!(mask.iter().zip(&sdt).all(|(&m, &v)| (m != 0) == (v < 0.0)));
}

#[test]
fn sdt_edge_cases() {
    assert!(
        signed_distance_transform(&[0; 12], 4, 3)
            .iter()
            .all(|v| v.is_infinite())
    );
    assert!(
        signed_distance_transform(&[1; 12], 4, 3)
            .iter()
            .all(|v| v.is_infinite())
    );
    assert!(signed_distance_transform(&[], 0, 0).is_empty());
}

#[test]
fn sdt_matches_brute_force_on_random_masks() {
    let mut state = 0x0bad_cafe_1234_5678_u64;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32
    };
    for trial in 0..6 {
        let (w, h) = (21 + trial, 15 + 2 * trial);
        let density = [10, 20, 30, 50, 60, 80][trial as usize];
        let mask: Vec<u8> = (0..w * h)
            .map(|_| u8::from(next() % 100 < density))
            .collect();
        let sdt = signed_distance_transform(&mask, w, h);
        let value = |x: i64, y: i64| mask[(y * w as i64 + x) as usize] != 0;
        for y in 0..h as i64 {
            for x in 0..w as i64 {
                let own = value(x, y);
                let mut best = f64::INFINITY;
                for yy in 0..h as i64 {
                    for xx in 0..w as i64 {
                        if value(xx, yy) != own {
                            best = best.min((((x - xx).pow(2) + (y - yy).pow(2)) as f64).sqrt());
                        }
                    }
                }
                let expected = if own { -(best - 0.5) } else { best - 0.5 };
                let got = f64::from(sdt[(y * w as i64 + x) as usize]);
                if expected.is_infinite() {
                    assert!(got.is_infinite());
                } else {
                    assert!(
                        (got - expected).abs() < 1e-4,
                        "({x},{y}) {got} vs {expected}"
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- yardımcılar

struct Fixture {
    case: MultiViewCase,
    weights: Vec<Vec<f64>>,
    cfg: SyntheticConfig,
}

fn fixture(cfg: SyntheticConfig, yaws: &[f64]) -> Fixture {
    let case = make_multiview_case(&model(), &cfg, yaws);
    let weights = case
        .views
        .iter()
        .map(|v| v.visible.iter().map(|&b| f64::from(u8::from(b))).collect())
        .collect();
    Fixture { case, weights, cfg }
}

impl Fixture {
    fn inputs(&self, silhouette: bool) -> Vec<ViewInput<'_>> {
        self.case
            .views
            .iter()
            .zip(&self.weights)
            .map(|(view, weights)| ViewInput {
                intrinsics: (
                    view.camera.fx,
                    view.camera.fy,
                    view.camera.cx,
                    view.camera.cy,
                ),
                width: self.cfg.width,
                height: self.cfg.height,
                landmarks_2d: &view.landmarks_2d,
                landmark_weights: Some(weights),
                silhouette: silhouette.then_some(view.silhouette.as_slice()),
                dense: None,
            })
            .collect()
    }

    fn truth_state(&self) -> MultiViewState {
        MultiViewState {
            shape: self.case.truth_shape.clone(),
            views: self
                .case
                .views
                .iter()
                .map(|v| ViewState {
                    rotation: v.camera.rotation,
                    translation: v.camera.translation,
                    expression: v.truth_expression.clone(),
                })
                .collect(),
        }
    }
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
fn camera_vertex_error(
    model: &FaceModel,
    shape: &[f64],
    expression: &[f64],
    rotation: &[[f64; 3]; 3],
    translation: &[f64; 3],
    fix: &Fixture,
    view: usize,
) -> f64 {
    let mut params = FaceParams::zeros(model);
    params.shape[..shape.len()].copy_from_slice(shape);
    params.expression[..expression.len()].copy_from_slice(expression);
    let estimated = model.evaluate(&params).unwrap().vertices;
    let truth_view = &fix.case.views[view];
    let sum: f64 = estimated
        .iter()
        .zip(&truth_view.true_vertices)
        .map(|(e, g)| {
            let a = apply(rotation, translation, e);
            let b = apply(
                &truth_view.camera.rotation,
                &truth_view.camera.translation,
                g,
            );
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum();
    sum / estimated.len() as f64
}

fn view_error(m: &FaceModel, fix: &Fixture, result: &MultiViewResult, view: usize) -> f64 {
    let v = &result.views[view];
    camera_vertex_error(
        m,
        &result.shape,
        &v.expression,
        &v.rotation,
        &v.translation,
        fix,
        view,
    )
}

fn mean_error_mm(m: &FaceModel, fix: &Fixture, result: &MultiViewResult) -> f64 {
    let n = result.views.len();
    1000.0 * (0..n).map(|k| view_error(m, fix, result, k)).sum::<f64>() / n as f64
}

fn tight(m: &FaceModel, silhouette_weight: f64) -> MultiViewConfig {
    MultiViewConfig {
        shape_reg: 1e-8,
        expr_reg: 1e-8,
        silhouette_weight,
        ..MultiViewConfig::preset(QualityPreset::Balanced, m)
    }
}

// ---------------------------------------------------------------- kontur / Jacobian

#[test]
fn contour_vertices_lie_on_silhouette_boundary() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 40.0, -40.0]);
    let inputs = fix.inputs(true);
    let cfg = tight(&m, 1.0);
    let problem = MultiViewProblem::new(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    let state = fix.truth_state();
    let contours = problem.select_contours(&state).unwrap();
    for (k, contour) in contours.iter().enumerate() {
        assert!(
            contour.len() >= 20,
            "görüntü {k}: {} kontur köşesi",
            contour.len()
        );
    }
    let (residuals, _) = problem.residuals_and_jacobian(&state, &contours).unwrap();
    // Gerçek durumda kontur köşeleri DT'nin sıfır bandında: artıklar küçük.
    // Satır sırası: görüntü başına [landmark 2L, kontur C_k].
    let mut values = Vec::new();
    let mut row = 0;
    for contour in &contours {
        row += 2 * 68;
        values.extend_from_slice(&residuals[row..row + contour.len()]);
        row += contour.len();
    }
    let silhouette_rows = values.len();
    let max = values.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
    let rms = (values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64).sqrt();
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    println!(
        "kontur: {silhouette_rows} köşe, DT rms {rms:.3} px, maks {max:.3} px, ortalama {mean:.3} px"
    );
    assert!(rms < 0.6 && max < 1.5, "rms {rms} maks {max}");
}

fn mask_x_ge(w: u32, h: u32, edge: u32) -> Vec<u8> {
    (0..h * w).map(|i| u8::from(i % w >= edge)).collect()
}

fn mask_y_ge(w: u32, h: u32, edge: u32) -> Vec<u8> {
    (0..h * w).map(|i| u8::from(i / w >= edge)).collect()
}

#[test]
fn jacobian_matches_central_differences_with_silhouette() {
    check_silhouette_jacobian(false);
}

#[test]
fn jacobian_matches_central_differences_with_signed_silhouette() {
    check_silhouette_jacobian(true);
}

fn check_silhouette_jacobian(signed: bool) {
    let m = model();
    let fix = fixture(
        SyntheticConfig {
            pixel_noise: 1.0,
            ..SyntheticConfig::default()
        },
        &[10.0, -25.0],
    );
    // Düz kenarlı maskelerde DT yüz bölgesinde doğrusaldır (merkezi fark gradyanı
    // tam), yani Jacobian sonlu farkla karşılaştırılabilir.
    let (w, h) = (fix.cfg.width, fix.cfg.height);
    let masks = [mask_x_ge(w, h, 560), mask_y_ge(w, h, 420)];
    let mut inputs = fix.inputs(true);
    for (input, mask) in inputs.iter_mut().zip(&masks) {
        input.silhouette = Some(mask);
    }
    let cfg = MultiViewConfig {
        n_shape: 10,
        n_expr: 5,
        shape_reg: 1e-2,
        expr_reg: 2e-2,
        expr_consistency: Some(5e-2),
        silhouette_weight: 0.8,
        signed_silhouette: signed,
        huber_px: None,
        outer_iters: 1,
        max_iters: 1,
        tol: 1e-10,
        dense: None,
    };
    let problem = MultiViewProblem::new(&m, &fix.case.embedding, &inputs, &cfg).unwrap();

    let mut state = fix.truth_state();
    for (i, value) in state.shape.iter_mut().enumerate() {
        *value = 0.6 * *value + 0.05 * i as f64;
    }
    for view in &mut state.views {
        view.rotation = matmul(&rodrigues([0.03, -0.02, 0.01]), &view.rotation);
        view.translation[0] += 0.004;
        view.translation[2] += 0.01;
        for (i, value) in view.expression.iter_mut().enumerate() {
            *value += 0.1 * (i as f64 - 2.0);
        }
    }
    let contours = problem.select_contours(&state).unwrap();
    assert!(contours.iter().all(|c| c.len() >= 20));
    let (residuals, jac) = problem.residuals_and_jacobian(&state, &contours).unwrap();
    assert_eq!(jac.ncols(), problem.parameter_count());
    assert_eq!(jac.ncols(), 10 + 2 * (6 + 5));
    assert_eq!(jac.nrows(), residuals.len());

    let h_step = 1e-6;
    let mut worst_overall = 0.0_f64;
    for col in 0..jac.ncols() {
        let eval = |sign: f64| {
            let mut step = DVector::zeros(jac.ncols());
            step[col] = sign * h_step;
            let next = problem.apply_step(&state, &step);
            problem.residuals(&next, &contours).unwrap()
        };
        let (plus, minus) = (eval(1.0), eval(-1.0));
        let scale = jac.column(col).amax().max(1e-9);
        let mut worst = 0.0_f64;
        for row in 0..jac.nrows() {
            let numeric = (plus[row] - minus[row]) / (2.0 * h_step);
            worst = worst.max((numeric - jac[(row, col)]).abs());
        }
        worst_overall = worst_overall.max(worst / scale);
        assert!(
            worst / scale < 1e-5,
            "sütun {col}: göreli hata {}",
            worst / scale
        );
    }
    println!("Jacobian en kötü göreli hata: {worst_overall:.3e}");
}

// ---------------------------------------------------------------- fit

#[test]
fn three_views_noise_free_recover_shared_identity() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 40.0, -40.0]);
    let inputs = fix.inputs(false);
    let result = fit_multiview(&m, &fix.case.embedding, &inputs, &tight(&m, 0.0)).unwrap();
    assert_eq!(result.views.len(), 3);
    for k in 0..3 {
        let err_mm = 1000.0 * view_error(&m, &fix, &result, k);
        println!(
            "gürültüsüz görüntü {k}: köşe hatası {err_mm:.5} mm, landmark rms {:.2e} px",
            result.views[k].landmark_rms_px
        );
        assert!(err_mm < 0.5, "görüntü {k}: {err_mm} mm");
        assert!(result.views[k].landmark_rms_px < 1e-3);
        assert!(result.views[k].silhouette_rms_px.is_none());
    }
    println!(
        "iterasyon {}, converged {}",
        result.iterations, result.converged
    );
}

#[test]
fn three_views_noise_free_with_silhouette_stay_accurate() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 40.0, -40.0]);
    let inputs = fix.inputs(true);
    let result = fit_multiview(&m, &fix.case.embedding, &inputs, &tight(&m, 1.0)).unwrap();
    for k in 0..3 {
        let err_mm = 1000.0 * view_error(&m, &fix, &result, k);
        println!(
            "silüetli gürültüsüz görüntü {k}: {err_mm:.4} mm, landmark rms {:.3} px, silüet rms {:?}",
            result.views[k].landmark_rms_px, result.views[k].silhouette_rms_px
        );
        assert!(err_mm < 0.5, "görüntü {k}: {err_mm} mm");
        assert!(result.views[k].silhouette_rms_px.unwrap() < 1.0);
    }
}

/// Ölçüm kaydı (2026-12-10): işaretli SDT'nin gürültüsüz durumda yanlılığı
/// kaldıracağı hipotezi DOĞRULANMADI. w=1'de işaretli 0.223/0.132/0.101 mm,
/// işaretsiz 0.056/0.062/0.143 mm. Olası neden: maske rasterizasyonu dışbükey
/// kontur uçlarını kırpıyor; işaretsiz DT'nin ±0.5 px ölü bandı bunu gizliyor.
/// Bu yüzden varsayılan `signed_silhouette = false`. Test iki modun da doğru
/// çözüme yakın kaldığını (< 0.5 mm) ve işaretsiz modun eski sonucu koruduğunu
/// doğrular.
#[test]
fn signed_vs_unsigned_silhouette_noise_free() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 40.0, -40.0]);
    let inputs = fix.inputs(true);
    let signed_cfg = MultiViewConfig {
        signed_silhouette: true,
        ..tight(&m, 1.0)
    };
    let signed = fit_multiview(&m, &fix.case.embedding, &inputs, &signed_cfg).unwrap();
    let unsigned_cfg = MultiViewConfig {
        signed_silhouette: false,
        ..tight(&m, 1.0)
    };
    let unsigned = fit_multiview(&m, &fix.case.embedding, &inputs, &unsigned_cfg).unwrap();
    for k in 0..3 {
        let s = 1000.0 * view_error(&m, &fix, &signed, k);
        let u = 1000.0 * view_error(&m, &fix, &unsigned, k);
        println!("görüntü {k}: işaretli {s:.4} mm, işaretsiz {u:.4} mm");
        assert!(s < 0.5, "görüntü {k}: işaretli {s} mm");
        assert!(
            u < 0.2,
            "görüntü {k}: işaretsiz {u} mm (eski sonuç ≤ 0.143)"
        );
    }
}

#[test]
fn three_views_beat_single_view_under_one_pixel_noise() {
    let m = model();
    let mut multi_sum = 0.0;
    let mut single_sum = 0.0;
    let seeds = [1_u64, 2, 3, 4];
    for &seed in &seeds {
        let fix = fixture(
            SyntheticConfig {
                seed,
                pixel_noise: 1.0,
                ..SyntheticConfig::default()
            },
            &[0.0, 40.0, -40.0],
        );
        let inputs = fix.inputs(false);
        let cfg = MultiViewConfig {
            shape_reg: 1.0,
            expr_reg: 1.0,
            silhouette_weight: 0.0,
            ..MultiViewConfig::preset(QualityPreset::Balanced, &m)
        };
        let result = fit_multiview(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
        let multi = 1000.0 * view_error(&m, &fix, &result, 0);

        let single = fit_landmarks(
            &m,
            &fix.case.embedding,
            inputs[0].intrinsics,
            inputs[0].landmarks_2d,
            inputs[0].landmark_weights,
            &LandmarkFitConfig {
                shape_reg: 1.0,
                expr_reg: 1.0,
                ..LandmarkFitConfig::default()
            },
        )
        .unwrap();
        let single_err = 1000.0
            * camera_vertex_error(
                &m,
                &single.params.shape,
                &single.params.expression,
                &single.rotation,
                &single.translation,
                &fix,
                0,
            );
        println!("seed {seed}: 3 görüntü {multi:.3} mm, tek önden görüntü {single_err:.3} mm");
        assert!(multi < 1.05 * single_err, "seed {seed}");
        multi_sum += multi;
        single_sum += single_err;
    }
    let n = seeds.len() as f64;
    println!(
        "ortalama: 3 görüntü {:.3} mm, tek görüntü {:.3} mm",
        multi_sum / n,
        single_sum / n
    );
    assert!(multi_sum < 0.9 * single_sum, "3 görüntü belirgin iyi değil");
}

#[test]
fn silhouette_term_reduces_error_with_sparse_landmarks() {
    let m = model();
    let mut on_sum = 0.0;
    let mut off_sum = 0.0;
    let mut legacy_sum = 0.0;
    let seeds = [1_u64, 2, 3];
    for &seed in &seeds {
        let fix = fixture(
            SyntheticConfig {
                seed,
                landmark_count: 15,
                pixel_noise: 0.5,
                ..SyntheticConfig::default()
            },
            &[0.0, 40.0, -40.0],
        );
        let base = MultiViewConfig {
            shape_reg: 1e-1,
            expr_reg: 1e-1,
            ..MultiViewConfig::preset(QualityPreset::Balanced, &m)
        };
        let off = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(true),
            &MultiViewConfig {
                silhouette_weight: 0.0,
                ..base.clone()
            },
        )
        .unwrap();
        let on = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(true),
            &MultiViewConfig {
                signed_silhouette: true,
                ..base.clone()
            },
        )
        .unwrap();
        // Varsayılan (işaretsiz) yol.
        let legacy = fit_multiview(&m, &fix.case.embedding, &fix.inputs(true), &base).unwrap();
        let (e_off, e_on) = (mean_error_mm(&m, &fix, &off), mean_error_mm(&m, &fix, &on));
        let e_legacy = mean_error_mm(&m, &fix, &legacy);
        println!(
            "seed {seed}: silüet kapalı {e_off:.3} mm, işaretli {e_on:.3} mm, işaretsiz {e_legacy:.3} mm"
        );
        legacy_sum += e_legacy;
        on_sum += e_on;
        off_sum += e_off;
    }
    let n = seeds.len() as f64;
    println!(
        "ortalama: kapalı {:.3} mm, açık {:.3} mm",
        off_sum / n,
        on_sum / n
    );
    println!("ortalama işaretsiz: {:.3} mm", legacy_sum / n);
    assert!(
        on_sum < 0.7 * off_sum,
        "işaretli silüet belirgin iyileştirmedi"
    );
    assert!(
        legacy_sum < 0.7 * off_sum,
        "işaretsiz silüet belirgin iyileştirmedi"
    );
    assert!(on_sum <= legacy_sum, "işaretli işaretsizden kötü");
}

// ---------------------------------------------------------------- ön ayarlar / hatalar

#[test]
fn presets_clamp_and_fast_ignores_silhouette() {
    let m = model();
    let fast = MultiViewConfig::preset(QualityPreset::Fast, &m);
    let balanced = MultiViewConfig::preset(QualityPreset::Balanced, &m);
    let high = MultiViewConfig::preset(QualityPreset::High, &m);
    for (cfg, shape_cap, expr_cap, outer) in [
        (&fast, 50, 10, 1),
        (&balanced, 100, 30, 3),
        (&high, 300, 100, 5),
    ] {
        assert_eq!(cfg.n_shape, shape_cap.min(m.shape_count()));
        assert_eq!(cfg.n_expr, expr_cap.min(m.expr_count()));
        assert!(cfg.n_shape <= m.shape_count() && cfg.n_expr <= m.expr_count());
        assert_eq!(cfg.outer_iters, outer);
    }
    assert_eq!(fast.silhouette_weight, 0.0);
    assert!(balanced.silhouette_weight > 0.0 && balanced.expr_consistency.is_none());
    assert!(high.silhouette_weight > 0.0 && high.expr_consistency.is_some());
    assert!(high.tol < balanced.tol && balanced.tol < fast.tol);

    let fix = fixture(
        SyntheticConfig {
            pixel_noise: 0.5,
            ..SyntheticConfig::default()
        },
        &[0.0, 30.0],
    );
    let with_mask = fix.inputs(true);
    let without = fix.inputs(false);
    let a = fit_multiview(&m, &fix.case.embedding, &with_mask, &fast).unwrap();
    let b = fit_multiview(&m, &fix.case.embedding, &without, &fast).unwrap();
    assert_eq!(a, b, "Fast silüeti kullanmamalı");
    assert!(a.views.iter().all(|v| v.silhouette_rms_px.is_none()));

    let c = fit_multiview(&m, &fix.case.embedding, &with_mask, &balanced).unwrap();
    assert!(c.views.iter().all(|v| v.silhouette_rms_px.is_some()));
    let d = fit_multiview(&m, &fix.case.embedding, &with_mask, &high).unwrap();
    assert!(d.views.iter().all(|v| v.silhouette_rms_px.is_some()));
    assert_ne!(a.shape, c.shape);
}

#[test]
fn fit_is_deterministic() {
    let m = model();
    let fix = fixture(
        SyntheticConfig {
            pixel_noise: 1.0,
            ..SyntheticConfig::default()
        },
        &[0.0, 30.0, -30.0],
    );
    let inputs = fix.inputs(true);
    let cfg = MultiViewConfig::preset(QualityPreset::High, &m);
    let a = fit_multiview(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    let b = fit_multiview(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    assert_eq!(a, b);

    let again = make_multiview_case(&m, &fix.cfg, &[0.0, 30.0, -30.0]);
    assert_eq!(again.truth_shape, fix.case.truth_shape);
    assert_eq!(again.views[1].landmarks_2d, fix.case.views[1].landmarks_2d);
    assert_eq!(again.views[2].silhouette, fix.case.views[2].silhouette);
}

#[test]
fn invalid_inputs_are_errors() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 30.0]);
    let cfg = MultiViewConfig::preset(QualityPreset::Balanced, &m);
    let emb = &fix.case.embedding;

    let empty: Vec<ViewInput> = Vec::new();
    assert!(matches!(
        fit_multiview(&m, emb, &empty, &cfg),
        Err(FitError::InvalidConfig { .. })
    ));

    let mut inputs = fix.inputs(true);
    let short_mask = vec![1_u8; 100];
    inputs[1].silhouette = Some(&short_mask);
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "silüet maskesi",
            ..
        })
    ));

    let mut inputs = fix.inputs(true);
    let few = &fix.case.views[0].landmarks_2d[..10];
    inputs[0].landmarks_2d = few;
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "hedef landmark",
            expected: 68,
            got: 10
        })
    ));

    let mut inputs = fix.inputs(false);
    let bad_weights = vec![1.0; 5];
    inputs[0].landmark_weights = Some(&bad_weights);
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "ağırlık",
            ..
        })
    ));

    let inputs = fix.inputs(false);
    let bad_cfg = MultiViewConfig {
        outer_iters: 0,
        ..cfg.clone()
    };
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &bad_cfg),
        Err(FitError::InvalidConfig { .. })
    ));
    let bad_cfg = MultiViewConfig {
        shape_reg: f64::NAN,
        ..cfg
    };
    assert!(fit_multiview(&m, emb, &inputs, &bad_cfg).is_err());
}
