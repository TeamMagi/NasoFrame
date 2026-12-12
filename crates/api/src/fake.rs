use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use naso_contracts::{
    Artifacts, CAPTURE_SCHEMA_VERSION, CancelToken, CaptureValidation, ErrorCode, ErrorInfo,
    FrameSource, IssueCode, JobRequest, MediaKind, PackagedOutput, PhotoInfo, Severity, Stage,
    StageContext, StageError, StageKind, ValidationIssue,
};
use naso_queue::{ClaimedJob, JobWorkSource};

use crate::{fixture_glb, fixture_result};

/// Sahte hattın zamanlama ayarı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FakeConfig {
    /// Her aşamadaki ilerleme adımı sayısı; sıfır verilirse bir sayılır.
    pub steps_per_stage: u32,
    /// Adımlar arasındaki yapay bekleme süresi.
    pub step_delay: Duration,
}

impl FakeConfig {
    /// Testler için aşama başına iki adımlı, beklemesiz ayar oluşturur.
    pub fn instant() -> Self {
        Self {
            steps_per_stage: 2,
            step_delay: Duration::ZERO,
        }
    }
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            steps_per_stage: 5,
            step_delay: Duration::from_millis(60),
        }
    }
}

/// Bu medya kimliği, algılama aşamasında yüz bulunamadı hatasını tetikler.
pub const FAKE_NO_FACE_FILE_ID: &str = "fake:no_face";

struct IngestDone;
struct PerceiveDone;
struct FitDone;
struct RefineDone;
struct TextureDone;

struct FakeStage {
    kind: StageKind,
    config: FakeConfig,
}

impl Stage for FakeStage {
    fn kind(&self) -> StageKind {
        self.kind
    }

    fn name(&self) -> &'static str {
        match self.kind {
            StageKind::Ingest => "Girdi alımı",
            StageKind::Perceive => "Algılama",
            StageKind::Fit => "Model oturtma",
            StageKind::Refine => "Geometri iyileştirme",
            StageKind::Texture => "Doku üretimi",
            StageKind::Package => "Paketleme",
        }
    }

    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        match self.kind {
            StageKind::Ingest => {}
            StageKind::Perceive => {
                ctx.artifacts().require::<IngestDone>()?;
            }
            StageKind::Fit => {
                ctx.artifacts().require::<PerceiveDone>()?;
            }
            StageKind::Refine => {
                ctx.artifacts().require::<FitDone>()?;
            }
            StageKind::Texture => {
                ctx.artifacts().require::<RefineDone>()?;
            }
            StageKind::Package => {
                ctx.artifacts().require::<TextureDone>()?;
            }
        }

        let steps = self.config.steps_per_stage.max(1);
        for step in 1..=steps {
            ctx.cancel().check()?;
            if !self.config.step_delay.is_zero() {
                std::thread::sleep(self.config.step_delay);
            }
            ctx.report_progress(step as f32 / steps as f32);
            if self.kind == StageKind::Perceive
                && ctx
                    .request()
                    .media
                    .iter()
                    .any(|media| media.file_id == FAKE_NO_FACE_FILE_ID)
            {
                return Err(StageError {
                    info: ErrorInfo {
                        code: ErrorCode::NoFace,
                        message: "Yüz bulunamadı.".into(),
                        stage: Some(StageKind::Perceive),
                        file_id: None,
                        view: None,
                        retryable: false,
                    },
                    detail: None,
                });
            }
        }

        let mut output = Artifacts::new();
        match self.kind {
            StageKind::Ingest => output.insert(IngestDone)?,
            StageKind::Perceive => output.insert(PerceiveDone)?,
            StageKind::Fit => output.insert(FitDone)?,
            StageKind::Refine => output.insert(RefineDone)?,
            StageKind::Texture => output.insert(TextureDone)?,
            StageKind::Package => output.insert(PackagedOutput {
                glb: fixture_glb(),
                result: fixture_result(ctx.job_id(), ctx.request()),
            })?,
        }
        Ok(output)
    }
}

/// Girdi, algılama, oturtma, iyileştirme, doku ve paketleme aşamalarını sırayla kurar.
pub fn fake_stages(config: FakeConfig) -> Vec<Box<dyn Stage>> {
    [
        StageKind::Ingest,
        StageKind::Perceive,
        StageKind::Fit,
        StageKind::Refine,
        StageKind::Texture,
        StageKind::Package,
    ]
    .into_iter()
    .map(|kind| Box::new(FakeStage { kind, config }) as Box<dyn Stage>)
    .collect()
}

#[derive(Default)]
struct RunnerState {
    stopped: bool,
    active_cancel: Option<CancelToken>,
}

/// Kuyruktan aldığı işleri sırayla sahte hat üzerinde çalıştıran arka plan görevi.
pub struct FakeRunner {
    handle: tokio::task::JoinHandle<()>,
    state: Arc<Mutex<RunnerState>>,
}

