//! Sentetik telefon videosu üretecinin testleri.

use naso_mesh::registration::NicpConfig;
use naso_refine::recon::synth::{
    Degradations, SyntheticVideoConfig, laplacian_variance, make_synthetic_video, shade_render,
};
use naso_refine::recon::{
    ReconConfig, StereoConfig, StereoFrame, reconstruct_from_images, rotate_gray, rotate_intrinsics,
};
use naso_render::{CpuRenderer, RenderOptions, Renderer};

fn clean() -> Degradations {
    Degradations {
        noise_sigma: 0.0,
        ..Degradations::default()
    }
}

fn small(n: usize, deg: Degradations) -> SyntheticVideoConfig {
    SyntheticVideoConfig {
        n_frames: n,
        width: 96,
        height: 72,
        degradations: deg,
        ..SyntheticVideoConfig::default()
    }
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

#[test]
fn deterministic() {
    let deg = Degradations {
        noise_sigma: 0.02,
        motion_blur_subframes: 3,
        specular_strength: 0.2,
        head_jitter_deg: 1.0,
        head_jitter_mm: 2.0,
        expression_amp_mm: 3.0,
        ..Degradations::default()
    };
    let cfg = small(3, deg);
    let (a, b) = (
        make_synthetic_video(&cfg).unwrap(),
        make_synthetic_video(&cfg).unwrap(),
    );
    assert_eq!(a.frames, b.frames);
    assert_eq!(a.prior.positions, b.prior.positions);
    assert_eq!(a.truth.positions, b.truth.positions);
    assert_eq!(a.intrinsics_raw, b.intrinsics_raw);
    let other = SyntheticVideoConfig {
        seed: 8,
        ..cfg.clone()
    };
    assert_ne!(
        make_synthetic_video(&cfg).unwrap().frames[1].raw,
        make_synthetic_video(&other).unwrap().frames[1].raw
    );
}

#[test]
fn clean_frame_matches_direct_render() {
    let v = make_synthetic_video(&small(4, clean())).unwrap();
    for f in &v.frames {
        let out = CpuRenderer
            .render(&v.truth, &f.camera, &RenderOptions::default())
            .unwrap();
        let direct = shade_render(&out, &f.camera, 0.0);
        let (up, w, h) = rotate_gray(&f.raw, f.raw_width, f.raw_height, v.quarter_turns_cw);
        assert_eq!((w, h), (96, 72));
        assert!(max_diff(&up, &direct) < 1e-5);
        assert_eq!(f.expression_amp_m, 0.0);
    }
}

#[test]
fn quarter_turns_roundtrip() {
    let base = make_synthetic_video(&small(3, Degradations::default())).unwrap();
    for q in 1..4u8 {
        let cfg = SyntheticVideoConfig {
            quarter_turns_cw: q,
            ..small(3, Degradations::default())
        };
        let v = make_synthetic_video(&cfg).unwrap();
        assert_eq!(v.quarter_turns_cw, q);
        for (f, b) in v.frames.iter().zip(&base.frames) {
            if q % 2 == 1 {
                assert_eq!((f.raw_width, f.raw_height), (72, 96));
            }
            let (up, w, h) = rotate_gray(&f.raw, f.raw_width, f.raw_height, q);
            assert_eq!((w, h), (96, 72));
            assert_eq!(up, b.raw);
        }
        let (fx, fy, cx, cy) = v.intrinsics_raw;
        let f0 = &v.frames[0];
        let (a, b, c, d, w, h) = rotate_intrinsics(fx, fy, cx, cy, f0.raw_width, f0.raw_height, q);
        let cam = &f0.camera;
        assert_eq!((w, h), (cam.width, cam.height));
        for (x, y) in [(a, cam.fx), (b, cam.fy), (c, cam.cx), (d, cam.cy)] {
            assert!((x - y).abs() < 1e-9);
        }
    }
}

#[test]
fn motion_blur_lowers_sharpness() {
    let sharp = make_synthetic_video(&small(6, clean())).unwrap();
    let blurred = make_synthetic_video(&small(
        6,
        Degradations {
            motion_blur_subframes: 5,
            exposure_fraction: 1.0,
            ..clean()
        },
    ))
    .unwrap();
    let (a, b) = (&sharp.frames[2], &blurred.frames[2]);
    let (va, vb) = (
        laplacian_variance(&a.raw, a.raw_width, a.raw_height),
        laplacian_variance(&b.raw, b.raw_width, b.raw_height),
    );
    println!("laplacian varyansı: net {va:.5}, bulanık {vb:.5}");
    assert!(va > 0.0 && vb < 0.8 * va, "{va} {vb}");
}

#[test]
fn head_jitter_is_bounded() {
    let n = 12;
    let still = make_synthetic_video(&small(n, clean())).unwrap();
    let (deg_j, mm_j) = (1.5, 3.0);
    let moving = make_synthetic_video(&small(
        n,
        Degradations {
            head_jitter_deg: deg_j,
            head_jitter_mm: mm_j,
            ..clean()
        },
    ))
    .unwrap();
    let mut any = false;
    for (a, b) in still.frames.iter().zip(&moving.frames) {
        // Göreli dönüş R_b R_a^T açısı.
        let (ra, rb) = (&a.camera.rotation, &b.camera.rotation);
        let mut tr = 0.0;
        for i in 0..3 {
            for j in 0..3 {
                tr += rb[i][j] * ra[i][j];
            }
        }
        let ang = ((tr - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(ang <= 2.0 * deg_j, "dönüş {ang}");
        let (ca, cb) = (a.camera.camera_center(), b.camera.camera_center());
        let dc: f64 = (0..3).map(|i| (ca[i] - cb[i]).powi(2)).sum::<f64>().sqrt();
        // Dönüş (merkez etrafında, yarıçap 0.45 m) + öteleme.
        let bound = 0.45 * (2.0 * deg_j).to_radians() + mm_j * 1e-3 * 3f64.sqrt() + 1e-9;
        assert!(dc <= bound, "merkez kayması {dc} > {bound}");
        any |= ang > 1e-6 || dc > 1e-6;
    }
    assert!(any, "kıpırdama oluşmadı");
}

#[test]
fn expression_changes_frames() {
    let v = make_synthetic_video(&small(
        6,
        Degradations {
            expression_amp_mm: 4.0,
            ..clean()
        },
    ))
    .unwrap();
    assert!(v.frames.iter().all(|f| f.expression_amp_m <= 4e-3 + 1e-12));
    assert!(v.frames.iter().any(|f| f.expression_amp_m > 1e-4));
    let c = make_synthetic_video(&small(6, clean())).unwrap();
    let k = v
        .frames
        .iter()
        .position(|f| f.expression_amp_m > 1e-3)
        .unwrap_or(0);
    assert!(max_diff(&v.frames[k].raw, &c.frames[k].raw) > 1e-3);
}

#[test]
fn end_to_end_smoke() {
    let t = std::time::Instant::now();
    let v = make_synthetic_video(&SyntheticVideoConfig {
        n_frames: 5,
        width: 80,
        height: 80,
        yaw_start_deg: -24.0,
        yaw_end_deg: 24.0,
        quarter_turns_cw: 1,
        degradations: Degradations {
            noise_sigma: 0.005,
            head_jitter_deg: 0.3,
            head_jitter_mm: 0.5,
            ..Degradations::default()
        },
        ..SyntheticVideoConfig::default()
    })
    .unwrap();
    let images: Vec<Vec<f32>> = v
        .frames
        .iter()
        .map(|f| rotate_gray(&f.raw, f.raw_width, f.raw_height, v.quarter_turns_cw).0)
        .collect();
    let frames: Vec<StereoFrame> = v
        .frames
        .iter()
        .zip(&images)
        .map(|(f, i)| StereoFrame {
            camera: f.camera.clone(),
            image: i,
        })
        .collect();
    let stereo = StereoConfig {
        step_m: 0.002,
        window: 5,
        neighbors: 2,
        ..StereoConfig::default()
    };
    let recon = ReconConfig {
        voxel_size: 0.004,
        truncation: 0.008,
        bbox_margin: 0.02,
        smooth_iters: 1,
        nicp: NicpConfig {
            stiffness: vec![20.0, 1.0],
            max_distance: Some(0.03),
            ..NicpConfig::default()
        },
    };
    let (res, maps) = reconstruct_from_images(&v.prior, &[], &frames, &stereo, &recon).unwrap();
    println!(
        "uçtan uca: nicp rms {:.3} mm, süre {:.2?}",
        res.nicp_rms_m * 1e3,
        t.elapsed()
    );
    assert_eq!(maps.len(), 5);
    assert!(res.nicp_rms_m.is_finite() && res.nicp_rms_m < 0.02);
    assert_eq!(res.registered.len(), v.prior.vertex_count());
}
