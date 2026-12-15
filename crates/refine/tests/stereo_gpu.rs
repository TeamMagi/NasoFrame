//! GPU plane-sweep stereo (wgpu) ile CPU arka ucunun paritesi. Adapter yoksa
//! testler eprintln yapıp atlanır.

#![cfg(feature = "gpu")]

use std::sync::OnceLock;
use std::time::Instant;

use naso_mesh::registration::NicpConfig;
use naso_refine::recon::synth::{Degradations, SyntheticVideoConfig, make_synthetic_video};
use naso_refine::recon::{
    CpuPlaneSweep, DepthEstimator, DepthMap, GpuPlaneSweep, ReconConfig, StereoConfig, StereoFrame,
    reconstruct_from_images_with,
};

fn gpu() -> Option<&'static GpuPlaneSweep> {
    static G: OnceLock<Option<GpuPlaneSweep>> = OnceLock::new();
    G.get_or_init(|| match GpuPlaneSweep::new() {
        Ok(g) => {
            eprintln!("GPU adapter: {}", g.adapter_name());
            Some(g)
        }
        Err(e) => {
            eprintln!("GPU yok, atlandı: {e}");
            None
        }
    })
    .as_ref()
}

fn video() -> naso_refine::recon::synth::SyntheticVideo {
    make_synthetic_video(&SyntheticVideoConfig {
        n_frames: 8,
        width: 96,
        height: 96,
        yaw_start_deg: -40.0,
        yaw_end_deg: 40.0,
        degradations: Degradations::default(),
        ..SyntheticVideoConfig::default()
    })
    .unwrap()
}

fn cfg() -> StereoConfig {
    StereoConfig {
        step_m: 0.001,
        window: 5,
        neighbors: 3,
        ..StereoConfig::default()
    }
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * q) as usize]
}

#[test]
fn gpu_matches_cpu() {
    let Some(g) = gpu() else { return };
    let v = video();
    let frames: Vec<StereoFrame> = v
        .frames
        .iter()
        .map(|f| StereoFrame {
            camera: f.camera.clone(),
            image: &f.raw,
        })
        .collect();
    let cfg = cfg();
    let r = 3;
    let t = Instant::now();
    let cpu = CpuPlaneSweep.estimate(&frames, r, &v.prior, &cfg).unwrap();
    let t_cpu = t.elapsed();
    let _warm = g.estimate(&frames, r, &v.prior, &cfg).unwrap();
    let t = Instant::now();
    let gpu_map = g.estimate(&frames, r, &v.prior, &cfg).unwrap();
    let t_gpu = t.elapsed();
    compare("kare 3", &cpu, &gpu_map, cfg.step_m);
    println!(
        "süre: CPU {t_cpu:.2?}, GPU {t_gpu:.2?} (debug={})",
        cfg!(debug_assertions)
    );
}

fn compare(label: &str, cpu: &DepthMap, gpu: &DepthMap, step: f64) {
    let n = cpu.depth.len();
    let (mut both, mut only_cpu, mut only_gpu, mut agree_mask) = (0usize, 0, 0, 0);
    let (mut dd, mut dc) = (Vec::new(), Vec::new());
    for i in 0..n {
        let (a, b) = (cpu.depth[i].is_finite(), gpu.depth[i].is_finite());
        match (a, b) {
            (true, true) => {
                both += 1;
                agree_mask += 1;
                dd.push((cpu.depth[i] - gpu.depth[i]).abs() as f64);
                dc.push((cpu.confidence[i] - gpu.confidence[i]).abs() as f64);
            }
            (true, false) => only_cpu += 1,
            (false, true) => only_gpu += 1,
            (false, false) => agree_mask += 1,
        }
    }
    dd.sort_by(|a, b| a.total_cmp(b));
    dc.sort_by(|a, b| a.total_cmp(b));
    let agree = agree_mask as f64 / n as f64;
    println!(
        "{label}: geçerli CPU {} / GPU {} (ortak {both}, yalnız CPU {only_cpu}, yalnız GPU {only_gpu}); \
         maske uyumu {:.3}%; |Δz| medyan {:.4} mm, p99 {:.4} mm, max {:.4} mm; |Δconf| medyan {:.2e}, p99 {:.2e}",
        both + only_cpu,
        both + only_gpu,
        agree * 100.0,
        pct(&dd, 0.5) * 1e3,
        pct(&dd, 0.99) * 1e3,
        dd.last().unwrap() * 1e3,
        pct(&dc, 0.5),
        pct(&dc, 0.99),
    );
    assert!(both > 200, "ortak geçerli piksel az: {both}");
    assert!(agree >= 0.98, "maske uyumu {agree}");
    assert!(pct(&dd, 0.5) < 5e-5, "medyan |Δz| {}", pct(&dd, 0.5));
    assert!(pct(&dd, 0.99) < step, "p99 |Δz| {}", pct(&dd, 0.99));
    assert!(pct(&dc, 0.5) < 1e-3, "medyan |Δconf| {}", pct(&dc, 0.5));
}

#[test]
fn gpu_end_to_end_close_to_cpu() {
    let Some(g) = gpu() else { return };
    let v = video();
    let frames: Vec<StereoFrame> = v
        .frames
        .iter()
        .map(|f| StereoFrame {
            camera: f.camera.clone(),
            image: &f.raw,
        })
        .collect();
    let cfg = cfg();
    let recon = ReconConfig {
        voxel_size: 0.002,
        truncation: 0.008,
        bbox_margin: 0.02,
        smooth_iters: 1,
        nicp: NicpConfig {
            stiffness: vec![50.0, 20.0, 5.0, 2.0, 0.8, 0.3, 0.1],
            max_distance: Some(0.03),
            ..NicpConfig::default()
        },
    };
    let t = Instant::now();
    let _ = naso_refine::recon::estimate_all(&CpuPlaneSweep, &frames, &v.prior, &cfg).unwrap();
    let e_cpu = t.elapsed();
    let t = Instant::now();
    let _ = naso_refine::recon::estimate_all(g, &frames, &v.prior, &cfg).unwrap();
    println!(
        "estimate_all (8 kare): CPU {e_cpu:.2?}, GPU {:.2?}",
        t.elapsed()
    );
    let t = Instant::now();
    let (rc, _) =
        reconstruct_from_images_with(&CpuPlaneSweep, &v.prior, &[], &frames, &cfg, &recon).unwrap();
    let t_cpu = t.elapsed();
    let t = Instant::now();
    let (rg, _) = reconstruct_from_images_with(g, &v.prior, &[], &frames, &cfg, &recon).unwrap();
    let t_gpu = t.elapsed();
    println!(
        "uçtan uca: nicp rms CPU {:.4} mm / GPU {:.4} mm; inlier {:.3} / {:.3}; süre CPU {t_cpu:.2?} GPU {t_gpu:.2?}",
        rc.nicp_rms_m * 1e3,
        rg.nicp_rms_m * 1e3,
        rc.nicp_inlier_ratio,
        rg.nicp_inlier_ratio
    );
    assert!(
        (rg.nicp_rms_m - rc.nicp_rms_m).abs() <= 0.10 * rc.nicp_rms_m,
        "rms farkı büyük"
    );
}
