//! Zincir testleri için sentetik veri, betiklenebilir aşama ve son tarihli beklemeler.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use naso_contracts::{
    Artifacts, CancelState, CaptureValidation, ErrorCode, ErrorInfo, GEOMETRY_SCHEMA_VERSION,
    GeometryResult, JOB_SCHEMA_VERSION, JobId, JobRequest, JobState, JobStatusResponse, MediaInput,
    MediaKind, NoseMeasurements, PackagedOutput, QualityMode, ScaleInfo, ScaleSource, Stage,
    StageContext, StageError, StageKind,
};
use naso_queue::{GpuSemaphore, JobQueue, MemoryJobQueue};
use naso_worker::{Pipeline, Step, StepPolicy, Worker, WorkerConfig, WorkerHandle};

pub(super) const WAIT: Duration = Duration::from_secs(5);
pub(super) const KINDS: [StageKind; 6] = [
    StageKind::Ingest,
    StageKind::Perceive,
    StageKind::Fit,
    StageKind::Refine,
    StageKind::Texture,
    StageKind::Package,
];
pub(super) const GLB: &[u8] = b"glTF-sentetik";

pub(super) fn geometry(job_id: &JobId) -> GeometryResult {
    let result = GeometryResult {
        schema_version: GEOMETRY_SCHEMA_VERSION,
        job_id: job_id.clone(),
        template_hash: "sentetik".into(),
        glb_file_id: "sentetik-glb".into(),
        rig_file_id: "sentetik-rig".into(),
        rig_vertex_count: 3,
        glb_to_rig_vertex: vec![0, 1, 2],
        scale: ScaleInfo {
            factor: 1.0,
            sigma_rel: 0.0,
            source: ScaleSource::KnownIpd,
            estimated: false,
        },
        measurements: NoseMeasurements {
            nose_length_mm: None,
            tip_projection_mm: None,
            alar_width_mm: None,
            nasofrontal_angle_deg: None,
            nasolabial_angle_deg: None,
            dorsal_deviation_mm: None,
        },
        used_views: vec![],
        skipped_views: vec![],
    };
    result.validate().unwrap();
    result
}

pub(super) fn submit(queue: &dyn JobQueue) -> JobId {
    queue
        .submit(JobRequest {
            schema_version: JOB_SCHEMA_VERSION,
            quality: QualityMode::Fast,
            media: vec![MediaInput {
                file_id: "sentetik-girdi".into(),
                kind: MediaKind::Photo,
                view: None,
            }],
        })
        .unwrap()
        .job_id
}

pub(super) async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(WAIT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("Koşul beş saniyede sağlanmalı.");
}

pub(super) async fn terminal(queue: &dyn JobQueue, id: &JobId) -> JobStatusResponse {
    until(|| {
        matches!(
            queue.status(id).unwrap().state,
            JobState::Succeeded | JobState::Failed | JobState::Cancelled
        )
    })
    .await;
    let status = queue.status(id).unwrap();
    status.validate().unwrap();
    status
}

pub(super) fn failed(status: JobStatusResponse, code: ErrorCode, kind: StageKind) -> ErrorInfo {
    assert_eq!(status.state, JobState::Failed);
    assert!(status.result.is_none());
    let error = status.error.unwrap();
    assert_eq!(error.code, code);
    assert_eq!(error.stage, Some(kind));
    error
}

pub(super) fn policy() -> StepPolicy {
    StepPolicy {
        timeout: Duration::from_secs(3),
        max_attempts: 3,
        retry_delay: Duration::from_millis(10),
    }
}

pub(super) fn config() -> WorkerConfig {
    WorkerConfig {
        job_timeout: WAIT,
        stop_grace: Duration::from_millis(300),
        poll_interval: Duration::from_millis(2),
    }
}

pub(super) fn step(stage: &Arc<Fake>) -> Step {
    Step::new(stage.clone()).with_policy(policy())
}

pub(super) fn package() -> Step {
    step(&Fake::new(StageKind::Package, "paket", []))
}

pub(super) fn spawn(
    queue: &Arc<MemoryJobQueue>,
    steps: Vec<Step>,
    gpu: &GpuSemaphore,
    config: WorkerConfig,
) -> WorkerHandle {
    Worker::spawn(
        queue.clone(),
        Arc::new(Pipeline::new(steps).unwrap()),
        gpu.clone(),
        config,
    )
}

pub(super) async fn shutdown(handle: WorkerHandle) {
    tokio::time::timeout(WAIT, handle.shutdown())
        .await
        .expect("Worker kapanmalı.");
}

