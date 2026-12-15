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
        ..VideoReconConfig::default()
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

// ---------------------------------------------------------------- poz iyileştirme

fn angle_deg(a: &naso_render::Camera, b: &naso_render::Camera) -> f64 {
    let mut tr = 0.0;
    for r in 0..3 {
        for c in 0..3 {
            tr += a.rotation[r][c] * b.rotation[r][c];
        }
    }
    ((tr - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees()
}

fn center_dist_mm(a: &naso_render::Camera, b: &naso_render::Camera) -> f64 {
    let (ca, cb) = (a.camera_center(), b.camera_center());
    (0..3).map(|i| (ca[i] - cb[i]).powi(2)).sum::<f64>().sqrt() * 1e3
}

#[test]
fn refine_poses_recovers_rigid_offset() {
    use naso_refine::recon::{PoseRefineConfig, ReconFrame, refine_poses_to_fusion};
    use naso_render::{CpuRenderer, RenderOptions, Renderer};
    let v = video();
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    let cams: Vec<naso_render::Camera> = v.frames.iter().map(|f| f.camera.clone()).collect();
    let depths: Vec<Vec<f32>> = cams
        .iter()
        .map(|c| CpuRenderer.render(&v.truth, c, &opts).unwrap().depth)
        .collect();
    // 5. karenin kamerasını katı biçimde boz: ~0.3° dönüş + ~2 mm kayma.
    let k = 5;
    let bad = {
        let (s, c) = (0.3_f64.to_radians().sin(), 0.3_f64.to_radians().cos());
        let dr = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
        let r = &cams[k].rotation;
        let rn: [[f64; 3]; 3] = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|m| dr[i][m] * r[m][j]).sum())
        });
        let mut t = cams[k].translation;
        t[0] += 0.0015;
        t[1] -= 0.001;
        t[2] += 0.0012;
        naso_render::Camera {
            rotation: rn,
            translation: t,
            ..cams[k].clone()
        }
    };
    assert!(angle_deg(&bad, &cams[k]) > 0.25);
    let mut input = cams.clone();
    input[k] = bad;
    let frames: Vec<ReconFrame> = input
        .iter()
        .zip(&depths)
        .map(|(c, d)| ReconFrame {
            camera: c.clone(),
            depth: d,
            confidence: None,
        })
        .collect();
    let cfg = PoseRefineConfig {
        prior_strength: 0.0,
        anchor_mean: false,
        ..PoseRefineConfig::default()
    };
    println!(
        "baslangic: aci {:.4}, merkez {:.3} mm",
        angle_deg(&input[k], &cams[k]),
        center_dist_mm(&input[k], &cams[k])
    );
    let res = refine_poses_to_fusion(&v.truth, &frames, &cfg).unwrap();
    let ang = angle_deg(&res.cameras[k], &cams[k]);
    let dist = center_dist_mm(&res.cameras[k], &cams[k]);
    println!("geri kazanım: açı {ang:.4}°, merkez {dist:.3} mm");
    assert!(ang < 0.03, "dönüş hatası {ang}");
    assert!(dist < 0.3, "merkez hatası {dist} mm");
    // Bozulmayan kareler yerinde kalır.
    for i in (0..cams.len()).filter(|&i| i != k) {
        assert!(angle_deg(&res.cameras[i], &cams[i]) < 0.03);
        assert!(center_dist_mm(&res.cameras[i], &cams[i]) < 0.3);
    }
}

/// Küçük (128x96, 12 kare, CPU) videoda ablasyon gürültüsü (0.075°/0.58 mm) iyileştirmesiz
/// de zararsız kalır; kırılganlığı göstermek için eksen başına biraz büyük (derece, mm) gürültü.
const NOISE: (f64, f64) = (0.12, 0.9);

