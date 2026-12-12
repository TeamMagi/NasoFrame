//! Yoğun öncül kaybı (SER-10) testleri: UvAtlas, Jacobian'lar, mükemmel/gürültülü
//! haritalarla fit, hata yolları.

use nalgebra::DVector;
use naso_facemodel::topology::{SeamSplit, cylindrical_uv_split};
use naso_facemodel::{FaceModel, FaceParams, rodrigues, synthetic::tiny_model};
use naso_fit::{
    DenseConfig, DensePrior, FitError, MultiViewCase, MultiViewConfig, MultiViewProblem,
    MultiViewResult, MultiViewState, QualityPreset, SyntheticConfig, UvAtlas, ViewInput, ViewState,
    fit_multiview, make_dense_prior, make_multiview_case, perturb_dense_prior, refine_multiview,
};

fn model() -> FaceModel {
    tiny_model(42)
}

fn split_of(m: &FaceModel) -> SeamSplit {
    cylindrical_uv_split(&m.template_mesh())
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1_u64 << 53) as f64)
    }
}

// ---------------------------------------------------------------- UvAtlas

#[test]
fn atlas_locates_split_vertices_on_their_template_corners() {
    let m = model();
    let split = split_of(&m);
    let atlas = UvAtlas::new(&split).unwrap();
    let n = m.vertex_count();
    let uvs = split.mesh.uvs.as_ref().unwrap();
    assert!(split.mesh.positions.len() > n, "dikiş kopyası beklenir");
    let mut checked_copies = 0;
    for (i, uv) in uvs.iter().enumerate() {
        let (corners, bary) = atlas
            .locate(*uv)
            .unwrap_or_else(|| panic!("köşe {i} bulunamadı"));
        let source = split.source_vertex[i];
        let slot = corners
            .iter()
            .position(|&c| c == source)
            .unwrap_or_else(|| panic!("köşe {i}: kaynak {source} üçgende değil: {corners:?}"));
        assert!(
            (bary[slot] - 1.0).abs() < 1e-9,
            "köşe {i}: bary {bary:?} (slot {slot})"
        );
        assert!((bary.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        if i >= n {
            checked_copies += 1;
        }
    }
    println!("atlas: {} köşe, {checked_copies} dikiş kopyası", uvs.len());
    assert!(checked_copies > 0);
}

#[test]
fn atlas_barycentrics_are_exact_for_random_interior_points() {
    let m = model();
    let split = split_of(&m);
    let atlas = UvAtlas::new(&split).unwrap();
    let uvs = split.mesh.uvs.as_ref().unwrap();
    let mut rng = Rng(7);
    let mut worst = 0.0_f64;
    let mut count = 0;
    for _ in 0..4000 {
        let face = (rng.next() * split.mesh.faces.len() as f64) as usize;
        let (a, b) = (rng.next(), rng.next());
        let bary = [a.min(b), (a - b).abs(), 1.0 - a.max(b)];
        if bary.iter().any(|&w| w < 0.1) {
            continue;
        }
        let tri = split.mesh.faces[face].map(|i| uvs[i as usize]);
        let uv = [
            bary[0] * tri[0][0] + bary[1] * tri[1][0] + bary[2] * tri[2][0],
            bary[0] * tri[0][1] + bary[1] * tri[1][1] + bary[2] * tri[2][1],
        ];
        let (found, got) = atlas.locate_face(uv).expect("iç nokta bulunmalı");
        assert_eq!(found, face, "yüz {face}");
        let (corners, _) = atlas.locate(uv).unwrap();
        let expected = split.mesh.faces[face].map(|i| split.source_vertex[i as usize]);
        assert_eq!(corners, expected);
        assert_eq!(corners, m.faces()[face], "şablon yüzü");
        for k in 0..3 {
            worst = worst.max((got[k] - bary[k]).abs());
        }
        count += 1;
    }
    println!("atlas rastgele iç nokta: {count} nokta, en kötü bary hatası {worst:.2e}");
    assert!(count > 500);
    assert!(worst < 1e-9);
    // Dışarısı ve geçersiz girdiler.
    assert!(atlas.locate([f64::NAN, 0.5]).is_none());
    assert!(atlas.locate([-0.5, 0.5]).is_none());
    assert!(atlas.locate([0.5, 1.5]).is_none());
}

// ---------------------------------------------------------------- yardımcılar

struct Fixture {
    case: MultiViewCase,
    weights: Vec<Vec<f64>>,
    cfg: SyntheticConfig,
    uv: Vec<Vec<[f32; 2]>>,
    normal: Vec<Vec<[f32; 3]>>,
}

fn fixture(cfg: SyntheticConfig, yaws: &[f64]) -> Fixture {
    let m = model();
    let case = make_multiview_case(&m, &cfg, yaws);
    let split = split_of(&m);
    let weights = case
        .views
        .iter()
        .map(|v| v.visible.iter().map(|&b| f64::from(u8::from(b))).collect())
        .collect();
    let (uv, normal) = case
        .views
        .iter()
        .map(|view| make_dense_prior(&m, view, &split))
        .unzip();
    Fixture {
        case,
        weights,
        cfg,
        uv,
        normal,
    }
}

impl Fixture {
    fn inputs<'a>(&'a self, silhouette: bool, dense: bool, landmarks: bool) -> Vec<ViewInput<'a>> {
        self.case
            .views
            .iter()
            .enumerate()
            .map(|(k, view)| ViewInput {
                intrinsics: (
                    view.camera.fx,
                    view.camera.fy,
                    view.camera.cx,
                    view.camera.cy,
                ),
                width: self.cfg.width,
                height: self.cfg.height,
                landmarks_2d: &view.landmarks_2d,
                landmark_weights: landmarks.then(|| self.weights[k].as_slice()),
                silhouette: silhouette.then_some(view.silhouette.as_slice()),
                dense: dense.then(|| DensePrior {
                    width: self.cfg.width,
                    height: self.cfg.height,
                    uv: &self.uv[k],
                    normal: Some(&self.normal[k]),
                    confidence: None,
                }),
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

/// Kamera uzayında ortalama köşe hatası (mm).
fn view_error_mm(m: &FaceModel, fix: &Fixture, result: &MultiViewResult, view: usize) -> f64 {
    let v = &result.views[view];
    let mut params = FaceParams::zeros(m);
    params.shape[..result.shape.len()].copy_from_slice(&result.shape);
    params.expression[..v.expression.len()].copy_from_slice(&v.expression);
    let estimated = m.evaluate(&params).unwrap().vertices;
    let truth_view = &fix.case.views[view];
    let sum: f64 = estimated
        .iter()
        .zip(&truth_view.true_vertices)
        .map(|(e, g)| {
            let a = apply(&v.rotation, &v.translation, e);
            let b = apply(
                &truth_view.camera.rotation,
                &truth_view.camera.translation,
                g,
            );
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        })
        .sum();
    1000.0 * sum / estimated.len() as f64
}

fn mean_error_mm(m: &FaceModel, fix: &Fixture, result: &MultiViewResult) -> f64 {
    let n = result.views.len();
    (0..n)
        .map(|k| view_error_mm(m, fix, result, k))
        .sum::<f64>()
        / n as f64
}

fn to_state(result: &MultiViewResult) -> MultiViewState {
    MultiViewState {
        shape: result.shape.clone(),
        views: result
            .views
            .iter()
            .map(|v| ViewState {
                rotation: v.rotation,
                translation: v.translation,
                expression: v.expression.clone(),
            })
            .collect(),
    }
}

fn dense_cfg(uv_weight: f64, normal_weight: f64, stride: u32) -> DenseConfig {
    DenseConfig {
        uv_weight,
        normal_weight,
        stride,
        huber_px: None,
        min_confidence: 0.0,
    }
}

fn base_cfg(m: &FaceModel) -> MultiViewConfig {
    MultiViewConfig {
        shape_reg: 1e-8,
        expr_reg: 1e-8,
        silhouette_weight: 0.0,
        dense: None,
        outer_iters: 1,
        max_iters: 100,
        tol: 1e-12,
        ..MultiViewConfig::preset(QualityPreset::Balanced, m)
    }
}

// ---------------------------------------------------------------- Jacobian

fn check_jacobian(uv_weight: f64, normal_weight: f64, name: &str) {
    let m = model();
    let fix = fixture(
        SyntheticConfig {
            pixel_noise: 1.0,
            ..SyntheticConfig::default()
        },
        &[10.0, -25.0],
    );
    let inputs = fix.inputs(false, true, true);
    let cfg = MultiViewConfig {
        n_shape: 10,
        n_expr: 5,
        shape_reg: 1e-2,
        expr_reg: 2e-2,
        expr_consistency: Some(5e-2),
        silhouette_weight: 0.0,
        signed_silhouette: false,
        huber_px: None,
        outer_iters: 1,
        max_iters: 1,
        tol: 1e-10,
        dense: Some(dense_cfg(uv_weight, normal_weight, 12)),
    };
    let problem = MultiViewProblem::new(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    assert!(problem.dense_sample_count(0) > 50);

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
    let contours = vec![Vec::new(); 2];
    let (residuals, jac) = problem.residuals_and_jacobian(&state, &contours).unwrap();
    assert_eq!(jac.nrows(), residuals.len());
    let h = 1e-6;
    let mut worst_overall = 0.0_f64;
    for col in 0..jac.ncols() {
        let eval = |sign: f64| {
            let mut step = DVector::zeros(jac.ncols());
            step[col] = sign * h;
            let next = problem.apply_step(&state, &step);
            problem.residuals(&next, &contours).unwrap()
        };
        let (plus, minus) = (eval(1.0), eval(-1.0));
        let scale = jac.column(col).amax().max(1e-9);
        let mut worst = 0.0_f64;
        for row in 0..jac.nrows() {
            let numeric = (plus[row] - minus[row]) / (2.0 * h);
            worst = worst.max((numeric - jac[(row, col)]).abs());
        }
        worst_overall = worst_overall.max(worst / scale);
        assert!(
            worst / scale < 1e-5,
            "{name} sütun {col}: {}",
            worst / scale
        );
    }
    println!("{name} Jacobian en kötü göreli hata: {worst_overall:.3e}");
}

#[test]
fn uv_term_jacobian_matches_central_differences() {
    check_jacobian(0.7, 0.0, "uv");
}

#[test]
fn normal_term_jacobian_matches_central_differences() {
    check_jacobian(0.0, 30.0, "normal");
}

#[test]
fn combined_dense_jacobian_matches_central_differences() {
    check_jacobian(0.7, 30.0, "uv+normal");
}

// ---------------------------------------------------------------- fit

#[test]
fn perfect_maps_at_truth_have_tiny_dense_residuals() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0]);
    let inputs = fix.inputs(false, true, false);
    let cfg = MultiViewConfig {
        dense: Some(dense_cfg(1.0, 20.0, 4)),
        ..base_cfg(&m)
    };
    let result =
        refine_multiview(&m, &fix.case.embedding, &inputs, &cfg, fix.truth_state()).unwrap();
    let v = &result.views[0];
    println!(
        "gerçekte yoğun: uv rms {:.4} px, normal rms {:.3} derece, hata {:.4} mm",
        v.dense_uv_rms_px.unwrap(),
        v.dense_normal_rms_deg.unwrap(),
        view_error_mm(&m, &fix, &result, 0)
    );
    assert!(v.dense_uv_rms_px.unwrap() < 0.3);
}

/// Gerçek parametrelerde yoğun UV ve normal artıkları (mükemmel öncül) sıfıra
/// yakın olmalı: yanlış üçgen eşleşmesi (UV'nin çok katlı olduğu yerlerde) ve
/// normal tanımı farkı bu testle yakalanır.
#[test]
fn perfect_maps_have_near_zero_term_residuals_at_truth() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0, 40.0, -40.0]);
    let inputs = fix.inputs(false, true, false);
    let normal_weight = 20.0;
    let cfg = MultiViewConfig {
        dense: Some(dense_cfg(1.0, normal_weight, 3)),
        ..base_cfg(&m)
    };
    let problem = MultiViewProblem::new(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    let state = fix.truth_state();
    let contours = vec![Vec::new(); 3];
    let b = problem.residual_breakdown(&state, &contours).unwrap();
    assert!(b.dense_uv_rows > 100 && b.dense_normal_rows > 100);
    let uv_rms = (b.dense_uv_sq / b.dense_uv_rows as f64).sqrt();
    let normal_rms = (b.dense_normal_sq / b.dense_normal_rows as f64).sqrt() / normal_weight;
    println!("gerçekte uv rms {uv_rms:.4} px, normal rms {normal_rms:.4}");
    assert!(uv_rms < 0.05, "uv rms {uv_rms}");
    assert!(normal_rms < 0.05, "normal rms {normal_rms}");
}

