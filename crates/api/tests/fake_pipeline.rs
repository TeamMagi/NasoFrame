//! Sahte hattın tamamen sentetik verilerle kamu API'si üzerinden kabul testleri.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use naso_api::{
    FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, fake_stages, fixture_glb, fixture_mesh,
    fixture_result,
};
use naso_contracts::{
    ErrorCode, ErrorInfo, FrameSource, GeometryResult, IssueCode, JOB_SCHEMA_VERSION, JobId,
    JobRequest, JobState, JobStatusResponse, MediaInput, MediaKind, ProgressEvent, QualityMode,
    ScaleSource, Severity, StageKind, ViewLabel,
};
use naso_queue::{
    BoxFuture, ClaimedJob, JobQueue, JobWorkSource, MemoryJobQueue, QueueError, Subscription,
};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);
const KINDS: [StageKind; 6] = [
    StageKind::Ingest,
    StageKind::Perceive,
    StageKind::Fit,
    StageKind::Refine,
    StageKind::Texture,
    StageKind::Package,
];

fn request() -> JobRequest {
    JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: "dosya-1".into(),
            kind: MediaKind::Photo,
            view: None,
        }],
    }
}

fn submit(queue: &MemoryJobQueue, request: JobRequest) -> JobId {
    let status = queue.submit(request).expect("İş kabul edilmeli.");
    status.validate().expect("Gönderim yanıtı geçerli olmalı.");
    status.job_id
}

fn status(queue: &MemoryJobQueue, job_id: &JobId) -> JobStatusResponse {
    let status = queue.status(job_id).expect("İş bulunmalı.");
    status.validate().expect("Durum yanıtı geçerli olmalı.");
    status
}

fn terminal(state: JobState) -> bool {
    matches!(
        state,
        JobState::Succeeded | JobState::Failed | JobState::Cancelled
    )
}

async fn next_event(subscription: &mut Subscription) -> ProgressEvent {
    let event = timeout(
        WAIT,
        subscription
            .updates
            .as_mut()
            .expect("Terminal öncesi abonelik açık olmalı.")
            .recv(),
    )
    .await
    .expect("Olay zamanında gelmeli.")
    .expect("Olay kaybolmadan alınmalı.");
    event.validate().expect("Olay geçerli olmalı.");
    event
}

async fn collect(mut subscription: Subscription) -> Vec<ProgressEvent> {
    subscription
        .snapshot
        .validate()
        .expect("Anlık görüntü geçerli olmalı.");
    let mut events = vec![subscription.snapshot.clone()];
    while !terminal(events.last().expect("En az bir olay olmalı.").state) {
        events.push(next_event(&mut subscription).await);
    }
    events
}

// Kuyruk sözleşmesini değiştirmeden iş alma sırasını gözler; gerektiğinde ilk
// ilerleme bildirimini iptal isteği yapılana dek bir kanal ile durdurur.
struct ObservedSource {
    queue: Arc<MemoryJobQueue>,
    running_order: Mutex<Vec<JobId>>,
    progress_gate: Mutex<Option<mpsc::Receiver<()>>>,
}

impl ObservedSource {
    fn new(queue: Arc<MemoryJobQueue>, gate: Option<mpsc::Receiver<()>>) -> Self {
        Self {
            queue,
            running_order: Mutex::new(Vec::new()),
            progress_gate: Mutex::new(gate),
        }
    }
}

impl JobWorkSource for ObservedSource {
    fn report_validation(
        &self,
        job_id: &JobId,
        validation: naso_contracts::CaptureValidation,
    ) -> Result<(), QueueError> {
        self.queue.report_validation(job_id, validation)
    }

    fn next_job(&self) -> BoxFuture<'_, ClaimedJob> {
        Box::pin(async move {
            let job = self.queue.next_job().await;
            let snapshot = self.queue.subscribe(&job.job_id).unwrap().snapshot;
            snapshot.validate().unwrap();
            assert_eq!(snapshot.state, JobState::Running);
            assert!(snapshot.stage.is_none());
            self.running_order.lock().unwrap().push(job.job_id.clone());
            job
        })
    }

    fn try_claim(&self) -> Option<ClaimedJob> {
        self.queue.try_claim()
    }

    fn report_progress(
        &self,
        job_id: &JobId,
        stage: StageKind,
        progress: f32,
        message: Option<String>,
    ) -> Result<(), QueueError> {
        self.queue
            .report_progress(job_id, stage, progress, message)?;
        let gate = self.progress_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        Ok(())
    }

    fn complete(
        &self,
        job_id: &JobId,
        result: GeometryResult,
        glb: Vec<u8>,
    ) -> Result<(), QueueError> {
        self.queue.complete(job_id, result, glb)
    }

    fn fail(&self, job_id: &JobId, error: ErrorInfo) -> Result<(), QueueError> {
        self.queue.fail(job_id, error)
    }

    fn mark_cancelled(&self, job_id: &JobId) -> Result<(), QueueError> {
        self.queue.mark_cancelled(job_id)
    }
}

