//! Video ablasyonu: `cargo run -p naso-refine --release [--features gpu] --example video_ablation`.
//!
//! Gerçekçi bozulmalı sentetik video (40 kare, 160x120) üzerinde dört kolu karşılaştırır
//! ve Markdown tablo yazdırır. `NOPOSE=1` poz iyileştirmeyi, `NOVIS=1` görünürlük karışımını kapatır. `--features gpu` ile GPU plane-sweep kullanılır.

use naso_mesh::registration::NicpConfig;
use naso_refine::recon::eval::{AblationConfig, run_ablation};
use naso_refine::recon::synth::{Degradations, SyntheticVideoConfig, make_synthetic_video};
use naso_refine::recon::{
    CpuPlaneSweep, DepthEstimator, ReconConfig, StereoConfig, VideoReconConfig,
};

fn estimator() -> (Box<dyn DepthEstimator>, &'static str) {
    #[cfg(feature = "gpu")]
    {
        match naso_refine::recon::GpuPlaneSweep::new() {
            Ok(g) => return (Box::new(g), "GPU (wgpu)"),
            Err(e) => eprintln!("GPU açılamadı ({e}); CPU'ya düşülüyor"),
        }
    }
    (Box::new(CpuPlaneSweep), "CPU")
}

fn main() {
    if let Err(e) = run() {
        eprintln!("hata: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let video = make_synthetic_video(&SyntheticVideoConfig {
        n_frames: 40,
        width: 160,
        height: 120,
        degradations: Degradations {
            noise_sigma: 0.01,
            motion_blur_subframes: 3,
            specular_strength: 0.15,
            head_jitter_deg: 0.3,
            head_jitter_mm: 0.5,
            expression_amp_mm: 0.0,
            ..Degradations::default()
        },
        ..SyntheticVideoConfig::default()
    })?;
    let mut cfg = AblationConfig {
        video: VideoReconConfig {
            stereo: StereoConfig {
                step_m: 0.001,
                window: 5,
                neighbors: 2,
                ..StereoConfig::default()
            },
            recon: ReconConfig {
                voxel_size: 0.002,
                truncation: 0.006,
                smooth_iters: 0,
                nicp: NicpConfig {
                    stiffness: vec![20.0, 0.3],
                    max_distance: Some(0.03),
                    ..NicpConfig::default()
                },
                ..ReconConfig::default()
            },
            ..VideoReconConfig::default()
        },
        ..AblationConfig::default()
    };
    if std::env::var("NOPOSE").is_ok() {
        cfg.video.pose_refine.enabled = false;
    }
    if std::env::var("NOVIS").is_ok() {
        cfg.video.visibility.enabled = false;
    }
    let (est, name) = estimator();
    let rep = run_ablation(est.as_ref(), &video, &cfg)?;
    println!("Arka uç: {name}; {} kare giriş\n", video.frames.len());
    println!("Hatalar mm cinsinden.");
    println!(
        "| Kol | Yüz rms | Yüz p95 | Ön yüz rms | Ön yüz p95 | Burun rms | Burun p95 | Kare | Süre (s) |"
    );
    println!("|---|---|---|---|---|---|---|---|---|");
    for a in &rep.arms {
        println!(
            "| {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {} | {:.1} |",
            a.arm.name(),
            a.all.rms_m * 1e3,
            a.all.p95_m * 1e3,
            a.front.rms_m * 1e3,
            a.front.p95_m * 1e3,
            a.nose.rms_m * 1e3,
            a.nose.p95_m * 1e3,
            a.frames_used,
            a.seconds
        );
    }
    Ok(())
}