#[test]
fn single_view_perfect_maps_beat_landmark_only_without_landmarks() {
    let m = model();
    let mut v1_sum = 0.0;
    let mut uv_sum = 0.0;
    let mut both_sum = 0.0;
    for seed in [1_u64, 2, 3] {
        let fix = fixture(
            SyntheticConfig {
                seed,
                pixel_noise: 1.0,
                ..SyntheticConfig::default()
            },
            &[0.0],
        );
        // v1: yalnız landmark.
        let init_cfg = MultiViewConfig {
            shape_reg: 1e-1,
            expr_reg: 1e-1,
            ..base_cfg(&m)
        };
        let v1 = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(false, false, true),
            &init_cfg,
        )
        .unwrap();
        let e_v1 = mean_error_mm(&m, &fix, &v1);

        // Landmark'sız yoğun fit, v1 sonucundan başlar.
        let no_landmarks = fix.inputs(false, true, false);
        let zero_weights = vec![0.0; fix.case.embedding.len()];
        let mut inputs = no_landmarks;
        inputs[0].landmark_weights = Some(&zero_weights);
        let run = |normal_weight: f64| {
            let cfg = MultiViewConfig {
                dense: Some(dense_cfg(1.0, normal_weight, 4)),
                ..base_cfg(&m)
            };
            let result =
                refine_multiview(&m, &fix.case.embedding, &inputs, &cfg, to_state(&v1)).unwrap();
            (mean_error_mm(&m, &fix, &result), result)
        };
        let (e_uv, r_uv) = run(0.0);
        let (e_both, r_both) = run(20.0);
        println!(
            "seed {seed}: v1 landmark {e_v1:.3} mm | yoğun uv {e_uv:.4} mm (uv rms {:.3} px) | uv+normal {e_both:.4} mm (normal rms {:.3} derece)",
            r_uv.views[0].dense_uv_rms_px.unwrap(),
            r_both.views[0].dense_normal_rms_deg.unwrap()
        );
        v1_sum += e_v1;
        uv_sum += e_uv;
        both_sum += e_both;
        assert!(e_uv < 0.3, "seed {seed}: uv {e_uv} mm");
        assert!(e_both < 0.3, "seed {seed}: uv+normal {e_both} mm");
        assert!(e_uv < 0.5 * e_v1, "seed {seed}");
    }
    println!(
        "ortalama: v1 {:.3} mm, yoğun uv {:.4} mm, uv+normal {:.4} mm",
        v1_sum / 3.0,
        uv_sum / 3.0,
        both_sum / 3.0
    );
}

