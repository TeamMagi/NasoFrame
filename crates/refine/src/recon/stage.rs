//! Video rekonstrüksiyonunu iş hattına takan [`Stage`] ([`VideoReconStage`]).
//!
//! Girdi: önceki aşamaların ürettiği [`VideoReconInputs`] (ham RGB kareler, DİK çerçevede
//! kare pozları, oturtulmuş şablon). Çıktı: [`VideoReconOutput`]. Hata mesajları sabit,
//! Türkçe ve hasta verisi içermez; teknik ayrıntı yalnız `detail` alanındadır.

use naso_contracts::{
    Artifacts, ErrorCode, ErrorInfo, FrameRotation, ReconInput, Stage, StageContext, StageError,
    StageKind,
};
use naso_mesh::TriMesh;
use naso_mesh::registration::NicpLandmark;

use crate::error::RefineError;
use crate::recon::input::{rgb8_to_gray, rotate_gray};
use crate::recon::pose::FramePose;
use crate::recon::stereo::{CpuPlaneSweep, DepthEstimator};
use crate::recon::video::{
    VideoFrameInput, VideoReconConfig, VideoReconReport, reconstruct_video_with_progress,
};

/// Video rekonstrüksiyon aşamasının girdi çıktısı (önceki aşamalar üretir).
#[derive(Clone)]
pub struct VideoReconInputs {
    /// Video girdi sözleşmesi (kare listesi, döndürme, boyutlar).
    pub input: ReconInput,
    /// Ham (döndürülmemiş) RGB8 kareler; `input.frames` sırasıyla,
    /// her biri `width·height·3` bayt.
    pub frames_rgb: Vec<Vec<u8>>,
    /// Kare pozları: DİK (döndürülmüş) çerçevede, kare sırasıyla.
    pub poses: Vec<FramePose>,
    /// Oturtulmuş şablon (derinlik öncülü, TSDF kutusu ve NICP şablonu).
    pub template_fit: TriMesh,
    /// NICP landmark'ları.
    pub landmarks: Vec<NicpLandmark>,
}

impl std::fmt::Debug for VideoReconInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoReconInputs")
            .field("kare_sayisi", &self.frames_rgb.len())
            .field(
                "rgb_bayt_sayisi",
                &self.frames_rgb.iter().map(Vec::len).sum::<usize>(),
            )
            .field("poz_sayisi", &self.poses.len())
            .field("sablon_kose_sayisi", &self.template_fit.positions.len())
            .field("landmark_sayisi", &self.landmarks.len())
            .finish()
    }
}

/// Video rekonstrüksiyon aşamasının çıktısı.
#[derive(Debug, Clone)]
pub struct VideoReconOutput {
    /// Rekonstrüksiyon raporu (kayıtlı köşeler şablon köşe sırasındadır).
    pub report: VideoReconReport,
    /// Kullanılan derinlik arka ucu: `"cpu"` veya `"gpu"`.
    pub backend: &'static str,
}

/// Derinlik (plane-sweep) arka ucu seçimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    /// Yalnız CPU.
    Cpu,
    /// Yalnız GPU (wgpu); yoksa `GpuUnavailable` hatası.
    #[cfg(feature = "gpu")]
    Gpu,
    /// GPU varsa GPU, yoksa sessizce CPU.
    #[default]
    Auto,
}

/// Video rekonstrüksiyonu aşaması.
pub struct VideoReconStage {
    cfg: VideoReconConfig,
    backend: Backend,
}

impl VideoReconStage {
    /// Ayar ve arka uç seçimiyle aşama oluşturur.
    pub fn new(cfg: VideoReconConfig, backend: Backend) -> Self {
        Self { cfg, backend }
    }
}

fn fail(
    code: ErrorCode,
    message: &str,
    file_id: Option<&str>,
    detail: Option<String>,
) -> StageError {
    StageError {
        info: ErrorInfo {
            code,
            message: message.into(),
            stage: Some(StageKind::Refine),
            file_id: file_id.map(str::to_owned),
            view: None,
            retryable: code == ErrorCode::Internal,
        },
        detail,
    }
}

fn invalid(message: &str, file_id: Option<&str>) -> StageError {
    fail(ErrorCode::InvalidInput, message, file_id, None)
}

/// Hatayı kullanıcıya anlamlı, hasta verisi içermeyen bir [`StageError`]'a eşler.
fn map_error(ctx: &StageContext, e: RefineError, file_id: Option<&str>) -> StageError {
    let detail = Some(e.to_string());
    let (code, msg) = match e {
        RefineError::Cancelled => {
            return match ctx.cancel().check() {
                Err(mut stopped) => {
                    stopped.info.stage = Some(StageKind::Refine);
                    stopped.info.file_id = file_id.map(str::to_owned);
                    stopped
                }
                Ok(()) => fail(
                    ErrorCode::Internal,
                    "Rekonstrüksiyon beklenmedik biçimde durduruldu.",
                    file_id,
                    detail,
                ),
            };
        }
        RefineError::TooFewFrames { .. } | RefineError::NoNeighbors { .. } => (
            ErrorCode::InvalidInput,
            "Videoda yeterli net kare yok; daha yavaş ve iyi ışıkta yeniden çekin.",
        ),
        RefineError::NoViews => (
            ErrorCode::InvalidInput,
            "Videoda güvenilir poz kestirilen kare yok; yüzü çerçevede tutarak yeniden çekin.",
        ),
        RefineError::EmptyReconstruction | RefineError::InsufficientDepthPixels { .. } => (
            ErrorCode::InvalidInput,
            "Videodan yüz yüzeyi çıkarılamadı; daha iyi ışıkta ve yüzü tam görecek şekilde yeniden çekin.",
        ),
        RefineError::InvalidConfig(_)
        | RefineError::ImageSize { .. }
        | RefineError::MaskSize { .. }
        | RefineError::DepthMapSize { .. }
        | RefineError::ConfidenceMapSize { .. }
        | RefineError::ReferenceIndex { .. } => (
            ErrorCode::InvalidInput,
            "Rekonstrüksiyon girdisi veya ayarı geçersiz.",
        ),
        RefineError::Gpu(_) => (ErrorCode::GpuUnavailable, "GPU kullanılamıyor."),
        _ => (
            ErrorCode::Internal,
            "Rekonstrüksiyon sırasında iç hata oluştu; yeniden deneyin.",
        ),
    };
    fail(code, msg, file_id, detail)
}

