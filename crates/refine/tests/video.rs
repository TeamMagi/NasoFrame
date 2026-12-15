//! Video hattı ve ablasyon testleri (küçük sentetik video, CPU plane-sweep).

use std::sync::OnceLock;
use std::time::Instant;

use naso_mesh::TriMesh;
use naso_mesh::registration::NicpConfig;
use naso_refine::RefineError;
use naso_refine::recon::eval::{
    AblationArm, AblationConfig, ArmReport, bbox_ellipsoid, nose_mask, run_ablation, surface_error,
};
use naso_refine::recon::pose::{FrameFlag, FramePose};
use naso_refine::recon::select::SelectConfig;
use naso_refine::recon::synth::{
    Degradations, SyntheticVideo, SyntheticVideoConfig, make_synthetic_video,
};
use naso_refine::recon::{
    CpuPlaneSweep, ReconConfig, StereoConfig, VideoFrameInput, VideoReconConfig, reconstruct_video,
    rotate_gray,
};

fn video() -> &'static SyntheticVideo {
    static V: OnceLock<SyntheticVideo> = OnceLock::new();
    V.get_or_init(|| {
        make_synthetic_video(&SyntheticVideoConfig {
            n_frames: 12,
            width: 128,
            height: 96,
            yaw_start_deg: -50.0,
            yaw_end_deg: 50.0,
            degradations: Degradations {
                noise_sigma: 0.005,
                head_jitter_deg: 0.2,
                head_jitter_mm: 0.3,
                ..Degradations::default()
            },
            ..SyntheticVideoConfig::default()
        })
        .unwrap()
    })
}

fn images() -> Vec<Vec<f32>> {
    let v = video();
    v.frames
        .iter()
        .map(|f| rotate_gray(&f.raw, f.raw_width, f.raw_height, v.quarter_turns_cw).0)
        .collect()
}

fn small_cfg() -> VideoReconConfig {
    VideoReconConfig {
        select: SelectConfig {
            min_frames: 4,
            max_frames: 8,
            bin_deg: 2.0,
            min_separation_deg: 2.0,
            ..SelectConfig::default()
        },
        stereo: StereoConfig {
            step_m: 0.001,
            window: 5,
            neighbors: 2,
            ..StereoConfig::default()
        },
        recon: ReconConfig {
            voxel_size: 0.0025,
            truncation: 0.006,
            smooth_iters: 0,
            nicp: NicpConfig {
                stiffness: vec![20.0, 0.3],
                iters_per_stiffness: 3,
                cg_tol: 1e-6,
                max_distance: Some(0.03),
                ..NicpConfig::default()
            },
            ..ReconConfig::default()
        },
    }
}

fn pose(cam: &naso_render::Camera, flag: FrameFlag) -> FramePose {
    FramePose {
        camera: cam.clone(),
        landmark_rms_px: 0.0,
        expression: Vec::new(),
        flag,
    }
}

// ---------------------------------------------------------------- surface_error

fn tri() -> TriMesh {
    TriMesh::new(
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![[0, 1, 2]],
    )
    .unwrap()
}

#[test]
fn surface_error_zero_on_truth() {
    let t = tri();
    let e = surface_error(
        &[[0.2, 0.2, 0.0], [0.5, 0.0, 0.0], [0.0, 0.0, 0.0]],
        &t,
        None,
    );
    assert!(e.rms_m < 1e-12 && e.p95_m < 1e-12 && e.max_m < 1e-12);
}

#[test]
fn surface_error_known_offset() {
    let t = tri();
    let pts: Vec<[f64; 3]> = (0..20)
        .map(|i| [0.1 + 0.02 * i as f64, 0.1, 0.003])
        .collect();
    let e = surface_error(&pts, &t, None);
    assert!((e.rms_m - 0.003).abs() < 1e-12);
    assert!((e.p95_m - 0.003).abs() < 1e-12);
    assert!((e.max_m - 0.003).abs() < 1e-12);
}

#[test]
fn surface_error_mask_selects_vertices() {
    let t = tri();
    let pts = [[0.2, 0.2, 0.0], [0.2, 0.2, 0.01], [0.2, 0.2, 0.02]];
    let e = surface_error(&pts, &t, Some(&[false, true, false]));
    assert!((e.rms_m - 0.01).abs() < 1e-12);
    let none = surface_error(&pts, &t, Some(&[false, false, false]));
    assert!(none.rms_m.is_nan());
}