#[test]
fn dense_beats_silhouette_only_with_sparse_noisy_landmarks() {
    let m = model();
    let mut sil_sum = 0.0;
    let mut dense_sum = 0.0;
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
        let sil = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(true, true, true),
            &MultiViewConfig {
                dense: None,
                ..base.clone()
            },
        )
        .unwrap();
        let dense = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(true, true, true),
            &MultiViewConfig {
                dense: Some(dense_cfg(1.0, 0.0, 8)),
                ..base
            },
        )
        .unwrap();
        let (e_sil, e_dense) = (
            mean_error_mm(&m, &fix, &sil),
            mean_error_mm(&m, &fix, &dense),
        );
        println!("seed {seed}: silüet-only {e_sil:.3} mm, silüet+dense {e_dense:.3} mm");
        sil_sum += e_sil;
        dense_sum += e_dense;
        assert!(e_dense < e_sil, "seed {seed}");
    }
    let n = seeds.len() as f64;
    println!(
        "ortalama: silüet-only {:.3} mm, silüet+dense {:.3} mm",
        sil_sum / n,
        dense_sum / n
    );
}

#[test]
fn uv_noise_and_outliers_with_huber_stay_stable() {
    let m = model();
    let mut fix = fixture(
        SyntheticConfig {
            landmark_count: 15,
            pixel_noise: 0.5,
            ..SyntheticConfig::default()
        },
        &[0.0, 40.0, -40.0],
    );
    let clean = fix.uv.clone();
    let clean_normal = fix.normal.clone();
    let landmark_only = fit_multiview(
        &m,
        &fix.case.embedding,
        &fix.inputs(false, false, true),
        &MultiViewConfig {
            shape_reg: 1e-1,
            expr_reg: 1e-1,
            ..base_cfg(&m)
        },
    )
    .unwrap();
    let e_landmark = mean_error_mm(&m, &fix, &landmark_only);

    let cfg = |huber: Option<f64>| MultiViewConfig {
        shape_reg: 1e-1,
        expr_reg: 1e-1,
        dense: Some(DenseConfig {
            huber_px: huber,
            ..dense_cfg(1.0, 0.0, 6)
        }),
        ..base_cfg(&m)
    };
    let run = |fix: &Fixture, huber: Option<f64>| {
        let result = fit_multiview(
            &m,
            &fix.case.embedding,
            &fix.inputs(false, true, true),
            &cfg(huber),
        )
        .unwrap();
        assert!(result.shape.iter().all(|v| v.is_finite()));
        mean_error_mm(&m, fix, &result)
    };
    let e_clean = run(&fix, None);

    // σ_uv = 0.002.
    for (k, (uv, normal)) in fix.uv.iter_mut().zip(fix.normal.iter_mut()).enumerate() {
        perturb_dense_prior(uv, normal, 0.002, 0.0, 0.0, 100 + k as u64);
    }
    let e_noise = run(&fix, Some(2.0));
    // %20 aykırı + gürültü.
    fix.uv = clean;
    fix.normal = clean_normal;
    for (k, (uv, normal)) in fix.uv.iter_mut().zip(fix.normal.iter_mut()).enumerate() {
        perturb_dense_prior(uv, normal, 0.002, 0.0, 0.2, 200 + k as u64);
    }
    let e_outlier_huber = run(&fix, Some(2.0));
    let e_outlier_plain = run(&fix, None);
    println!(
        "landmark-only {e_landmark:.3} mm | temiz dense {e_clean:.3} | σ=0.002+Huber {e_noise:.3} | %20 aykırı+Huber {e_outlier_huber:.3} | %20 aykırı Huber'siz {e_outlier_plain:.3}"
    );
    assert!(e_noise < 1.5 * e_landmark.max(1.0));
    assert!(e_outlier_huber < 1.5 * e_landmark.max(1.0));
    assert!(e_outlier_huber <= e_outlier_plain);
}

