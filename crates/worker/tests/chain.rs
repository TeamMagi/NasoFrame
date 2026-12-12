//! SAM-6: zincir, hata, durdurma ve paylaşılan GPU sözleşmesi.

mod common;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use common::*;
use naso_contracts::{
    CAPTURE_SCHEMA_VERSION, CaptureValidation, ContractError, ErrorCode, ErrorInfo, GeometryResult,
    IssueCode, JobId, JobState, Severity, StageKind, ValidationIssue, ViewLabel,
};
use naso_queue::{
    BoxFuture, ClaimedJob, GpuSemaphore, JobQueue, JobWorkSource, MemoryJobQueue, QueueError,
    SqliteJobQueue,
};
use naso_store::JobStore;
use naso_worker::{Pipeline, PipelineError, Worker, WorkerConfig};

fn capture_validation(severity: Severity) -> CaptureValidation {
    CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: vec![],
        issues: vec![ValidationIssue {
            code: IssueCode::MissingRequiredView,
            severity,
            message: "Sentetik zorunlu görünüm eksik.".into(),
            view: Some(ViewLabel::LeftProfile),
            file_id: Some("sentetik-girdi".into()),
        }],
    }
}

struct ValidationSource {
    queue: Arc<MemoryJobQueue>,
    reports: AtomicUsize,
    rejection: Option<QueueError>,
}

