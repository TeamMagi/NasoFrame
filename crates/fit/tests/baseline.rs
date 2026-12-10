//! Bazal fotoğraf hizalama (SER-14) testleri.

use naso_facemodel::{FaceModel, synthetic::tiny_model};
use naso_fit::{
    BaselineAlignment, BaselineConfig, BaselineDecision, SkipReason, SyntheticCase,
    SyntheticConfig, align_baseline, make_case, reprojection_jacobian,
};

const W: u32 = 640;
const H: u32 = 480;

fn model() -> FaceModel {
    tiny_model(42)
}

/// `fx_true` ile yeniden izdüşürülmüş landmark'lar; gürültü ve aykırı eklenir.
fn photo(case: &SyntheticCase, fx_true: f64, noise: f64, outlier_fraction: f64) -> Vec<[f64; 2]> {
    let mut state = 0x1234_5678_9ABC_DEF0_u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 11) as f64) / (1_u64 << 53) as f64
    };
    let positions = case.embedding.positions(&case.true_vertices);
    let mut camera = case.camera.clone();
    camera.fx = fx_true;
    camera.fy = fx_true;
    positions
        .iter()
        .map(|position| {
            let (pixel, _) = camera.project(*position).unwrap();
            let mut out = pixel;
            if next() < outlier_fraction {
                let angle = std::f64::consts::TAU * next();
                out[0] += 40.0 * angle.cos();
                out[1] += 40.0 * angle.sin();
            } else if noise > 0.0 {
                out[0] += noise * (next() + next() + next() - 1.5) * 2.0;
                out[1] += noise * (next() + next() + next() - 1.5) * 2.0;
            }
            out
        })
        .collect()
}

fn case(yaw: f64) -> SyntheticCase {
    make_case(
        &model(),
        &SyntheticConfig {
            seed: 7,
            yaw_deg: yaw,
            pitch_deg: 5.0,
            width: W,
            height: H,
            ..SyntheticConfig::default()
        },
    )
}

fn run(
    case: &SyntheticCase,
    pixels: &[[f64; 2]],
    visible: Option<&[bool]>,
    cfg: &BaselineConfig,
) -> BaselineDecision {
    align_baseline(
        &case.true_vertices,
        &case.embedding,
        pixels,
        visible,
        W,
        H,
        cfg,
    )
    .unwrap()
}

fn aligned(decision: BaselineDecision) -> BaselineAlignment {
    match decision {
        BaselineDecision::Aligned(alignment) => alignment,
        BaselineDecision::Skipped(reason) => panic!("atlandı: {reason:?}"),
    }
}