#[test]
fn normal_term_on_off_comparison() {
    let m = model();
    let mut off_sum = 0.0;
    let mut on_sum = 0.0;
    for seed in [1_u64, 2, 3] {
        let mut fix = fixture(
            SyntheticConfig {
                seed,
                landmark_count: 15,
                pixel_noise: 0.5,
                ..SyntheticConfig::default()
            },
            &[0.0, 40.0, -40.0],
        );
        for (k, (uv, normal)) in fix.uv.iter_mut().zip(fix.normal.iter_mut()).enumerate() {
            perturb_dense_prior(uv, normal, 0.001, 2.0, 0.0, 300 + k as u64);
        }
        let run = |normal_weight: f64| {
            let cfg = MultiViewConfig {
                shape_reg: 1e-1,
                expr_reg: 1e-1,
                dense: Some(DenseConfig {
                    huber_px: Some(2.0),
                    ..dense_cfg(1.0, normal_weight, 6)
                }),
                ..base_cfg(&m)
            };
            let result = fit_multiview(
                &m,
                &fix.case.embedding,
                &fix.inputs(false, true, true),
                &cfg,
            )
            .unwrap();
            (mean_error_mm(&m, &fix, &result), result)
        };
        let (off, _) = run(0.0);
        let (on, result_on) = run(20.0);
        println!(
            "seed {seed}: normal kapalı {off:.3} mm, açık {on:.3} mm (normal rms {:.2} derece)",
            result_on.views[0].dense_normal_rms_deg.unwrap()
        );
        off_sum += off;
        on_sum += on;
        // Tek seed'de fark ~0.01 mm (gürültü seviyesi); seed başına mutlak sınır.
        assert!(
            on < off + 0.02,
            "seed {seed}: açık {on} mm, kapalı {off} mm"
        );
    }
    println!(
        "ortalama: normal kapalı {:.3} mm, açık {:.3} mm",
        off_sum / 3.0,
        on_sum / 3.0
    );
    // "Kötüleştirmemeli" ölçütü ortalama üzerinden.
    assert!(
        on_sum < 1.05 * off_sum,
        "normal terimi ortalamada kötüleştirdi"
    );
}