impl FakeRunner {
    /// Tokio çalışma zamanı içinde koşucuyu başlatır; aşamalar bloklayan görevde çalışır.
    pub fn spawn(source: Arc<dyn JobWorkSource>, config: FakeConfig) -> Self {
        let state = Arc::new(Mutex::new(RunnerState::default()));
        let task_state = Arc::clone(&state);
        let handle = tokio::spawn(async move {
            loop {
                let job = source.next_job().await;
                {
                    let mut state = task_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if state.stopped {
                        let _ = source.mark_cancelled(&job.job_id);
                        return;
                    }
                    state.active_cancel = Some(job.cancel.clone());
                }
                let job_id = job.job_id.clone();
                let work_source = Arc::clone(&source);
                let outcome = tokio::task::spawn_blocking(move || {
                    run_job(work_source, job, config);
                })
                .await;
                if outcome.is_err() {
                    let _ = source.fail(&job_id, internal_error());
                }
                let mut state = task_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.active_cancel = None;
                if state.stopped {
                    return;
                }
            }
        });
        Self { handle, state }
    }

    /// Yeni iş alımını durdurur; çalışan iş mevcut adımından sonra iptali gözler.
    pub fn abort(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.stopped = true;
        if let Some(cancel) = &state.active_cancel {
            cancel.cancel();
        }
        self.handle.abort();
    }
}

impl Drop for FakeRunner {
    fn drop(&mut self) {
        self.abort();
    }
}

fn internal_error() -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Internal,
        message: "İç hata.".into(),
        stage: None,
        file_id: None,
        view: None,
        retryable: false,
    }
}

/// İstek medyasından ölçüm iddiası taşımayan, tek uyarılı sentetik rapor üretir.
fn fake_validation(request: &JobRequest) -> CaptureValidation {
    CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: request
            .media
            .iter()
            .map(|media| PhotoInfo {
                file_id: media.file_id.clone(),
                source: match media.kind {
                    MediaKind::Photo => FrameSource::Photo,
                    MediaKind::Video => FrameSource::VideoFrame,
                },
                width: 640,
                height: 480,
                exif_orientation: 1,
                intrinsics: None,
                intrinsics_source: None,
                requested_view: media.view,
                detected_view: media.view,
                yaw_deg: None,
                pitch_deg: None,
                roll_deg: None,
            })
            .collect(),
        issues: vec![ValidationIssue {
            code: IssueCode::Blurry,
            severity: Severity::Warning,
            message: "Geliştirme hattının sentetik bulanıklık uyarısı; gerçek ölçüm değildir."
                .into(),
            view: request.media.first().and_then(|media| media.view),
            file_id: request.media.first().map(|media| media.file_id.clone()),
        }],
    }
}

fn run_job(source: Arc<dyn JobWorkSource>, job: ClaimedJob, config: FakeConfig) {
    let current_stage = Arc::new(Mutex::new(StageKind::Ingest));
    let progress_stage = Arc::clone(&current_stage);
    let job_id = job.job_id;
    let cancel = job.cancel;
    let progress_source = Arc::clone(&source);
    let progress_job_id = job_id.clone();
    let progress = Arc::new(move |value| {
        let kind = *progress_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = progress_source.report_progress(&progress_job_id, kind, value, None);
    });
    let mut ctx = StageContext::new(
        job_id.clone(),
        job.request,
        Artifacts::new(),
        cancel.clone(),
        progress,
    );
    for stage in fake_stages(config) {
        let kind = stage.kind();
        *current_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = kind;
        let outcome = stage
            .run(&ctx)
            .and_then(|output| ctx.artifacts_mut().merge(output));
        if let Err(error) = outcome {
            finish_error(source.as_ref(), &job_id, error, kind);
            return;
        }
        if kind == StageKind::Perceive
            && source
                .report_validation(&job_id, fake_validation(ctx.request()))
                .is_err()
        {
            let mut error = internal_error();
            error.stage = Some(kind);
            let _ = source.fail(&job_id, error);
            return;
        }
    }
    if cancel.is_stopped() {
        let _ = source.mark_cancelled(&job_id);
        return;
    }
    match ctx.artifacts().require::<PackagedOutput>() {
        Ok(output) => {
            let _ = source.complete(&job_id, output.result.clone(), output.glb.clone());
        }
        Err(error) => finish_error(source.as_ref(), &job_id, error, StageKind::Package),
    }
}

fn finish_error(
    source: &dyn JobWorkSource,
    job_id: &naso_contracts::JobId,
    error: StageError,
    kind: StageKind,
) {
    if error.info.code == ErrorCode::Cancelled {
        let _ = source.mark_cancelled(job_id);
    } else {
        let mut info = error.info;
        info.stage.get_or_insert(kind);
        let _ = source.fail(job_id, info);
    }
}