#[test]
fn ellipsoid_and_nose_mask() {
    let v = video();
    let e = bbox_ellipsoid(&v.prior, 32, 16).unwrap();
    let (lo, hi) = v.prior.bounding_box().unwrap();
    let (elo, ehi) = e.bounding_box().unwrap();
    for a in 0..3 {
        assert!((lo[a] - elo[a]).abs() < 2e-3 && (hi[a] - ehi[a]).abs() < 2e-3);
    }
    // Dışa bakan yönelim: hacim işareti pozitif.
    let vol: f64 = e
        .faces
        .iter()
        .map(|f| {
            let (a, b, c) = (
                e.positions[f[0] as usize],
                e.positions[f[1] as usize],
                e.positions[f[2] as usize],
            );
            a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum();
    assert!(vol > 0.0);
    let m = nose_mask(&v.prior, 0.025);
    let n = m.iter().filter(|x| **x).count();
    assert!(n > 0 && n < m.len() / 4, "burun köşe sayısı {n}");
}

// ---------------------------------------------------------------- reconstruct_video

#[test]
fn flagged_frames_are_never_used() {
    let t0 = Instant::now();
    let v = video();
    let imgs = images();
    let cfg = small_cfg();
    let good: Vec<FramePose> = v
        .frames
        .iter()
        .map(|f| pose(&f.camera, FrameFlag::Ok))
        .collect();

    // Temiz referans.
    let clean_in: Vec<VideoFrameInput> = imgs
        .iter()
        .zip(&good)
        .map(|(i, p)| VideoFrameInput { image: i, pose: p })
        .collect();
    let clean = reconstruct_video(&CpuPlaneSweep, &v.prior, &[], &clean_in, &cfg).unwrap();
    assert!(clean.excluded_flagged.is_empty());
    let e_clean = surface_error(&clean.result.registered, &v.truth, None);

    // Aynı kareler + bayraklı kopyalar: FitFailed (birim/sıfır yer tutucu kamera), HighResidual
    // (bozuk kamera). Görüntüler gerçek, pozlar yanlış.
    let w = v.frames[0].camera.width;
    let h = v.frames[0].camera.height;
    let placeholder = naso_render::Camera {
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        translation: [0.0; 3],
        ..v.frames[0].camera.clone()
    };
    assert_eq!((placeholder.width, placeholder.height), (w, h));
    let mut shifted = v.frames[7].camera.clone();
    shifted.translation[0] += 0.02;
    let mut bad_poses: Vec<FramePose> = Vec::new();
    for k in 0..4 {
        bad_poses.push(pose(&placeholder, FrameFlag::FitFailed));
        bad_poses.push(pose(&shifted, FrameFlag::HighResidual));
        let _ = k;
    }
    let mut all_poses: Vec<FramePose> = good.clone();
    all_poses.extend(bad_poses.iter().cloned());
    let mut all_imgs = imgs.clone();
    for k in 0..bad_poses.len() {
        all_imgs.push(imgs[(k * 3) % imgs.len()].clone());
    }
    let inputs: Vec<VideoFrameInput> = all_imgs
        .iter()
        .zip(&all_poses)
        .map(|(i, p)| VideoFrameInput { image: i, pose: p })
        .collect();
    let rep = reconstruct_video(&CpuPlaneSweep, &v.prior, &[], &inputs, &cfg).unwrap();
    assert_eq!(rep.excluded_flagged.len(), 8);
    assert!(rep.used_frames.iter().all(|&i| i < good.len()));
    assert_eq!(rep.used_frames, clean.used_frames);
    let e = surface_error(&rep.result.registered, &v.truth, None);
    assert!(
        (e.rms_m - e_clean.rms_m).abs() < 1e-9,
        "bayraklı kareler sonucu değiştirdi"
    );

    println!("flagged_frames_are_never_used: {:.1?}", t0.elapsed());
}

#[test]
fn all_frames_flagged_is_error() {
    let v = video();
    let imgs = images();
    let poses: Vec<FramePose> = v
        .frames
        .iter()
        .map(|f| pose(&f.camera, FrameFlag::FitFailed))
        .collect();
    let inputs: Vec<VideoFrameInput> = imgs
        .iter()
        .zip(&poses)
        .map(|(i, p)| VideoFrameInput { image: i, pose: p })
        .collect();
    let r = reconstruct_video(&CpuPlaneSweep, &v.prior, &[], &inputs, &small_cfg());
    assert!(matches!(r, Err(RefineError::NoViews)));
}

// ---------------------------------------------------------------- ablasyon

#[test]
fn ablation_video_beats_prior() {
    let t0 = Instant::now();
    let v = video();
    let cfg = AblationConfig {
        video: small_cfg(),
        no_prior_step_m: 0.002,
        no_prior_band_m: 0.03,
        pose_noise_arm: false,
        ..AblationConfig::default()
    };
    let rep = run_ablation(&CpuPlaneSweep, v, &cfg).unwrap();
    println!("test süresi {:.1?}", t0.elapsed());
    let arm = |a: AblationArm| -> &ArmReport { rep.arms.iter().find(|r| r.arm == a).unwrap() };
    for r in &rep.arms {
        println!(
            "{:<26} yüz {:.3}/{:.3}  ön {:.3}/{:.3}  burun {:.3}/{:.3} mm  kare {}  {:.1}s",
            r.arm.name(),
            r.all.rms_m * 1e3,
            r.all.p95_m * 1e3,
            r.front.rms_m * 1e3,
            r.front.p95_m * 1e3,
            r.nose.rms_m * 1e3,
            r.nose.p95_m * 1e3,
            r.frames_used,
            r.seconds
        );
        assert!(r.all.rms_m.is_finite() && r.nose.rms_m.is_finite() && r.front.rms_m.is_finite());
    }
    let p = arm(AblationArm::PriorOnly);
    let w = arm(AblationArm::VideoWithPrior);
    let n = arm(AblationArm::VideoNoPrior);
    assert_eq!(p.frames_used, 0);
    assert!(w.frames_used >= 4 && n.frames_used >= 4);
    // Video, öncülden daha iyi: burun ve görülen ön yüz. Tüm yüz ölçüsü ise görünmeyen
    // arka köşelerde (öncül gerçekle birebir) NICP kaymasıyla kirlenir; yalnız sonluluğu denetlenir.
    assert!(
        w.nose.rms_m < p.nose.rms_m,
        "burun: video öncülden iyi olmalı"
    );
    assert!(
        w.front.rms_m < p.front.rms_m,
        "ön yüz: video öncülden iyi olmalı"
    );
    assert!(
        w.all.p95_m < p.all.p95_m,
        "tüm yüz p95: video öncülden iyi olmalı"
    );
    // Öncülsüz kol: videonun katkısı. Ölçülen değere göre gevşek sınır: öncülden ~1.5 kat
    // fazlasını aşmamalı (aşağıdaki println ölçümü verir).
    assert!(
        n.nose.rms_m < 1.5 * p.nose.rms_m && n.front.rms_m < 1.5 * p.front.rms_m,
        "öncülsüz video öncülden çok kötü"
    );
}