// ---------------------------------------------------------------- determinizm / hata

#[test]
fn dense_fit_is_deterministic() {
    let m = model();
    let mut fix = fixture(
        SyntheticConfig {
            pixel_noise: 1.0,
            ..SyntheticConfig::default()
        },
        &[0.0, 30.0],
    );
    for (k, (uv, normal)) in fix.uv.iter_mut().zip(fix.normal.iter_mut()).enumerate() {
        perturb_dense_prior(uv, normal, 0.001, 1.0, 0.05, 9 + k as u64);
    }
    let high = MultiViewConfig::preset(QualityPreset::High, &m);
    let cfg = MultiViewConfig {
        outer_iters: 2,
        max_iters: 15,
        dense: Some(DenseConfig {
            stride: 12,
            ..high.dense.clone().unwrap()
        }),
        ..high
    };
    let inputs = fix.inputs(true, true, true);
    let a = fit_multiview(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    let b = fit_multiview(&m, &fix.case.embedding, &inputs, &cfg).unwrap();
    assert_eq!(a, b);
    assert!(a.views.iter().all(|v| v.dense_uv_rms_px.is_some()));
    assert!(a.views.iter().all(|v| v.dense_normal_rms_deg.is_some()));
}

#[test]
fn presets_enable_dense_as_specified() {
    let m = model();
    assert!(
        MultiViewConfig::preset(QualityPreset::Fast, &m)
            .dense
            .is_none()
    );
    let balanced = MultiViewConfig::preset(QualityPreset::Balanced, &m)
        .dense
        .unwrap();
    assert!(balanced.uv_weight > 0.0 && balanced.normal_weight == 0.0 && balanced.stride == 8);
    let high = MultiViewConfig::preset(QualityPreset::High, &m)
        .dense
        .unwrap();
    assert!(high.uv_weight > 0.0 && high.normal_weight > 0.0 && high.stride == 4);

    // Dense yok/kapalı: sonuçta yoğun metrikler None.
    let fix = fixture(SyntheticConfig::default(), &[0.0]);
    let fast = MultiViewConfig::preset(QualityPreset::Fast, &m);
    let result = fit_multiview(
        &m,
        &fix.case.embedding,
        &fix.inputs(false, true, true),
        &fast,
    )
    .unwrap();
    assert!(result.views[0].dense_uv_rms_px.is_none());
    assert!(result.views[0].dense_normal_rms_deg.is_none());
}

#[test]
fn invalid_dense_inputs_are_errors() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0]);
    let cfg = MultiViewConfig {
        dense: Some(dense_cfg(1.0, 1.0, 8)),
        ..base_cfg(&m)
    };
    let emb = &fix.case.embedding;

    // Harita uzunluğu uyuşmuyor.
    let short = vec![[0.5_f32, 0.5]; 10];
    let mut inputs = fix.inputs(false, true, true);
    inputs[0].dense = Some(DensePrior {
        uv: &short,
        ..inputs[0].dense.unwrap()
    });
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "yoğun uv haritası",
            ..
        })
    ));
    let short_normal = vec![[0.0_f32, 0.0, 1.0]; 10];
    let mut inputs = fix.inputs(false, true, true);
    inputs[0].dense = Some(DensePrior {
        normal: Some(&short_normal),
        ..inputs[0].dense.unwrap()
    });
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "yoğun normal haritası",
            ..
        })
    ));
    let short_conf = vec![1.0_f32; 10];
    let mut inputs = fix.inputs(false, true, true);
    inputs[0].dense = Some(DensePrior {
        confidence: Some(&short_conf),
        ..inputs[0].dense.unwrap()
    });
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::LengthMismatch {
            name: "yoğun güven haritası",
            ..
        })
    ));
    // Boyut (width/height) uyuşmuyor.
    let mut inputs = fix.inputs(false, true, true);
    inputs[0].dense = Some(DensePrior {
        width: 320,
        ..inputs[0].dense.unwrap()
    });
    assert!(matches!(
        fit_multiview(&m, emb, &inputs, &cfg),
        Err(FitError::Incompatible { .. })
    ));
    // Geçersiz yapılandırma.
    let inputs = fix.inputs(false, true, true);
    for bad in [
        DenseConfig {
            stride: 0,
            ..dense_cfg(1.0, 1.0, 8)
        },
        DenseConfig {
            uv_weight: -1.0,
            ..dense_cfg(1.0, 1.0, 8)
        },
        DenseConfig {
            huber_px: Some(0.0),
            ..dense_cfg(1.0, 1.0, 8)
        },
        DenseConfig {
            normal_weight: f64::NAN,
            ..dense_cfg(1.0, 1.0, 8)
        },
    ] {
        let bad_cfg = MultiViewConfig {
            dense: Some(bad),
            ..cfg.clone()
        };
        assert!(matches!(
            fit_multiview(&m, emb, &inputs, &bad_cfg),
            Err(FitError::InvalidConfig { .. })
        ));
    }
    // refine: başlangıç boyutu uyuşmuyor.
    let mut state = fix.truth_state();
    state.shape.pop();
    assert!(matches!(
        refine_multiview(&m, emb, &inputs, &cfg, state),
        Err(FitError::Incompatible { .. })
    ));
}

#[test]
fn confidence_and_invalid_pixels_are_filtered() {
    let m = model();
    let fix = fixture(SyntheticConfig::default(), &[0.0]);
    let cfg = MultiViewConfig {
        dense: Some(DenseConfig {
            min_confidence: 0.5,
            ..dense_cfg(1.0, 0.0, 4)
        }),
        ..base_cfg(&m)
    };
    let all = vec![1.0_f32; fix.uv[0].len()];
    let none = vec![0.2_f32; fix.uv[0].len()];
    let count = |confidence: &[f32]| {
        let mut inputs = fix.inputs(false, true, true);
        inputs[0].dense = Some(DensePrior {
            confidence: Some(confidence),
            ..inputs[0].dense.unwrap()
        });
        MultiViewProblem::new(&m, &fix.case.embedding, &inputs, &cfg)
            .unwrap()
            .dense_sample_count(0)
    };
    let (n_all, n_none) = (count(&all), count(&none));
    println!("örnek sayısı: güven 1.0 -> {n_all}, güven 0.2 -> {n_none}");
    assert!(n_all > 100);
    assert_eq!(n_none, 0);
}
