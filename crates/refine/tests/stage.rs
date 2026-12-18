//! `VideoReconStage` testleri (küçük sentetik video, CPU plane-sweep).

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use naso_contracts::{
    Artifacts, CancelToken, ErrorCode, FrameRotation, Intrinsics, IntrinsicsSource,
    JOB_SCHEMA_VERSION, JobId, JobRequest, MediaInput, QualityMode, RECON_INPUT_SCHEMA_VERSION,
    ReconInput, Stage, StageContext, StageError, StageKind, VideoFrameRef,
};
use naso_mesh::registration::NicpConfig;
use naso_refine::recon::pose::{FrameFlag, FramePose};
use naso_refine::recon::select::SelectConfig;
use naso_refine::recon::stage::{Backend, VideoReconInputs, VideoReconOutput, VideoReconStage};
use naso_refine::recon::synth::{
    Degradations, SyntheticVideo, SyntheticVideoConfig, make_synthetic_video,
};
use naso_refine::recon::{ReconConfig, StereoConfig, VideoReconConfig};

fn video() -> &'static SyntheticVideo {
    static V: OnceLock<SyntheticVideo> = OnceLock::new();
    V.get_or_init(|| {
        make_synthetic_video(&SyntheticVideoConfig {
            n_frames: 12,
            width: 128,
            height: 96,
            yaw_start_deg: -50.0,
            yaw_end_deg: 50.0,
            quarter_turns_cw: 1,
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

fn inputs() -> VideoReconInputs {
    let v = video();
    let (fx, fy, cx, cy) = v.intrinsics_raw;
    let (w, h) = (v.frames[0].raw_width, v.frames[0].raw_height);
    let frames_rgb = v
        .frames
        .iter()
        .map(|f| {
            f.raw
                .iter()
                .flat_map(|&g| {
                    let b = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
                    [b, b, b]
                })
                .collect()
        })
        .collect();
    let poses = v
        .frames
        .iter()
        .map(|f| FramePose {
            camera: f.camera.clone(),
            landmark_rms_px: 0.0,
            expression: Vec::new(),
            flag: FrameFlag::Ok,
        })
        .collect();
    VideoReconInputs {
        input: ReconInput {
            schema_version: RECON_INPUT_SCHEMA_VERSION,
            video_file_id: "video-1".into(),
            width: w,
            height: h,
            rotation: FrameRotation::Cw90,
            intrinsics: Some(Intrinsics { fx, fy, cx, cy }),
            intrinsics_source: Some(IntrinsicsSource::Assumed),
            fps: 30.0,
            frames: v
                .frames
                .iter()
                .enumerate()
                .map(|(i, f)| VideoFrameRef {
                    index: i as u32,
                    timestamp_ms: f.timestamp_ms,
                    file_id: format!("kare-{i}"),
                })
                .collect(),
        },
        frames_rgb,
        poses,
        template_fit: v.prior.clone(),
        landmarks: Vec::new(),
    }
}

fn ctx_with(
    data: Option<VideoReconInputs>,
    cancel: CancelToken,
    progress: Arc<dyn Fn(f32) + Send + Sync>,
) -> StageContext {
    let mut artifacts = Artifacts::new();
    if let Some(d) = data {
        artifacts.insert(d).unwrap();
    }
    StageContext::new(
        JobId("job-1".into()),
        JobRequest {
            schema_version: JOB_SCHEMA_VERSION,
            quality: QualityMode::Fast,
            media: Vec::<MediaInput>::new(),
        },
        artifacts,
        cancel,
        progress,
    )
}

fn run(stage: &VideoReconStage, data: VideoReconInputs) -> Result<Artifacts, StageError> {
    stage.run(&ctx_with(Some(data), CancelToken::new(), Arc::new(|_| {})))
}

fn stage() -> VideoReconStage {
    VideoReconStage::new(small_cfg(), Backend::Cpu)
}

fn assert_clean(e: &StageError) {
    let m = &e.info.message;
    assert!(
        !m.contains('/') && !m.contains('\\') && !m.contains("video-1"),
        "{m}"
    );
    assert_eq!(e.info.stage, Some(StageKind::Refine));
}

#[test]
fn metadata() {
    let s = stage();
    assert_eq!(s.kind(), StageKind::Refine);
    assert_eq!(s.name(), "Video rekonstrüksiyonu");
    assert!(!s.needs_gpu());
}

#[test]
fn success_with_monotone_progress() {
    let t0 = Instant::now();
    let log = Arc::new(Mutex::new(Vec::<f32>::new()));
    let l2 = log.clone();
    let ctx = ctx_with(
        Some(inputs()),
        CancelToken::new(),
        Arc::new(move |p| l2.lock().unwrap().push(p)),
    );
    let out = stage().run(&ctx).unwrap();
    let o = out.require::<VideoReconOutput>().unwrap();
    assert_eq!(o.backend, "cpu");
    assert_eq!(
        o.report.result.registered.len(),
        video().prior.positions.len()
    );
    assert!(o.report.result.nicp_rms_m.is_finite());
    assert!(o.report.used_frames.len() >= 4);
    let p = log.lock().unwrap();
    assert!(p.windows(2).all(|w| w[0] <= w[1]), "{p:?}");
    assert_eq!(*p.first().unwrap(), 0.0);
    assert_eq!(*p.last().unwrap(), 1.0);
    assert!(p.len() > 8, "kare başı ilerleme beklenir");
    println!("success_with_monotone_progress: {:.1?}", t0.elapsed());
}

#[test]
fn missing_artifact() {
    let e = stage()
        .run(&ctx_with(None, CancelToken::new(), Arc::new(|_| {})))
        .err()
        .unwrap();
    assert_eq!(e.info.stage, Some(StageKind::Refine));
}

#[test]
fn invalid_recon_input() {
    let mut d = inputs();
    d.input.fps = 0.0;
    let e = run(&stage(), d).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
    assert!(!e.info.retryable);
    assert_eq!(e.info.file_id.as_deref(), Some("video-1"));
    assert_clean(&e);
}

#[test]
fn length_mismatch() {
    let mut d = inputs();
    d.poses.pop();
    let e = run(&stage(), d).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
    assert_clean(&e);

    let mut d = inputs();
    d.frames_rgb.pop();
    assert_eq!(
        run(&stage(), d).err().unwrap().info.code,
        ErrorCode::InvalidInput
    );

    let mut d = inputs();
    d.frames_rgb[3].pop();
    let e = run(&stage(), d).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
    assert_clean(&e);

    // Poz kamerası ham (döndürülmemiş) boyutta: dik görüntüyle uyuşmaz.
    let mut d = inputs();
    d.input.rotation = FrameRotation::None;
    let e = run(&stage(), d).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
}

#[test]
fn too_few_frames_has_helpful_message() {
    let mut cfg = small_cfg();
    cfg.select.min_frames = 50;
    cfg.select.max_frames = 60;
    let e = run(&VideoReconStage::new(cfg, Backend::Cpu), inputs())
        .err()
        .unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
    assert!(!e.info.retryable);
    assert!(
        e.info.message.contains("yeterli net kare"),
        "{}",
        e.info.message
    );
    assert_clean(&e);
}

#[test]
fn all_frames_flagged() {
    let mut d = inputs();
    for p in &mut d.poses {
        p.flag = FrameFlag::FitFailed;
    }
    let e = run(&stage(), d).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::InvalidInput);
    assert_clean(&e);
}

#[test]
fn pre_cancelled_returns_fast() {
    let t0 = Instant::now();
    let token = CancelToken::new();
    token.cancel();
    let e = stage()
        .run(&ctx_with(Some(inputs()), token, Arc::new(|_| {})))
        .err()
        .unwrap();
    assert_eq!(e.info.code, ErrorCode::Cancelled);
    assert!(t0.elapsed().as_secs_f32() < 5.0);
}

#[test]
fn cancel_during_reconstruction() {
    let token = CancelToken::new();
    let t2 = token.clone();
    // İlk kare başı ilerlemesinden sonra (hazırlık bittikten sonra) iptal et.
    let ctx = ctx_with(
        Some(inputs()),
        token,
        Arc::new(move |p| {
            if p > 0.2 {
                t2.cancel();
            }
        }),
    );
    let e = stage().run(&ctx).err().unwrap();
    assert_eq!(e.info.code, ErrorCode::Cancelled);
    assert_eq!(e.info.stage, Some(StageKind::Refine));
}

#[test]
fn debug_hides_pixels() {
    let s = format!("{:?}", inputs());
    assert!(s.contains("rgb_bayt_sayisi") && s.len() < 400, "{s}");
}