/// Küçük videoda poz gürültülü kameralarla (ablasyon varsayılanı: 0.075°/0.58 mm) ve gürültüsüz
/// pozlarla yüz hatalarını `(tüm, ön, burun)` rms (m) olarak ölçer.
fn run_arm(cfg: &VideoReconConfig, noise: Option<(f64, f64)>) -> ((f64, f64, f64), usize) {
    let v = video();
    let imgs = images();
    let cams: Vec<naso_render::Camera> = v.frames.iter().map(|f| f.camera.clone()).collect();
    let cams = match noise {
        Some((deg, mm)) => naso_refine::recon::perturb_cameras(&cams, 11, deg, mm),
        None => cams,
    };
    let poses: Vec<FramePose> = cams.iter().map(|c| pose(c, FrameFlag::Ok)).collect();
    let inputs: Vec<VideoFrameInput> = imgs
        .iter()
        .zip(&poses)
        .map(|(i, p)| VideoFrameInput { image: i, pose: p })
        .collect();
    let rep = reconstruct_video(&CpuPlaneSweep, &v.prior, &[], &inputs, cfg).unwrap();
    let mask = nose_mask(&v.prior, 0.025);
    let front: Vec<bool> = v.prior.positions.iter().map(|p| p[2] > 0.03).collect();
    let r = &rep.result.registered;
    (
        (
            surface_error(r, &v.truth, None).rms_m,
            surface_error(r, &v.truth, Some(&front)).rms_m,
            surface_error(r, &v.truth, Some(&mask)).rms_m,
        ),
        rep.pose_rounds_applied,
    )
}

#[test]
fn pose_refinement_rescues_noisy_poses() {
    let t0 = Instant::now();
    let v = video();
    let mask = nose_mask(&v.prior, 0.025);
    let front: Vec<bool> = v.prior.positions.iter().map(|p| p[2] > 0.03).collect();
    let prior_front = surface_error(&v.prior.positions, &v.truth, Some(&front)).rms_m;
    let prior_nose = surface_error(&v.prior.positions, &v.truth, Some(&mask)).rms_m;
    let prior_all = surface_error(&v.prior.positions, &v.truth, None).rms_m;

    let on = small_cfg();
    let mut off = small_cfg();
    off.pose_refine.enabled = false;
    let (e_on, applied) = run_arm(&on, Some(NOISE));
    let (e_off, _) = run_arm(&off, Some(NOISE));
    let (e_clean, _) = run_arm(&on, None);
    println!(
        "önyüz/burun/tüm (mm): prior {:.3}/{:.3}; gürültülü+iyileştirme {:.3}/{:.3}/{:.3}; gürültülü, iyileştirmesiz {:.3}/{:.3}/{:.3}; temiz {:.3}/{:.3}/{:.3}; tur {applied}; {:.1?}",
        prior_front * 1e3,
        prior_nose * 1e3,
        e_on.1 * 1e3,
        e_on.2 * 1e3,
        e_on.0 * 1e3,
        e_off.1 * 1e3,
        e_off.2 * 1e3,
        e_off.0 * 1e3,
        e_clean.1 * 1e3,
        e_clean.2 * 1e3,
        e_clean.0 * 1e3,
        t0.elapsed()
    );
    assert!(applied >= 1);
    assert!(e_on.1 < prior_front, "ön yüz öncülden iyi olmalı");
    assert!(e_on.2 < prior_nose, "burun öncülden iyi olmalı");
    // Kapalıyken füzyon parçalanır, görünürlük karışımı hattı öncüle indirger (sonuç = öncül);
    // açıkken video öncülün belirgin altına iner (ölçüm: ön 0.99 vs 1.09, burun 0.58 vs 0.99 mm).
    assert!(
        e_on.1 < 0.95 * e_off.1,
        "ön yüz: iyileştirme fark yaratmalı"
    );
    assert!(e_on.2 < 0.7 * e_off.2, "burun: iyileştirme fark yaratmalı");
    assert!(e_on.0 < prior_all, "tüm yüz öncülden iyi olmalı");
}

#[test]
fn visibility_blend_keeps_unseen_vertices_on_prior() {
    let v = video();
    let all_prior = surface_error(&v.prior.positions, &v.truth, None).rms_m;
    let on = small_cfg();
    let mut off = small_cfg();
    off.visibility.enabled = false;
    let (e_on, _) = run_arm(&on, None);
    let (e_off, _) = run_arm(&off, None);
    println!(
        "tüm yüz rms (mm): prior {:.3}, karışımlı {:.3}, karışımsız {:.3}",
        all_prior * 1e3,
        e_on.0 * 1e3,
        e_off.0 * 1e3
    );
    assert!(e_on.0 < all_prior, "karışımla tüm yüz öncülden iyi olmalı");
    assert!(e_on.0 < e_off.0, "karışım tüm yüz hatasını azaltmalı");
}