impl JobWorkSource for ValidationSource {
    fn next_job(&self) -> BoxFuture<'_, ClaimedJob> {
        self.queue.next_job()
    }

    fn try_claim(&self) -> Option<ClaimedJob> {
        self.queue.try_claim()
    }

    fn report_progress(
        &self,
        id: &JobId,
        stage: StageKind,
        progress: f32,
        message: Option<String>,
    ) -> Result<(), QueueError> {
        self.queue.report_progress(id, stage, progress, message)
    }

    fn report_validation(
        &self,
        id: &JobId,
        validation: CaptureValidation,
    ) -> Result<(), QueueError> {
        self.reports.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = &self.rejection {
            return Err(error.clone());
        }
        self.queue.report_validation(id, validation)
    }

    fn complete(&self, id: &JobId, result: GeometryResult, glb: Vec<u8>) -> Result<(), QueueError> {
        self.queue.complete(id, result, glb)
    }

    fn fail(&self, id: &JobId, error: ErrorInfo) -> Result<(), QueueError> {
        self.queue.fail(id, error)
    }

    fn mark_cancelled(&self, id: &JobId) -> Result<(), QueueError> {
        self.queue.mark_cancelled(id)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_findings_are_saved_once_and_only_blocking_stops_following_stages() {
    for severity in [Severity::Blocking, Severity::Warning] {
        let queue = Arc::new(MemoryJobQueue::new());
        let validation = capture_validation(severity);
        let perceive = Fake::new(
            StageKind::Perceive,
            "algı",
            [Action::Validation(validation.clone())],
        );
        let fit = Fake::new(StageKind::Fit, "oturtma", []);
        let package = Fake::new(StageKind::Package, "paket", []);
        let fallback = Fake::new(StageKind::Perceive, "yedek-algı", []);
        let source = Arc::new(ValidationSource {
            queue: queue.clone(),
            reports: AtomicUsize::new(0),
            rejection: None,
        });
        let id = submit(queue.as_ref());
        let handle = Worker::spawn(
            source.clone(),
            Arc::new(
                Pipeline::new(vec![
                    step(&perceive).with_fallback(fallback.clone()),
                    step(&fit),
                    step(&package),
                ])
                .unwrap(),
            ),
            GpuSemaphore::default(),
            config(),
        );
        let status = terminal(queue.as_ref(), &id).await;
        if severity == Severity::Blocking {
            let error = failed(status, ErrorCode::MissingView, StageKind::Perceive);
            assert_eq!(Some(error), validation.blocking_error());
            assert_eq!((fit.count(), package.count()), (0, 0));
        } else {
            assert_eq!(status.state, JobState::Succeeded);
            assert_eq!((fit.count(), package.count()), (1, 1));
        }
        assert_eq!(perceive.count(), 1);
        assert_eq!(fallback.count(), 0);
        assert_eq!(source.reports.load(Ordering::SeqCst), 1);
        assert_eq!(queue.validation(&id).unwrap(), validation);
        shutdown(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_reporting_failure_stops_pipeline_and_only_storage_is_retryable() {
    for rejection in [
        QueueError::Storage,
        QueueError::InvalidRequest(ContractError::InvalidValue("sentetik".into())),
    ] {
        let queue = Arc::new(MemoryJobQueue::new());
        let perceive = Fake::new(
            StageKind::Perceive,
            "algı",
            [Action::Validation(capture_validation(Severity::Blocking))],
        );
        let next = Fake::new(StageKind::Package, "paket", []);
        let retryable = rejection == QueueError::Storage;
        let source = Arc::new(ValidationSource {
            queue: queue.clone(),
            reports: AtomicUsize::new(0),
            rejection: Some(rejection),
        });
        let id = submit(queue.as_ref());
        let handle = Worker::spawn(
            source.clone(),
            Arc::new(Pipeline::new(vec![step(&perceive), step(&next)]).unwrap()),
            GpuSemaphore::default(),
            config(),
        );
        let error = failed(
            terminal(queue.as_ref(), &id).await,
            ErrorCode::Internal,
            StageKind::Perceive,
        );
        assert_eq!(error.retryable, retryable);
        assert_eq!((perceive.count(), next.count()), (1, 0));
        assert_eq!(source.reports.load(Ordering::SeqCst), 1);
        assert_eq!(queue.validation(&id), Err(QueueError::NotFound));
        shutdown(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_worker_retains_capture_validation_after_reopening() {
    for severity in [Severity::Blocking, Severity::Warning] {
        let directory = tempfile::tempdir().unwrap();
        let validation = capture_validation(severity);
        let queue = Arc::new(SqliteJobQueue::new(
            JobStore::open_with_key(directory.path(), &[6; 32]).unwrap(),
        ));
        let id = submit(queue.as_ref());
        let perceive = Fake::new(
            StageKind::Perceive,
            "algı",
            [Action::Validation(validation.clone())],
        );
        let next = Fake::new(StageKind::Package, "paket", []);
        let handle = Worker::spawn(
            queue.clone(),
            Arc::new(Pipeline::new(vec![step(&perceive), step(&next)]).unwrap()),
            GpuSemaphore::default(),
            config(),
        );
        let status = terminal(queue.as_ref(), &id).await;
        if severity == Severity::Blocking {
            failed(status, ErrorCode::MissingView, StageKind::Perceive);
            assert_eq!(next.count(), 0);
        } else {
            assert_eq!(status.state, JobState::Succeeded);
            assert_eq!(next.count(), 1);
        }
        assert_eq!(queue.validation(&id).unwrap(), validation);
        shutdown(handle).await;
        drop(queue);
        let reopened =
            SqliteJobQueue::new(JobStore::open_with_key(directory.path(), &[6; 32]).unwrap());
        assert_eq!(reopened.validation(&id).unwrap(), validation);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn six_stages_preserve_artifacts_results_and_progress_order() {
    // Madde 1: her aşama öncekinin işaretini require ile doğrular.
    let queue = Arc::new(MemoryJobQueue::new());
    let id = submit(queue.as_ref());
    let mut events = queue.subscribe(&id).unwrap().updates.unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let names = ["girdi", "algı", "oturtma", "iyileştirme", "doku", "paket"];
    let stages: Vec<_> = KINDS
        .iter()
        .enumerate()
        .map(|(index, &kind)| {
            let mut stage = Fake::new(kind, names[index], []);
            let fake = Arc::get_mut(&mut stage).unwrap();
            fake.previous = index.checked_sub(1).map(|i| KINDS[i]);
            fake.order = Some(order.clone());
            stage
        })
        .collect();
    let handle = spawn(
        &queue,
        stages.iter().map(step).collect(),
        &GpuSemaphore::default(),
        config(),
    );
    let status = terminal(queue.as_ref(), &id).await;
    assert_eq!(status.state, JobState::Succeeded);
    assert_eq!(status.result, Some(geometry(&id)));
    assert_eq!(queue.result_glb(&id).unwrap().as_ref(), GLB);
    assert_eq!(*order.lock().unwrap(), names);
    assert!(stages.iter().all(|s| s.count() == 1));
    let mut starts = Vec::new();
    let mut halves = Vec::new();
    while let Ok(event) = events.try_recv() {
        event.validate().unwrap();
        if event.state == JobState::Running {
            if event.stage_progress == Some(0.0) {
                starts.push(event.stage.unwrap());
            }
            if event.stage_progress == Some(0.5) {
                halves.push(event.stage.unwrap());
            }
        }
    }
    assert_eq!(starts, KINDS);
    assert_eq!(halves, KINDS);
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_error_never_retries_or_uses_fallback_or_next_step() {
    // Madde 2: yanlışlıkla retryable verilse de girdi hatası kesindir.
    let queue = Arc::new(MemoryJobQueue::new());
    let primary = Fake::new(
        StageKind::Ingest,
        "yüz-yok",
        [Action::Fail(ErrorCode::NoFace, true)],
    );
    let backup = Fake::new(StageKind::Ingest, "yedek", []);
    let next = Fake::new(StageKind::Package, "sonraki", []);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&primary).with_fallback(backup.clone()), step(&next)],
        &GpuSemaphore::default(),
        config(),
    );
    failed(
        terminal(queue.as_ref(), &id).await,
        ErrorCode::NoFace,
        StageKind::Ingest,
    );
    assert_eq!((primary.count(), backup.count(), next.count()), (1, 0, 0));
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retryable_errors_use_three_attempts_but_nonretryable_uses_one() {
    // Madde 3: izin verilen her hata kodu aynı deneme sınırına uyar.
    for code in [
        ErrorCode::ModelUnavailable,
        ErrorCode::GpuUnavailable,
        ErrorCode::Timeout,
        ErrorCode::Internal,
    ] {
        for retryable in [true, false] {
            let queue = Arc::new(MemoryJobQueue::new());
            let stage = Fake::new(
                StageKind::Package,
                "deneme",
                [
                    Action::Fail(code, retryable),
                    Action::Fail(code, retryable),
                    Action::Ok,
                ],
            );
            let id = submit(queue.as_ref());
            let handle = spawn(
                &queue,
                vec![step(&stage)],
                &GpuSemaphore::default(),
                config(),
            );
            let status = terminal(queue.as_ref(), &id).await;
            if retryable {
                assert_eq!(status.state, JobState::Succeeded);
                assert_eq!(stage.count(), 3);
            } else {
                failed(status, code, StageKind::Package);
                assert_eq!(stage.count(), 1);
            }
            shutdown(handle).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_chain_preserves_prior_artifacts_order_and_last_error() {
    // Madde 4: bir/iki yedek, tükenme ve başarısız yerel çıktının yalıtılması.
    for (backups, succeeds) in [(1, true), (2, true), (2, false)] {
        let queue = Arc::new(MemoryJobQueue::new());
        let order = Arc::new(Mutex::new(Vec::new()));
        let ingest = Fake::new(StageKind::Ingest, "girdi", []);
        let mut stages = Vec::new();
        for index in 0..=backups {
            let action = if succeeds && index == backups {
                Action::Ok
            } else {
                Action::Fail(
                    if index == backups {
                        ErrorCode::ModelUnavailable
                    } else {
                        ErrorCode::GpuUnavailable
                    },
                    false,
                )
            };
            let mut stage = Fake::new(
                StageKind::Package,
                ["asıl", "yedek-1", "yedek-2"][index],
                [action],
            );
            let fake = Arc::get_mut(&mut stage).unwrap();
            fake.previous = Some(StageKind::Ingest);
            fake.order = Some(order.clone());
            stages.push(stage);
        }
        let mut package = step(&stages[0]);
        for backup in &stages[1..] {
            package = package.with_fallback(backup.clone());
        }
        let id = submit(queue.as_ref());
        let handle = spawn(
            &queue,
            vec![step(&ingest), package],
            &GpuSemaphore::default(),
            config(),
        );
        let status = terminal(queue.as_ref(), &id).await;
        if succeeds {
            assert_eq!(status.state, JobState::Succeeded);
        } else {
            let error = failed(status, ErrorCode::ModelUnavailable, StageKind::Package);
            assert_eq!(error.message, "yedek-2");
        }
        assert_eq!(
            *order.lock().unwrap(),
            ["asıl", "yedek-1", "yedek-2"][..=backups]
        );
        assert!(stages.iter().all(|s| s.count() == 1));
        shutdown(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_retries_move_to_fallback() {
    // Madde 3 ve 4: yinelenebilir hata deneme hakkını bitirince yedeğe geçilir.
    let queue = Arc::new(MemoryJobQueue::new());
    let failure = Action::Fail(ErrorCode::GpuUnavailable, true);
    let primary = Fake::new(StageKind::Package, "asıl", vec![failure; 3]);
    let backup = Fake::new(StageKind::Package, "yedek", []);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&primary).with_fallback(backup.clone())],
        &GpuSemaphore::default(),
        config(),
    );
    assert_eq!(
        terminal(queue.as_ref(), &id).await.state,
        JobState::Succeeded
    );
    assert_eq!((primary.count(), backup.count()), (3, 1));
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_timeouts_do_not_overflow() {
    // Süreleri "sınırsız" vermek worker'ı paniğe düşürüp işi `running` bırakmamalı.
    let queue = Arc::new(MemoryJobQueue::new());
    let stage = Fake::new(StageKind::Package, "paket", []);
    let mut p = policy();
    p.timeout = Duration::MAX;
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage).with_policy(p)],
        &GpuSemaphore::default(),
        WorkerConfig {
            job_timeout: Duration::MAX,
            ..config()
        },
    );
    assert_eq!(
        terminal(queue.as_ref(), &id).await.state,
        JobState::Succeeded
    );
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_result_fails_job_as_not_retryable() {
    // Kuyruğun reddettiği sonuç aynı girdiyle yine reddedileceği için yinelenmez.
    let queue = Arc::new(MemoryJobQueue::new());
    let stage = Fake::new(StageKind::Package, "paket", [Action::ForeignResult]);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage)],
        &GpuSemaphore::default(),
        config(),
    );
    let error = failed(
        terminal(queue.as_ref(), &id).await,
        ErrorCode::Internal,
        StageKind::Package,
    );
    assert!(!error.retryable);
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_queue_stores_success_and_failure() {
    // Ürünün kullanacağı kalıcı kuyrukta sonuç ve hata diske yazılıp geri okunur.
    let directory = tempfile::tempdir().unwrap();
    let open = || {
        let store = JobStore::open_with_key(directory.path(), &[6; 32]).unwrap();
        Arc::new(SqliteJobQueue::new(store))
    };
    let queue = open();
    let succeeding = submit(queue.as_ref());
    let failing = submit(queue.as_ref());
    let stage = Fake::new(
        StageKind::Package,
        "paket",
        [Action::Ok, Action::Fail(ErrorCode::NoFace, false)],
    );
    let handle = Worker::spawn(
        queue.clone(),
        Arc::new(Pipeline::new(vec![step(&stage)]).unwrap()),
        GpuSemaphore::default(),
        config(),
    );
    assert_eq!(
        terminal(queue.as_ref(), &succeeding).await.state,
        JobState::Succeeded
    );
    failed(
        terminal(queue.as_ref(), &failing).await,
        ErrorCode::NoFace,
        StageKind::Package,
    );
    shutdown(handle).await;
    drop(queue);
    let reopened = open();
    assert_eq!(
        reopened.status(&succeeding).unwrap().result,
        Some(geometry(&succeeding))
    );
    assert_eq!(reopened.result_glb(&succeeding).unwrap().as_ref(), GLB);
    failed(
        reopened.status(&failing).unwrap(),
        ErrorCode::NoFace,
        StageKind::Package,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn panic_uses_fallback_and_worker_survives_unhandled_panic() {
    // Madde 5: panik bir kez çalışır; aynı worker sonraki işi alır.
    for use_backup in [true, false] {
        let queue = Arc::new(MemoryJobQueue::new());
        let primary = Fake::new(StageKind::Package, "panik", [Action::Panic, Action::Ok]);
        let backup = Fake::new(StageKind::Package, "yedek", []);
        let mut package = step(&primary);
        if use_backup {
            package = package.with_fallback(backup.clone());
        }
        let first = submit(queue.as_ref());
        let second = submit(queue.as_ref());
        let handle = spawn(&queue, vec![package], &GpuSemaphore::default(), config());
        let status = terminal(queue.as_ref(), &first).await;
        if use_backup {
            assert_eq!(status.state, JobState::Succeeded);
        } else {
            assert!(!failed(status, ErrorCode::Internal, StageKind::Package).retryable);
        }
        assert_eq!(
            terminal(queue.as_ref(), &second).await.state,
            JobState::Succeeded
        );
        assert_eq!(primary.count(), 2);
        assert_eq!(backup.count(), usize::from(use_backup));
        shutdown(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cooperative_timeout_skips_retry_and_uses_fresh_token_for_fallback() {
    // Madde 6: toplam deneme hakkı olsa da zaman aşımındaki gerçekleme yinelenmez.
    // Madde 4: zaman aşımından sonra dönen Ok çıktısı da yedeğe sızamaz.
    for action in [Action::Cooperative, Action::CooperativeOk] {
        let queue = Arc::new(MemoryJobQueue::new());
        let primary = Fake::new(StageKind::Package, "işbirlikli", [action]);
        let backup = Fake::new(StageKind::Package, "yedek", []);
        let mut p = policy();
        p.timeout = Duration::from_millis(300);
        let id = submit(queue.as_ref());
        let handle = spawn(
            &queue,
            vec![step(&primary).with_policy(p).with_fallback(backup.clone())],
            &GpuSemaphore::default(),
            config(),
        );
        assert_eq!(
            terminal(queue.as_ref(), &id).await.state,
            JobState::Succeeded
        );
        assert_eq!((primary.count(), backup.count()), (1, 1));
        assert_eq!(primary.stopped.load(Ordering::SeqCst), 1);
        shutdown(handle).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn abandoned_gpu_stage_keeps_permit_while_same_worker_runs_next_job() {
    // Madde 7: terk edilen aşama beklerken worker yeni işi alabilmelidir.
    let queue = Arc::new(MemoryJobQueue::new());
    let gpu = GpuSemaphore::default();
    let gate = Gate::default();
    let _release = Release(gate.clone());
    let mut primary = Fake::new(
        StageKind::Package,
        "inatçı",
        [Action::Stubborn(gate.clone())],
    );
    Arc::get_mut(&mut primary).unwrap().gpu = Some(Arc::new(GpuUsage::default()));
    let backup = Fake::new(StageKind::Package, "yedek", []);
    let mut p = policy();
    p.timeout = Duration::from_millis(200);
    let mut cfg = config();
    cfg.stop_grace = Duration::from_millis(100);
    let first = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&primary).with_policy(p).with_fallback(backup.clone())],
        &gpu,
        cfg,
    );
    until(|| primary.count() == 1).await;
    assert_eq!(gpu.available(), 0);
    failed(
        terminal(queue.as_ref(), &first).await,
        ErrorCode::Timeout,
        StageKind::Package,
    );
    assert_eq!((primary.count(), backup.count()), (1, 0));
    assert_eq!(gpu.available(), 0);
    // Aynı worker sonraki işi alır; bu iş GPU izni beklerken iptal edilebilir.
    let second = submit(queue.as_ref());
    until(|| queue.status(&second).unwrap().stage == Some(StageKind::Package)).await;
    assert_eq!(queue.status(&second).unwrap().state, JobState::Running);
    assert_eq!(primary.count(), 1);
    queue.request_cancel(&second).unwrap();
    assert_eq!(
        terminal(queue.as_ref(), &second).await.state,
        JobState::Cancelled
    );
    assert_eq!(gpu.available(), 0);
    gate.release();
    until(|| gpu.available() == 1).await;
    assert_eq!(primary.finished.load(Ordering::SeqCst), 1);
    // Aynı worker üçüncü işi başarıyla bitirir; kuyruğa yeni worker eklenmez.
    let third = submit(queue.as_ref());
    assert_eq!(
        terminal(queue.as_ref(), &third).await.state,
        JobState::Succeeded
    );
    assert_eq!(primary.count(), 2);
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_deadline_includes_multiple_steps_and_never_falls_back() {
    // Madde 8: her aşama kendi sınırının altında, toplam süre iş sınırının üstünde.
    let queue = Arc::new(MemoryJobQueue::new());
    let ingest = Fake::new(
        StageKind::Ingest,
        "girdi",
        [Action::Delay(Duration::from_millis(250))],
    );
    let package = Fake::new(
        StageKind::Package,
        "paket",
        [Action::Delay(Duration::from_millis(450))],
    );
    let backup = Fake::new(StageKind::Package, "yedek", []);
    let mut cfg = config();
    cfg.job_timeout = Duration::from_millis(600);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&ingest), step(&package).with_fallback(backup.clone())],
        &GpuSemaphore::default(),
        cfg,
    );
    let error = failed(
        terminal(queue.as_ref(), &id).await,
        ErrorCode::Timeout,
        StageKind::Package,
    );
    assert_eq!(error.message, "İşin süresi doldu.");
    assert!(error.retryable);
    assert_eq!((ingest.count(), package.count(), backup.count()), (1, 1, 0));
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_during_cooperative_stage_is_terminal() {
    // Madde 9a: çalışan aşamanın işbirlikli belirteci durdurulur.
    let queue = Arc::new(MemoryJobQueue::new());
    let stage = Fake::new(StageKind::Package, "bekle", [Action::Cooperative]);
    let backup = Fake::new(StageKind::Package, "yedek", []);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage).with_fallback(backup.clone())],
        &GpuSemaphore::default(),
        config(),
    );
    until(|| stage.count() == 1).await;
    queue.request_cancel(&id).unwrap();
    assert_eq!(
        terminal(queue.as_ref(), &id).await.state,
        JobState::Cancelled
    );
    assert_eq!(stage.stopped.load(Ordering::SeqCst), 1);
    assert_eq!(backup.count(), 0);
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_while_waiting_for_gpu_never_calls_stage() {
    // Madde 9b: izin beklemesinden iptal edilen iş GPU çalıştırmaz.
    let queue = Arc::new(MemoryJobQueue::new());
    let gpu = GpuSemaphore::default();
    let held = gpu.acquire().await;
    let mut stage = Fake::new(StageKind::Package, "gpu", []);
    Arc::get_mut(&mut stage).unwrap().gpu = Some(Arc::new(GpuUsage::default()));
    let id = submit(queue.as_ref());
    let handle = spawn(&queue, vec![step(&stage)], &gpu, config());
    until(|| queue.status(&id).unwrap().stage == Some(StageKind::Package)).await;
    queue.request_cancel(&id).unwrap();
    assert_eq!(
        terminal(queue.as_ref(), &id).await.state,
        JobState::Cancelled
    );
    assert_eq!(stage.count(), 0);
    assert_eq!(gpu.available(), 0);
    drop(held);
    assert_eq!(gpu.available(), 1);
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_interrupts_retry_delay() {
    // Madde 9c: aşama döndükten sonra uzun yineleme beklemesi iptalle kesilir.
    let queue = Arc::new(MemoryJobQueue::new());
    let gpu = GpuSemaphore::default();
    let usage = Arc::new(GpuUsage::default());
    let mut stage = Fake::new(
        StageKind::Package,
        "yineleme",
        [Action::Fail(ErrorCode::GpuUnavailable, true)],
    );
    Arc::get_mut(&mut stage).unwrap().gpu = Some(usage);
    let backup = Fake::new(StageKind::Package, "yedek", []);
    let mut p = policy();
    p.retry_delay = Duration::from_secs(30);
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage).with_policy(p).with_fallback(backup.clone())],
        &gpu,
        config(),
    );
    until(|| stage.count() == 1 && gpu.available() == 1).await;
    queue.request_cancel(&id).unwrap();
    assert_eq!(
        terminal(queue.as_ref(), &id).await.state,
        JobState::Cancelled
    );
    assert_eq!((stage.count(), backup.count()), (1, 0));
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_discards_ok_from_stage_ignoring_token() {
    // Madde 9d: aşama iptali görmezden gelip Ok döndürse bile sonuç yayımlanmaz.
    let queue = Arc::new(MemoryJobQueue::new());
    let gate = Gate::default();
    let _release = Release(gate.clone());
    let stage = Fake::new(
        StageKind::Package,
        "inatçı",
        [Action::Stubborn(gate.clone())],
    );
    let id = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage)],
        &GpuSemaphore::default(),
        config(),
    );
    until(|| stage.count() == 1).await;
    queue.request_cancel(&id).unwrap();
    gate.release();
    let status = terminal(queue.as_ref(), &id).await;
    assert_eq!(status.state, JobState::Cancelled);
    assert!(status.result.is_none());
    assert_eq!(stage.finished.load(Ordering::SeqCst), 1);
    assert!(queue.result_glb(&id).is_err());
    shutdown(handle).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_workers_share_one_gpu_permit() {
    // Madde 10: ilk aşama kapıda tutulurken ikinci worker gerçekten işi alır.
    let queue = Arc::new(MemoryJobQueue::new());
    let gpu = GpuSemaphore::default();
    let first_gate = Gate::default();
    let second_gate = Gate::default();
    let _first_release = Release(first_gate.clone());
    let _second_release = Release(second_gate.clone());
    let usage = Arc::new(GpuUsage::default());
    let mut stage = Fake::new(
        StageKind::Ingest,
        "gpu",
        [
            Action::Stubborn(first_gate.clone()),
            Action::Stubborn(second_gate.clone()),
        ],
    );
    Arc::get_mut(&mut stage).unwrap().gpu = Some(usage.clone());
    let pipeline = Arc::new(Pipeline::new(vec![step(&stage), package()]).unwrap());
    let first = submit(queue.as_ref());
    let first_worker = Worker::spawn(queue.clone(), pipeline.clone(), gpu.clone(), config());
    until(|| stage.count() == 1).await;
    let second = submit(queue.as_ref());
    let second_worker = Worker::spawn(queue.clone(), pipeline, gpu.clone(), config());
    until(|| queue.status(&second).unwrap().stage == Some(StageKind::Ingest)).await;
    assert_eq!(stage.count(), 1);
    assert_eq!(gpu.available(), 0);
    first_gate.release();
    until(|| stage.count() == 2).await;
    assert_eq!(
        terminal(queue.as_ref(), &first).await.state,
        JobState::Succeeded
    );
    assert_eq!(gpu.available(), 0);
    second_gate.release();
    assert_eq!(
        terminal(queue.as_ref(), &second).await.state,
        JobState::Succeeded
    );
    assert_eq!(usage.maximum.load(Ordering::SeqCst), 1);
    assert_eq!(gpu.available(), 1);
    shutdown(first_worker).await;
    shutdown(second_worker).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_fails_active_job_leaves_next_queued_and_wakes_idle_worker() {
    // Madde 11: kapanış hem çalışan aşamayı hem boş kuyruk beklemesini keser.
    let queue = Arc::new(MemoryJobQueue::new());
    let stage = Fake::new(StageKind::Package, "bekle", [Action::Cooperative]);
    let first = submit(queue.as_ref());
    let second = submit(queue.as_ref());
    let handle = spawn(
        &queue,
        vec![step(&stage)],
        &GpuSemaphore::default(),
        config(),
    );
    until(|| stage.count() == 1).await;
    shutdown(handle).await;
    let error = failed(
        queue.status(&first).unwrap(),
        ErrorCode::Internal,
        StageKind::Package,
    );
    assert!(error.retryable);
    assert_eq!(error.message, "Uygulama kapatıldığı için iş yarıda kaldı.");
    assert_eq!(queue.status(&second).unwrap().state, JobState::Queued);
    assert_eq!(stage.count(), 1);
    let empty = Arc::new(MemoryJobQueue::new());
    let handle = spawn(
        &empty,
        vec![package()],
        &GpuSemaphore::default(),
        WorkerConfig {
            poll_interval: Duration::from_secs(30),
            ..config()
        },
    );
    tokio::task::yield_now().await;
    tokio::time::timeout(Duration::from_secs(1), handle.shutdown())
        .await
        .expect("Boş worker hemen kapanmalı.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipeline_rejects_every_invalid_configuration() {
    // Madde 12: tüm PipelineError türleri ve sıra tekrarının iki biçimi.
    let ingest = Fake::new(StageKind::Ingest, "girdi", []);
    let perceive = Fake::new(StageKind::Perceive, "algı", []);
    let mut no_attempts = policy();
    no_attempts.max_attempts = 0;
    let mut no_timeout = policy();
    no_timeout.timeout = Duration::ZERO;
    let cases = [
        (vec![], PipelineError::Empty),
        (
            vec![package().with_policy(no_attempts)],
            PipelineError::ZeroAttempts,
        ),
        (
            vec![package().with_policy(no_timeout)],
            PipelineError::ZeroTimeout,
        ),
        (
            vec![package().with_fallback(ingest.clone())],
            PipelineError::FallbackKindMismatch,
        ),
        (
            vec![step(&perceive), step(&ingest), package()],
            PipelineError::InvalidOrder,
        ),
        (
            vec![step(&ingest), step(&ingest), package()],
            PipelineError::InvalidOrder,
        ),
        (vec![step(&ingest)], PipelineError::MissingPackage),
    ];
    for (steps, expected) in cases {
        assert_eq!(Pipeline::new(steps).err(), Some(expected));
    }
    assert!(Pipeline::new(vec![package()]).is_ok());
    assert!(Pipeline::new(vec![step(&ingest), package()]).is_ok());
}