#[test]
fn fixture_glb_round_trips_and_is_deterministic() {
    let mesh = fixture_mesh();
    mesh.validate().unwrap();
    assert_eq!(mesh.vertex_count(), 86);
    assert_eq!(mesh.face_count(), 168);
    assert!(mesh.boundary_edges().is_empty());
    assert!(mesh.positions.iter().any(|p| p[2] > 0.11));
    for (face, normal) in mesh.faces.iter().zip(mesh.face_normals()) {
        let center = face.map(|index| mesh.positions[index as usize]);
        let outward = (0..3)
            .map(|axis| normal[axis] * center.iter().map(|p| p[axis]).sum::<f64>())
            .sum::<f64>();
        assert!(outward > 0.0);
    }
    let bytes = fixture_glb();
    assert_eq!(bytes, fixture_glb());
    let scene = naso_glb::read_glb(&bytes).unwrap();
    assert_eq!(scene.mesh.vertex_count(), mesh.vertex_count());
    assert_eq!(scene.mesh.faces, mesh.faces);
    assert_eq!(scene.name.as_deref(), Some("sahte-yuz"));
    assert!(scene.texture.is_none());
    assert!(scene.extras.is_none());
}

#[test]
fn fixture_result_is_valid_and_identity_mapped() {
    let mut request = request();
    request.media[0].view = Some(ViewLabel::Front);
    request.media.push(MediaInput {
        file_id: "dosya-2".into(),
        kind: MediaKind::Video,
        view: Some(ViewLabel::LeftProfile),
    });
    let job_id = JobId("fikstür-işi".into());
    let result = fixture_result(&job_id, &request);
    result.validate().unwrap();
    assert_eq!(result.job_id, job_id);
    assert_eq!(
        result.glb_to_rig_vertex.len(),
        fixture_mesh().vertex_count()
    );
    assert_eq!(
        result.glb_to_rig_vertex.len(),
        result.rig_vertex_count as usize
    );
    for (index, &mapped) in result.glb_to_rig_vertex.iter().enumerate() {
        assert_eq!(mapped as usize, index);
    }
    assert_eq!(result.used_views.len(), request.media.len());
    for (used, media) in result.used_views.iter().zip(&request.media) {
        assert_eq!(used.file_id, media.file_id);
        assert_eq!(used.view, media.view);
    }
    assert!(result.skipped_views.is_empty());
    assert_eq!(result.template_hash, "fixture");
    assert_eq!(result.glb_file_id, "fixture-glb");
    assert_eq!(result.rig_file_id, "fixture-rig");
    assert_eq!(result.scale.factor, 1.0);
    assert_eq!(result.scale.sigma_rel, 0.0);
    assert_eq!(result.scale.source, ScaleSource::IpdPrior);
    assert!(result.scale.estimated);
    assert_eq!(result.measurements.nose_length_mm, Some(50.0));
    assert_eq!(result.measurements.tip_projection_mm, Some(25.0));
    assert_eq!(result.measurements.alar_width_mm, Some(35.0));
    assert_eq!(result.measurements.nasofrontal_angle_deg, Some(130.0));
    assert_eq!(result.measurements.nasolabial_angle_deg, Some(100.0));
    assert_eq!(result.measurements.dorsal_deviation_mm, Some(0.0));
}

#[test]
fn fake_stages_cover_all_kinds_in_order() {
    let stages = fake_stages(FakeConfig::instant());
    assert_eq!(
        stages.iter().map(|stage| stage.kind()).collect::<Vec<_>>(),
        KINDS
    );
    let names: HashSet<_> = stages.iter().map(|stage| stage.name()).collect();
    assert_eq!(names.len(), KINDS.len());
    assert!(!names.contains(""));
    assert!(stages.iter().all(|stage| !stage.needs_gpu()));
    assert_eq!(FakeConfig::instant().steps_per_stage, 2);
    assert!(FakeConfig::instant().step_delay.is_zero());
    assert_eq!(FakeConfig::default().steps_per_stage, 5);
    assert_eq!(FakeConfig::default().step_delay, Duration::from_millis(60));
}