// Test erken başarısız olsa da bloklayan aşama sonsuza kadar çalışmaz.
#[derive(Clone, Default)]
pub(super) struct Gate(Arc<AtomicBool>);
impl Gate {
    pub(super) fn release(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    fn wait(&self) {
        let deadline = Instant::now() + WAIT;
        while !self.0.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "Aşamanın kapısı açılmalı.");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
pub(super) struct Release(pub(super) Gate);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[derive(Clone)]
pub(super) enum Action {
    Ok,
    /// Başarılı aşamada çekim doğrulama sonucu üretir.
    Validation(CaptureValidation),
    Fail(ErrorCode, bool),
    Panic,
    Cooperative,
    CooperativeOk,
    Stubborn(Gate),
    Delay(Duration),
    /// Paket aşaması başka bir işe ait sonuç üretir; kuyruk bunu reddeder.
    ForeignResult,
}

#[derive(Default)]
pub(super) struct GpuUsage {
    active: AtomicUsize,
    pub(super) maximum: AtomicUsize,
}
struct GpuUse(Arc<GpuUsage>);
impl Drop for GpuUse {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

// Her aşama farklı türde bir işaret üretir; sonraki aşama require ile okur.
struct Marker<const N: usize>;
struct Discarded;
fn require_marker(ctx: &StageContext, kind: StageKind) -> Result<(), StageError> {
    match kind {
        StageKind::Ingest => {
            ctx.artifacts().require::<Marker<0>>()?;
        }
        StageKind::Perceive => {
            ctx.artifacts().require::<Marker<1>>()?;
        }
        StageKind::Fit => {
            ctx.artifacts().require::<Marker<2>>()?;
        }
        StageKind::Refine => {
            ctx.artifacts().require::<Marker<3>>()?;
        }
        StageKind::Texture => {
            ctx.artifacts().require::<Marker<4>>()?;
        }
        StageKind::Package => {
            ctx.artifacts().require::<Marker<5>>()?;
        }
    }
    Ok(())
}
fn insert_marker(output: &mut Artifacts, kind: StageKind) -> Result<(), StageError> {
    match kind {
        StageKind::Ingest => output.insert(Marker::<0>),
        StageKind::Perceive => output.insert(Marker::<1>),
        StageKind::Fit => output.insert(Marker::<2>),
        StageKind::Refine => output.insert(Marker::<3>),
        StageKind::Texture => output.insert(Marker::<4>),
        StageKind::Package => output.insert(Marker::<5>),
    }
}

pub(super) struct Fake {
    kind: StageKind,
    name: &'static str,
    script: Mutex<VecDeque<Action>>,
    pub(super) calls: AtomicUsize,
    pub(super) finished: AtomicUsize,
    pub(super) stopped: AtomicUsize,
    pub(super) previous: Option<StageKind>,
    pub(super) gpu: Option<Arc<GpuUsage>>,
    pub(super) order: Option<Arc<Mutex<Vec<&'static str>>>>,
}
impl Fake {
    pub(super) fn new(
        kind: StageKind,
        name: &'static str,
        script: impl IntoIterator<Item = Action>,
    ) -> Arc<Self> {
        Arc::new(Self {
            kind,
            name,
            script: Mutex::new(script.into_iter().collect()),
            calls: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            previous: None,
            gpu: None,
            order: None,
        })
    }
    pub(super) fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}
impl Stage for Fake {
    fn kind(&self) -> StageKind {
        self.kind
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn needs_gpu(&self) -> bool {
        self.gpu.is_some()
    }
    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        let _gpu = self.gpu.as_ref().map(|usage| {
            let active = usage.active.fetch_add(1, Ordering::SeqCst) + 1;
            usage.maximum.fetch_max(active, Ordering::SeqCst);
            GpuUse(usage.clone())
        });
        if let Some(order) = &self.order {
            order.lock().unwrap().push(self.name);
        }
        assert_eq!(
            ctx.cancel().state(),
            CancelState::Running,
            "Her denemeye yeni belirteç verilmeli."
        );
        assert!(
            ctx.artifacts().get::<Discarded>().is_none(),
            "Başarısız çıktı sızmamalı."
        );
        if let Some(previous) = self.previous {
            require_marker(ctx, previous)?;
        }
        ctx.report_progress(0.5);
        let action = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Action::Ok);
        let mut output = Artifacts::new();
        let return_after_stop = matches!(&action, Action::CooperativeOk);
        let foreign_result = matches!(&action, Action::ForeignResult);
        // Çağrı sayısını gören test, belirteç ve girdi denetimlerinin bittiğini bilir.
        self.calls.fetch_add(1, Ordering::SeqCst);
        match action {
            Action::Ok | Action::ForeignResult => {}
            Action::Validation(validation) => output.insert(validation)?,
            Action::Fail(code, retryable) => {
                // Başarısız denemenin yerel çıktısı sonraki denemeye taşınamaz.
                output.insert(Discarded)?;
                return Err(StageError {
                    info: ErrorInfo {
                        code,
                        retryable,
                        message: self.name.into(),
                        stage: None,
                        file_id: None,
                        view: None,
                    },
                    detail: None,
                });
            }
            Action::Panic => panic!("Sentetik aşama paniği."),
            Action::Cooperative | Action::CooperativeOk => {
                let deadline = Instant::now() + WAIT;
                while !ctx.cancel().is_stopped() {
                    assert!(Instant::now() < deadline, "Durdurma belirteci gelmeli.");
                    std::thread::sleep(Duration::from_millis(2));
                }
                self.stopped.fetch_add(1, Ordering::SeqCst);
                if return_after_stop {
                    output.insert(Discarded)?;
                } else {
                    ctx.cancel().check()?;
                }
            }
            Action::Stubborn(gate) => gate.wait(),
            Action::Delay(duration) => std::thread::sleep(duration),
        }
        insert_marker(&mut output, self.kind)?;
        if self.kind == StageKind::Package {
            let job_id = if foreign_result {
                JobId("baska-is".into())
            } else {
                ctx.job_id().clone()
            };
            output.insert(PackagedOutput {
                glb: GLB.to_vec(),
                result: geometry(&job_id),
            })?;
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        Ok(output)
    }
}