fn quarter_turns(r: FrameRotation) -> u8 {
    match r {
        FrameRotation::None => 0,
        FrameRotation::Cw90 => 1,
        FrameRotation::Cw180 => 2,
        FrameRotation::Cw270 => 3,
    }
}

impl VideoReconStage {
    fn estimator(&self) -> Result<(Box<dyn DepthEstimator>, &'static str), StageError> {
        match self.backend {
            Backend::Cpu => Ok((Box::new(CpuPlaneSweep), "cpu")),
            #[cfg(feature = "gpu")]
            Backend::Gpu => crate::recon::stereo_gpu::GpuPlaneSweep::new()
                .map(|g| (Box::new(g) as Box<dyn DepthEstimator>, "gpu"))
                .map_err(|e| {
                    fail(
                        ErrorCode::GpuUnavailable,
                        "GPU kullanılamıyor.",
                        None,
                        Some(e.to_string()),
                    )
                }),
            Backend::Auto => {
                #[cfg(feature = "gpu")]
                if let Ok(g) = crate::recon::stereo_gpu::GpuPlaneSweep::new() {
                    return Ok((Box::new(g), "gpu"));
                }
                Ok((Box::new(CpuPlaneSweep), "cpu"))
            }
        }
    }
}

impl Stage for VideoReconStage {
    fn kind(&self) -> StageKind {
        StageKind::Refine
    }

    fn name(&self) -> &'static str {
        "Video rekonstrüksiyonu"
    }

    fn needs_gpu(&self) -> bool {
        #[cfg(feature = "gpu")]
        {
            self.backend == Backend::Gpu
        }
        #[cfg(not(feature = "gpu"))]
        {
            false
        }
    }

    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        let stage_cancel = |ctx: &StageContext| {
            ctx.cancel().check().map_err(|mut e| {
                e.info.stage = Some(StageKind::Refine);
                e
            })
        };
        stage_cancel(ctx)?;
        ctx.report_progress(0.0);
        let data = ctx
            .artifacts()
            .require::<VideoReconInputs>()
            .map_err(|mut e| {
                e.info.stage = Some(StageKind::Refine);
                e
            })?;
        let fid =
            (!data.input.video_file_id.is_empty()).then_some(data.input.video_file_id.as_str());
        data.input.validate().map_err(|e| {
            fail(
                ErrorCode::InvalidInput,
                "Video girdisi geçersiz.",
                fid,
                Some(e.to_string()),
            )
        })?;
        let n = data.input.frames.len();
        if data.frames_rgb.len() != n || data.poses.len() != n {
            return Err(invalid("Kare, poz ve girdi kare sayıları uyuşmuyor.", fid));
        }
        let (w, h) = (data.input.width, data.input.height);
        let expected = w as usize * h as usize * 3;
        if data.frames_rgb.iter().any(|f| f.len() != expected) {
            return Err(invalid("Kare boyutu video boyutuyla uyuşmuyor.", fid));
        }
        let turns = quarter_turns(data.input.rotation);
        let (up_w, up_h) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        if data
            .poses
            .iter()
            .any(|p| p.camera.width != up_w || p.camera.height != up_h)
        {
            return Err(invalid(
                "Poz kamera boyutu dik kare boyutuyla uyuşmuyor.",
                fid,
            ));
        }

        let mut gray: Vec<Vec<f32>> = Vec::with_capacity(n);
        for (i, rgb) in data.frames_rgb.iter().enumerate() {
            stage_cancel(ctx)?;
            let g = rgb8_to_gray(rgb, w, h).map_err(|e| map_error(ctx, e, fid))?;
            gray.push(rotate_gray(&g, w, h, turns).0);
            ctx.report_progress(0.2 * (i + 1) as f32 / n as f32 * 0.5);
        }
        let (est, backend) = self.estimator()?;
        let inputs: Vec<VideoFrameInput> = gray
            .iter()
            .zip(&data.poses)
            .map(|(image, pose)| VideoFrameInput { image, pose })
            .collect();
        stage_cancel(ctx)?;
        ctx.report_progress(0.2);

        let report = reconstruct_video_with_progress(
            est.as_ref(),
            &data.template_fit,
            &data.landmarks,
            &inputs,
            &self.cfg,
            &|p| ctx.report_progress(0.2 + 0.8 * p.clamp(0.0, 1.0)),
            &|| ctx.cancel().is_stopped(),
        )
        .map_err(|e| map_error(ctx, e, fid))?;
        stage_cancel(ctx)?;

        let mut out = Artifacts::new();
        out.insert(VideoReconOutput { report, backend })?;
        ctx.report_progress(1.0);
        Ok(out)
    }
}