#[tokio::test]
async fn instant_runner_completes_job_end_to_end() {
    let queue = Arc::new(MemoryJobQueue::new());
    let job_id = submit(&queue, request());
    let subscription = queue.subscribe(&job_id).unwrap();
    let _runner = FakeRunner::spawn(
        queue.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    let events = collect(subscription).await;
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
    let mut seen = Vec::new();
    for event in &events {
        assert_eq!(event.job_id, job_id);
        if let Some(kind) = event.stage {
            assert!((0.0..=1.0).contains(&event.stage_progress.unwrap()));
            if seen.last() != Some(&kind) {
                seen.push(kind);
            }
        }
    }
    assert_eq!(seen, KINDS);
    for kind in KINDS {
        let progress: Vec<_> = events
            .iter()
            .filter(|event| event.state == JobState::Running && event.stage == Some(kind))
            .map(|event| event.stage_progress.unwrap())
            .collect();
        assert_eq!(progress, [0.5, 1.0]);
    }
    let status = status(&queue, &job_id);
    assert_eq!(status.state, JobState::Succeeded);
    assert!(status.error.is_none());
    let result = status.result.unwrap();
    result.validate().unwrap();
    assert_eq!(result.job_id, job_id);
    let bytes = queue.result_glb(&job_id).unwrap();
    let scene = naso_glb::read_glb(&bytes).unwrap();
    assert_eq!(scene.mesh.vertex_count(), fixture_mesh().vertex_count());
    assert_eq!(result.glb_to_rig_vertex.len(), scene.mesh.vertex_count());
}

#[tokio::test]
async fn runner_records_nonblocking_validation_from_request_media() {
    let queue = Arc::new(MemoryJobQueue::new());
    let mut input = request();
    input.media[0].view = Some(ViewLabel::Front);
    input.media.push(MediaInput {
        file_id: "video-2".into(),
        kind: MediaKind::Video,
        view: Some(ViewLabel::LeftProfile),
    });
    let job_id = submit(&queue, input.clone());
    let subscription = queue.subscribe(&job_id).unwrap();
    let _runner = FakeRunner::spawn(queue.clone(), FakeConfig::instant());
    let events = collect(subscription).await;
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
    let validation = queue.validation(&job_id).unwrap();
    validation.validate().unwrap();
    assert!(validation.blocking_error().is_none());
    assert_eq!(validation.photos.len(), input.media.len());
    for (photo, media) in validation.photos.iter().zip(&input.media) {
        assert_eq!(photo.file_id, media.file_id);
        assert_eq!(photo.requested_view, media.view);
        assert_eq!(photo.detected_view, media.view);
        assert_eq!((photo.width, photo.height), (640, 480));
        assert_eq!(photo.exif_orientation, 1);
        assert!(photo.intrinsics.is_none());
        assert!(photo.intrinsics_source.is_none());
        assert_eq!(
            (photo.yaw_deg, photo.pitch_deg, photo.roll_deg),
            (None, None, None)
        );
    }
    assert_eq!(validation.photos[0].source, FrameSource::Photo);
    assert_eq!(validation.photos[1].source, FrameSource::VideoFrame);
    assert_eq!(validation.issues.len(), 1);
    let issue = &validation.issues[0];
    assert_eq!(issue.code, IssueCode::Blurry);
    assert_eq!(issue.severity, Severity::Warning);
    assert_eq!(
        issue.file_id.as_deref(),
        Some(input.media[0].file_id.as_str())
    );
    assert_eq!(issue.view, input.media[0].view);
}

#[tokio::test]
async fn no_face_trigger_fails_at_perceive() {
    let queue = Arc::new(MemoryJobQueue::new());
    let mut request = request();
    request.media[0].file_id = FAKE_NO_FACE_FILE_ID.into();
    let job_id = submit(&queue, request);
    let subscription = queue.subscribe(&job_id).unwrap();
    let _runner = FakeRunner::spawn(
        queue.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    let events = collect(subscription).await;
    assert_eq!(events.last().unwrap().state, JobState::Failed);
    let status = status(&queue, &job_id);
    assert_eq!(status.state, JobState::Failed);
    assert!(matches!(
        queue.validation(&job_id),
        Err(QueueError::NotFound)
    ));
    assert_eq!(status.stage, Some(StageKind::Perceive));
    assert!(status.result.is_none());
    let error = status.error.unwrap();
    assert_eq!(error.code, ErrorCode::NoFace);
    assert_eq!(error.stage, Some(StageKind::Perceive));
    assert_eq!(error.message, "Yüz bulunamadı.");
    assert!(error.file_id.is_none());
    assert!(error.view.is_none());
    assert!(!error.retryable);
    assert!(matches!(
        queue.result_glb(&job_id),
        Err(QueueError::InvalidState {
            state: JobState::Failed
        })
    ));
}

#[tokio::test]
async fn cancel_running_job_ends_cancelled() {
    let queue = Arc::new(MemoryJobQueue::new());
    let job_id = submit(&queue, request());
    let mut subscription = queue.subscribe(&job_id).unwrap();
    subscription.snapshot.validate().unwrap();
    let (release, gate) = mpsc::channel();
    let source = Arc::new(ObservedSource::new(Arc::clone(&queue), Some(gate)));
    let _runner = FakeRunner::spawn(
        source as Arc<dyn JobWorkSource>,
        FakeConfig {
            steps_per_stage: 5,
            step_delay: Duration::from_millis(20),
        },
    );
    loop {
        let event = next_event(&mut subscription).await;
        if event.state == JobState::Running && event.stage_progress.is_some() {
            break;
        }
        assert!(!terminal(event.state));
    }
    let cancelling = queue.request_cancel(&job_id).unwrap();
    cancelling.validate().unwrap();
    assert_eq!(cancelling.state, JobState::Running);
    release.send(()).unwrap();
    let events = collect(subscription).await;
    assert_eq!(events.last().unwrap().state, JobState::Cancelled);
    let status = status(&queue, &job_id);
    assert_eq!(status.state, JobState::Cancelled);
    assert!(status.error.is_none());
    assert!(status.result.is_none());
    assert!(matches!(
        queue.result_glb(&job_id),
        Err(QueueError::InvalidState {
            state: JobState::Cancelled
        })
    ));
}

#[tokio::test]
async fn runner_processes_jobs_in_fifo_order() {
    let queue = Arc::new(MemoryJobQueue::new());
    let mut job_ids = Vec::new();
    let mut subscriptions = Vec::new();
    for _ in 0..3 {
        let job_id = submit(&queue, request());
        subscriptions.push(queue.subscribe(&job_id).unwrap());
        job_ids.push(job_id);
    }
    let source = Arc::new(ObservedSource::new(Arc::clone(&queue), None));
    let _runner = FakeRunner::spawn(
        source.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    for (job_id, subscription) in job_ids.iter().zip(subscriptions) {
        let events = collect(subscription).await;
        assert_eq!(events.last().unwrap().state, JobState::Succeeded);
        assert!(events.iter().any(|event| event.state == JobState::Running));
        assert_eq!(status(&queue, job_id).state, JobState::Succeeded);
    }
    assert_eq!(*source.running_order.lock().unwrap(), job_ids);
}

#[tokio::test]
async fn aborted_runner_stops_taking_jobs() {
    let queue = Arc::new(MemoryJobQueue::new());
    let runner = FakeRunner::spawn(
        queue.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    runner.abort();
    let job_id = submit(&queue, request());
    let mut subscription = queue.subscribe(&job_id).unwrap();
    subscription.snapshot.validate().unwrap();
    assert_eq!(subscription.snapshot.state, JobState::Queued);
    // Tek bir zaman aşımı gözlem penceresidir; durum yoklama veya uyku döngüsü yoktur.
    assert!(
        timeout(
            Duration::from_millis(200),
            subscription.updates.as_mut().unwrap().recv(),
        )
        .await
        .is_err()
    );
    assert_eq!(status(&queue, &job_id).state, JobState::Queued);
}

#[tokio::test]
async fn cancelled_while_queued_is_skipped_by_runner() {
    let queue = Arc::new(MemoryJobQueue::new());
    let first_id = submit(&queue, request());
    let first_subscription = queue.subscribe(&first_id).unwrap();
    let cancelled = queue.request_cancel(&first_id).unwrap();
    cancelled.validate().unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    let first_events = collect(first_subscription).await;
    assert_eq!(first_events.last().unwrap().state, JobState::Cancelled);
    assert!(
        first_events
            .iter()
            .all(|event| event.state != JobState::Running)
    );
    let _runner = FakeRunner::spawn(
        queue.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    let second_id = submit(&queue, request());
    let events = collect(queue.subscribe(&second_id).unwrap()).await;
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
    assert_eq!(status(&queue, &second_id).state, JobState::Succeeded);
    let first = status(&queue, &first_id);
    assert_eq!(first.state, JobState::Cancelled);
    assert!(first.error.is_none());
    assert!(first.result.is_none());
}