fn rotation_error_deg(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    let mut trace = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            trace += a[i][j] * b[i][j];
        }
    }
    ((trace - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees()
}

#[test]
fn noiseless_known_focal() {
    let case = case(15.0);
    let fx_true = 1.1 * f64::from(W);
    let pixels = photo(&case, fx_true, 0.0, 0.0);
    let alignment = aligned(run(
        &case,
        &pixels,
        Some(&case.visible),
        &BaselineConfig::default(),
    ));
    let fx_error = (alignment.intrinsics.0 / fx_true - 1.0).abs();
    let rot_error = rotation_error_deg(&alignment.rotation, &case.camera.rotation);
    println!(
        "noiseless: fx_err={fx_error:.2e} rot={rot_error:.3e} rms={:.2e}",
        alignment.rms_px
    );
    assert!(fx_error < 0.01, "fx hatası {fx_error}");
    assert!(rot_error < 0.5, "dönüş hatası {rot_error}");
    assert!(alignment.rms_px < 0.05, "rms {}", alignment.rms_px);
}

#[test]
fn noisy_with_outliers() {
    let case = case(15.0);
    let fx_true = 1.1 * f64::from(W);
    let pixels = photo(&case, fx_true, 1.0, 0.25);
    let alignment = aligned(run(&case, &pixels, None, &BaselineConfig::default()));
    let truth = photo(&case, fx_true, 0.0, 0.0);
    let mut correct = 0;
    for (index, flag) in alignment.inliers.iter().enumerate() {
        let shift = ((pixels[index][0] - truth[index][0]).powi(2)
            + (pixels[index][1] - truth[index][1]).powi(2))
        .sqrt();
        if *flag == (shift < 20.0) {
            correct += 1;
        }
    }
    let accuracy = correct as f64 / alignment.inliers.len() as f64;
    let fx_error = (alignment.intrinsics.0 / fx_true - 1.0).abs();
    println!(
        "noisy: acc={accuracy:.3} fx_err={fx_error:.3e} rms={:.3}",
        alignment.rms_px
    );
    assert!(accuracy >= 0.9, "doğruluk {accuracy}");
    assert!(fx_error < 0.05, "fx hatası {fx_error}");
}

#[test]
fn mostly_outliers_skipped() {
    let case = case(15.0);
    let pixels = photo(&case, 1.1 * f64::from(W), 0.0, 0.7);
    let decision = run(&case, &pixels, None, &BaselineConfig::default());
    assert!(
        matches!(
            decision,
            BaselineDecision::Skipped(SkipReason::LowInlierRatio { .. })
        ),
        "{decision:?}"
    );
}

#[test]
fn too_few_landmarks_skipped() {
    let case = make_case(
        &model(),
        &SyntheticConfig {
            seed: 7,
            landmark_count: 8,
            width: W,
            height: H,
            ..SyntheticConfig::default()
        },
    );
    let pixels = photo(&case, 1.1 * f64::from(W), 0.0, 0.0);
    let decision = run(&case, &pixels, None, &BaselineConfig::default());
    assert_eq!(
        decision,
        BaselineDecision::Skipped(SkipReason::TooFewLandmarks)
    );
}

#[test]
fn extreme_yaw_skipped() {
    let case = case(75.0);
    let pixels = photo(&case, 1.1 * f64::from(W), 0.0, 0.0);
    let decision = run(&case, &pixels, None, &BaselineConfig::default());
    assert!(
        matches!(
            decision,
            BaselineDecision::Skipped(SkipReason::ExtremePose { .. })
        ),
        "{decision:?}"
    );
}

#[test]
fn exif_single_candidate() {
    let case = case(15.0);
    let fx_true = 1.1 * f64::from(W);
    let pixels = photo(&case, fx_true, 0.0, 0.0);
    let cfg = BaselineConfig {
        // fx = f35/36·W → f35 = 1.1·36 mm.
        exif_focal_35mm: Some(1.1 * 36.0),
        ..BaselineConfig::default()
    };
    let alignment = aligned(run(&case, &pixels, Some(&case.visible), &cfg));
    assert!((alignment.intrinsics.0 / fx_true - 1.0).abs() < 0.01);
    assert!(!alignment.fx_ambiguous);
    assert!(rotation_error_deg(&alignment.rotation, &case.camera.rotation) < 0.5);
}

#[test]
fn skip_messages_are_turkish_and_nonempty() {
    let reasons = [
        SkipReason::TooFewLandmarks,
        SkipReason::LowInlierRatio { ratio: 0.3 },
        SkipReason::HighReprojection { rms_px: 9.0 },
        SkipReason::ExtremePose { yaw_deg: 75.0 },
        SkipReason::ImplausibleFocal { fx: 99999.0 },
        SkipReason::Degenerate,
    ];
    for reason in reasons {
        let message = reason.message_tr();
        assert!(!message.trim().is_empty());
        assert!(
            message.chars().any(|c| "çğıöşüÇĞİÖŞÜ".contains(c)) || message.contains("fotoğraf"),
            "{message}"
        );
    }
}

#[test]
fn deterministic_for_same_seed() {
    let case = case(15.0);
    let pixels = photo(&case, 1.1 * f64::from(W), 1.0, 0.25);
    let cfg = BaselineConfig::default();
    let a = run(&case, &pixels, None, &cfg);
    let b = run(&case, &pixels, None, &cfg);
    assert_eq!(a, b);
}

#[test]
fn focal_jacobian_matches_central_difference() {
    let case = case(20.0);
    let points = case.embedding.positions(&case.true_vertices);
    let fx = 1.1 * f64::from(W);
    let targets = photo(&case, 1.3 * f64::from(W), 2.0, 0.0);
    let (cx, cy) = (0.5 * f64::from(W), 0.5 * f64::from(H));
    let (rotation, translation) = (case.camera.rotation, case.camera.translation);
    let (_, jacobian) =
        reprojection_jacobian(&points, &targets, fx, cx, cy, &rotation, &translation).unwrap();
    let step = 1e-3;
    let residuals = |value: f64| {
        reprojection_jacobian(&points, &targets, value, cx, cy, &rotation, &translation)
            .unwrap()
            .0
    };
    let (plus, minus) = (residuals(fx + step), residuals(fx - step));
    let mut numerator = 0.0;
    let mut denominator = 0.0;
    for row in 0..plus.len() {
        let numeric = (plus[row] - minus[row]) / (2.0 * step);
        numerator += (numeric - jacobian[row][6]).powi(2);
        denominator += numeric * numeric;
    }
    let relative = (numerator / denominator).sqrt();
    println!("jacobian fx rel err {relative:.2e}");
    assert!(relative < 1e-6, "göreli hata {relative}");

    // Öteleme sütunları da merkezi farkla.
    for axis in 0..3 {
        let shifted = |sign: f64| {
            let mut t = translation;
            t[axis] += sign * 1e-6;
            reprojection_jacobian(&points, &targets, fx, cx, cy, &rotation, &t)
                .unwrap()
                .0
        };
        let (plus, minus) = (shifted(1.0), shifted(-1.0));
        let (mut num, mut den) = (0.0, 0.0);
        for row in 0..plus.len() {
            let numeric = (plus[row] - minus[row]) / 2e-6;
            num += (numeric - jacobian[row][3 + axis]).powi(2);
            den += numeric * numeric;
        }
        assert!((num / den).sqrt() < 1e-6, "öteleme {axis}");
    }
}
