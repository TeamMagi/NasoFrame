//! Kare seçimi testleri (küçük sentetik video).

use naso_refine::RefineError;
use naso_refine::recon::select::{
    FrameCandidate, RejectReason, SelectConfig, Selection, select_frames,
};
use naso_refine::recon::synth::{
    SyntheticVideo, SyntheticVideoConfig, laplacian_variance, make_synthetic_video,
};

fn box_blur(img: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; img.len()];
    for y in 0..h {
        for x in 0..w {
            let (mut s, mut n) = (0.0f32, 0.0f32);
            for yy in y.saturating_sub(r)..(y + r + 1).min(h) {
                for xx in x.saturating_sub(r)..(x + r + 1).min(w) {
                    s += img[yy * w + xx];
                    n += 1.0;
                }
            }
            out[y * w + x] = s / n;
        }
    }
    out
}

fn video() -> SyntheticVideo {
    make_synthetic_video(&SyntheticVideoConfig {
        n_frames: 60,
        width: 64,
        height: 48,
        ..Default::default()
    })
    .unwrap()
}

/// `blurred` karelerine güçlü kutu bulanıklığı uygular; adayları ve pivotu döndürür.
fn candidates(
    v: &SyntheticVideo,
    blurred: &dyn Fn(usize) -> bool,
) -> (Vec<FrameCandidate>, [f64; 3]) {
    let cands = v
        .frames
        .iter()
        .enumerate()
        .map(|(k, f)| {
            let (w, h) = (f.raw_width as usize, f.raw_height as usize);
            let img = if blurred(k) {
                box_blur(&f.raw, w, h, 3)
            } else {
                f.raw.clone()
            };
            FrameCandidate {
                camera: f.camera.clone(),
                sharpness: laplacian_variance(&img, f.raw_width, f.raw_height),
            }
        })
        .collect();
    // Kameralar baş merkezine bakar: pivot = merkez + ileri · yarıçap (0.45 m).
    let c0 = &v.frames[0].camera;
    let (c, f) = (c0.camera_center(), c0.rotation[2]);
    (
        cands,
        [c[0] + 0.45 * f[0], c[1] + 0.45 * f[1], c[2] + 0.45 * f[2]],
    )
}

fn cfg(pivot: [f64; 3]) -> SelectConfig {
    SelectConfig {
        pivot,
        ..Default::default()
    }
}

fn is_blurry(s: &Selection, k: usize) -> bool {
    s.rejected.contains(&(k, RejectReason::Blurry))
}

#[test]
fn blurred_frames_are_rejected_sharp_are_kept() {
    let v = video();
    let blur = |k: usize| k % 7 == 3;
    let (c, pivot) = candidates(&v, &blur);
    let s = select_frames(&c, &cfg(pivot)).unwrap();
    for k in 0..60 {
        if blur(k) {
            assert!(is_blurry(&s, k), "kare {k} bulanık sayılmadı");
        } else {
            assert!(!is_blurry(&s, k), "keskin kare {k} elendi");
        }
    }
    assert!(s.selected.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn no_gaps_and_coverage_near_ends() {
    let v = video();
    let blur = |k: usize| k % 7 == 3;
    let (c, pivot) = candidates(&v, &blur);
    let conf = cfg(pivot);
    let s = select_frames(&c, &conf).unwrap();
    assert!(s.gaps.is_empty(), "boşluk: {:?}", s.gaps);
    assert!(
        s.coverage_deg.0 <= -60.0 + conf.bin_deg,
        "{:?}",
        s.coverage_deg
    );
    assert!(
        s.coverage_deg.1 >= 60.0 - conf.bin_deg,
        "{:?}",
        s.coverage_deg
    );
}

#[test]
fn blurred_run_is_reported_as_gap() {
    let v = video();
    let blur = |k: usize| (20..30).contains(&k);
    let (c, pivot) = candidates(&v, &blur);
    let conf = cfg(pivot);
    let s = select_frames(&c, &conf).unwrap();
    for k in 20..30 {
        assert!(is_blurry(&s, k), "kare {k}");
    }
    assert!(
        s.gaps
            .iter()
            .any(|&(a, b, deg)| a < 20 && b >= 30 && deg > conf.gap_warn_deg),
        "boşluk raporlanmadı: {:?}",
        s.gaps
    );
}

#[test]
fn over_budget_keeps_ends() {
    let v = video();
    let (c, pivot) = candidates(&v, &|_| false);
    let conf = SelectConfig {
        max_frames: 12,
        ..cfg(pivot)
    };
    let full = select_frames(&c, &cfg(pivot)).unwrap();
    let s = select_frames(&c, &conf).unwrap();
    assert_eq!(s.selected.len(), 12);
    assert!(s.rejected.iter().any(|r| r.1 == RejectReason::OverBudget));
    assert!(s.selected.contains(full.selected.first().unwrap()));
    assert!(s.selected.contains(full.selected.last().unwrap()));
    assert_eq!(s.coverage_deg, full.coverage_deg);
}

#[test]
fn too_few_frames_is_error() {
    let v = video();
    let (c, pivot) = candidates(&v, &|_| false);
    let conf = SelectConfig {
        min_frames: 100,
        max_frames: 200,
        ..cfg(pivot)
    };
    assert!(matches!(
        select_frames(&c, &conf),
        Err(RefineError::TooFewFrames { .. })
    ));
}

#[test]
fn deterministic() {
    let v = video();
    let (c, pivot) = candidates(&v, &|k| k % 7 == 3);
    let a = select_frames(&c, &cfg(pivot)).unwrap();
    let b = select_frames(&c, &cfg(pivot)).unwrap();
    assert_eq!(a.selected, b.selected);
    assert_eq!(a.rejected, b.rejected);
    assert_eq!(a.gaps, b.gaps);
    assert_eq!(a.coverage_deg, b.coverage_deg);
}
