//! Bellek içi kuyruğun kamu API'sini sentetik verilerle doğrular.

use std::{
    collections::HashSet,
    sync::{Arc, Barrier},
    task::{Context, Poll, Waker},
    time::Duration,
};

use naso_contracts::{
    ContractError, ErrorCode, ErrorInfo, GEOMETRY_SCHEMA_VERSION, GeometryResult,
    JOB_SCHEMA_VERSION, JobId, JobRequest, JobState, JobStatusResponse, MediaInput, MediaKind,
    NoseMeasurements, ProgressEvent, QualityMode, ScaleInfo, ScaleSource, StageKind,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, QueueError, QueueLimits, Subscription};
use tokio::{
    sync::{broadcast, oneshot},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(2);

// Tüm girdiler yapaydır; gerçek hasta veya dosya verisi kullanılmaz.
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

fn geometry(job_id: &JobId) -> GeometryResult {
    let result = GeometryResult {
        schema_version: GEOMETRY_SCHEMA_VERSION,
        job_id: job_id.clone(),
        template_hash: "sentetik".into(),
        glb_file_id: "glb-1".into(),
        rig_file_id: "rig-1".into(),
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

fn error_info() -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Internal,
        message: "Sentetik işlem hatası.".into(),
        stage: Some(StageKind::Fit),
        file_id: None,
        view: None,
        retryable: false,
    }
}

// Başarılı her durum yanıtı tek kapıdan geçerek doğrulanır.
fn checked(response: Result<JobStatusResponse, QueueError>) -> JobStatusResponse {
    let status = response.unwrap();
    status.validate().unwrap();
    status
}

fn submit(queue: &MemoryJobQueue) -> JobId {
    checked(queue.submit(request())).job_id
}

fn subscribe(queue: &MemoryJobQueue, job_id: &JobId) -> Subscription {
    let subscription = queue.subscribe(job_id).unwrap();
    subscription.snapshot.validate().unwrap();
    assert_eq!(&subscription.snapshot.job_id, job_id);
    subscription
}

async fn event(receiver: &mut broadcast::Receiver<ProgressEvent>) -> ProgressEvent {
    let event = timeout(WAIT, receiver.recv()).await.unwrap().unwrap();
    event.validate().unwrap();
    event
}

async fn closed(receiver: &mut broadcast::Receiver<ProgressEvent>) {
    assert_eq!(
        timeout(WAIT, receiver.recv()).await.unwrap(),
        Err(broadcast::error::RecvError::Closed)
    );
}

fn assert_event(event: &ProgressEvent, status: &JobStatusResponse) {
    event.validate().unwrap();
    status.validate().unwrap();
    assert_eq!(event.schema_version, status.schema_version);
    assert_eq!(event.job_id, status.job_id);
    assert_eq!(event.state, status.state);
    assert_eq!(event.stage, status.stage);
    assert_eq!(event.stage_progress, status.stage_progress);
    assert_eq!(event.error, status.error);
}

#[test]
fn submit_creates_queued_job_with_unique_random_ids() {
    // Yeni işlerin kimlikleri farklı, başlangıç alanları boştur.
    let queue = MemoryJobQueue::new();
    let first = checked(queue.submit(request()));
    let second = checked(queue.submit(request()));
    assert_ne!(first.job_id, second.job_id);
    for status in [first, second] {
        assert_eq!(status.job_id.0.len(), 36);
        assert_eq!(status.schema_version, JOB_SCHEMA_VERSION);
        assert_eq!(status.state, JobState::Queued);
        assert_eq!(status.stage, None);
        assert_eq!(status.stage_progress, None);
        assert_eq!(status.error, None);
        assert_eq!(status.result, None);
        assert_eq!(checked(queue.status(&status.job_id)), status);
    }
    assert_eq!(QueueLimits::default().max_pending, 32);
    assert_eq!(QueueLimits::default().max_finished, 128);
}

#[test]
fn submit_rejects_invalid_requests() {
    // Hatalı istekler sınırlı kuyrukta yer tüketmemelidir.
    let queue = MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 1,
        max_finished: 1,
    });
    let mut empty_media = request();
    empty_media.media.clear();
    let mut wrong_version = request();
    wrong_version.schema_version = JOB_SCHEMA_VERSION + 1;
    let mut empty_file_id = request();
    empty_file_id.media[0].file_id.clear();
    for invalid in [empty_media, wrong_version, empty_file_id] {
        let expected = invalid.validate().unwrap_err();
        assert_eq!(
            queue.submit(invalid),
            Err(QueueError::InvalidRequest(expected))
        );
        assert!(queue.try_claim().is_none());
    }
    let job_id = submit(&queue);
    assert_eq!(queue.submit(request()), Err(QueueError::Full));
    assert_eq!(queue.try_claim().unwrap().job_id, job_id);
    assert!(queue.try_claim().is_none());
}

#[test]
fn jobs_are_claimed_in_fifo_order_and_become_running() {
    // Alım sırası gönderim sırasıdır; istek ve belirteç korunur.
    let queue = MemoryJobQueue::default();
    let ids: Vec<_> = (0..3).map(|_| submit(&queue)).collect();
    for job_id in ids {
        let claimed = queue.try_claim().unwrap();
        assert_eq!(claimed.job_id, job_id);
        assert_eq!(claimed.request, request());
        assert!(!claimed.cancel.is_stopped());
        let status = checked(queue.status(&job_id));
        assert_eq!(status.state, JobState::Running);
        assert_eq!(status.stage, None);
        assert_eq!(status.stage_progress, None);
        assert_eq!(status.error, None);
        assert_eq!(status.result, None);
    }
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn progress_updates_status_and_publishes_events() {
    // Sonlu ilerleme kırpılır; NaN ve sonsuzluk durum ya da olay üretmez.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    let mut updates = subscribe(&queue, &job_id).updates.unwrap();
    queue.try_claim().unwrap();
    assert_event(&event(&mut updates).await, &checked(queue.status(&job_id)));
    for (progress, expected) in [(0.25, 0.25), (1.7, 1.0), (-0.5, 0.0)] {
        queue
            .report_progress(&job_id, StageKind::Fit, progress, Some("İşleniyor.".into()))
            .unwrap();
        let status = checked(queue.status(&job_id));
        assert_eq!(status.stage, Some(StageKind::Fit));
        assert_eq!(status.stage_progress, Some(expected));
        let update = event(&mut updates).await;
        assert_event(&update, &status);
        assert_eq!(update.message.as_deref(), Some("İşleniyor."));
    }
    let before = checked(queue.status(&job_id));
    for progress in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        queue
            .report_progress(&job_id, StageKind::Package, progress, None)
            .unwrap();
        assert_eq!(checked(queue.status(&job_id)), before);
        assert_eq!(
            updates.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        );
    }
}

#[tokio::test]
async fn complete_publishes_result_and_glb_and_closes_stream() {
    // Başarı sonucu ve baytları saklar, son olayı yayımlayıp akışı kapatır.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    queue.try_claim().unwrap();
    queue
        .report_progress(&job_id, StageKind::Package, 0.5, None)
        .unwrap();
    let mut updates = subscribe(&queue, &job_id).updates.unwrap();
    let result = geometry(&job_id);
    let glb = vec![0, 1, 2, 255];
    queue
        .complete(&job_id, result.clone(), glb.clone())
        .unwrap();
    let status = checked(queue.status(&job_id));
    assert_eq!(status.state, JobState::Succeeded);
    assert_eq!(status.stage, Some(StageKind::Package));
    assert_eq!(status.stage_progress, Some(1.0));
    assert_eq!(status.result, Some(result.clone()));
    assert_eq!(status.error, None);
    assert_eq!(queue.result_glb(&job_id).unwrap().as_ref(), glb.as_slice());
    assert_event(&event(&mut updates).await, &status);
    closed(&mut updates).await;
    assert_eq!(
        queue.complete(&job_id, result, vec![]),
        Err(QueueError::InvalidState {
            state: JobState::Succeeded,
        })
    );
    assert_eq!(checked(queue.status(&job_id)), status);
}

#[test]
fn complete_rejects_foreign_job_id_and_keeps_job_running() {
    // Yabancı kimlik ve geçersiz geometri çalışan işi değiştirmez.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    queue.try_claim().unwrap();
    let before = checked(queue.status(&job_id));
    let foreign = geometry(&JobId("baska-is".into()));
    assert_eq!(
        queue.complete(&job_id, foreign, vec![]),
        Err(QueueError::InvalidRequest(ContractError::InvalidValue(
            "result.job_id".into()
        )))
    );
    assert_eq!(checked(queue.status(&job_id)), before);
    let mut invalid = geometry(&job_id);
    invalid.scale.factor = 0.0;
    let expected = invalid.validate().unwrap_err();
    assert_eq!(
        queue.complete(&job_id, invalid, vec![]),
        Err(QueueError::InvalidRequest(expected))
    );
    assert_eq!(checked(queue.status(&job_id)), before);
    assert_eq!(queue.result_glb(&job_id), Err(QueueError::ResultNotReady));
    queue.complete(&job_id, geometry(&job_id), vec![7]).unwrap();
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Succeeded);
}

#[tokio::test]
async fn fail_sets_error_and_blocks_glb() {
    // Başarısızlık aşama ve ilerlemeyi korur, hatayı son olaya taşır.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    queue.try_claim().unwrap();
    queue
        .report_progress(&job_id, StageKind::Fit, 0.25, None)
        .unwrap();
    let mut updates = subscribe(&queue, &job_id).updates.unwrap();
    let error = error_info();
    queue.fail(&job_id, error.clone()).unwrap();
    let status = checked(queue.status(&job_id));
    assert_eq!(status.state, JobState::Failed);
    assert_eq!(status.stage, Some(StageKind::Fit));
    assert_eq!(status.stage_progress, Some(0.25));
    assert_eq!(status.error, Some(error));
    assert_eq!(status.result, None);
    assert_eq!(
        queue.result_glb(&job_id),
        Err(QueueError::InvalidState {
            state: JobState::Failed,
        })
    );
    assert_event(&event(&mut updates).await, &status);
    closed(&mut updates).await;
}

#[test]
fn result_glb_before_completion_is_not_ready() {
    // Kuyruktaki ve çalışan işler henüz GLB sunmaz.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    assert_eq!(queue.result_glb(&job_id), Err(QueueError::ResultNotReady));
    queue.try_claim().unwrap();
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Running);
    assert_eq!(queue.result_glb(&job_id), Err(QueueError::ResultNotReady));
}

#[tokio::test]
async fn cancel_queued_job_is_immediate_and_never_claimed() {
    // Bekleyen iş hemen iptal edilir; sıradaki geçerli işi engellemez.
    let queue = MemoryJobQueue::new();
    let cancelled = submit(&queue);
    let next = submit(&queue);
    let mut updates = subscribe(&queue, &cancelled).updates.unwrap();
    let status = checked(queue.request_cancel(&cancelled));
    assert_eq!(status.state, JobState::Cancelled);
    assert_eq!(status.stage, None);
    assert_eq!(status.stage_progress, None);
    assert_eq!(status.error, None);
    assert_eq!(status.result, None);
    assert_eq!(checked(queue.status(&cancelled)), status);
    assert_event(&event(&mut updates).await, &status);
    closed(&mut updates).await;
    assert_eq!(queue.try_claim().unwrap().job_id, next);
    assert!(queue.try_claim().is_none());
    assert_eq!(
        queue.result_glb(&cancelled),
        Err(QueueError::InvalidState {
            state: JobState::Cancelled,
        })
    );
}

#[tokio::test]
async fn cancel_running_job_trips_token_then_runner_marks_cancelled() {
    // İptal isteği belirteci durdurur; son geçişi worker yapar.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    let claimed = queue.try_claim().unwrap();
    assert!(!claimed.cancel.is_stopped());
    queue
        .report_progress(&job_id, StageKind::Refine, 0.5, None)
        .unwrap();
    let mut updates = subscribe(&queue, &job_id).updates.unwrap();
    let before = checked(queue.status(&job_id));
    for _ in 0..2 {
        assert_eq!(checked(queue.request_cancel(&job_id)), before);
        assert!(claimed.cancel.is_stopped());
        assert_eq!(checked(queue.status(&job_id)), before);
    }
    queue.mark_cancelled(&job_id).unwrap();
    let status = checked(queue.status(&job_id));
    assert_eq!(status.state, JobState::Cancelled);
    assert_eq!(status.stage, Some(StageKind::Refine));
    assert_eq!(status.stage_progress, Some(0.5));
    assert_eq!(status.error, None);
    assert_eq!(status.result, None);
    assert_event(&event(&mut updates).await, &status);
    closed(&mut updates).await;
}

#[test]
fn cancel_terminal_job_is_invalid_state() {
    // Üç terminal durum da sonraki iptal isteklerini reddeder.
    let queue = MemoryJobQueue::new();
    for state in [JobState::Succeeded, JobState::Failed, JobState::Cancelled] {
        let job_id = submit(&queue);
        queue.try_claim().unwrap();
        match state {
            JobState::Succeeded => queue.complete(&job_id, geometry(&job_id), vec![]).unwrap(),
            JobState::Failed => queue.fail(&job_id, error_info()).unwrap(),
            JobState::Cancelled => queue.mark_cancelled(&job_id).unwrap(),
            _ => unreachable!("Yalnız terminal durumlar sınanır."),
        }
        let before = checked(queue.status(&job_id));
        assert_eq!(before.state, state);
        assert_eq!(
            queue.request_cancel(&job_id),
            Err(QueueError::InvalidState { state })
        );
        assert_eq!(checked(queue.status(&job_id)), before);
    }
}

#[test]
fn invalid_transitions_are_rejected() {
    // Worker geçişleri yalnız Running durumunda kabul edilir.
    let queue = MemoryJobQueue::new();
    for state in [
        JobState::Queued,
        JobState::Succeeded,
        JobState::Failed,
        JobState::Cancelled,
    ] {
        let job_id = submit(&queue);
        if state != JobState::Queued {
            queue.try_claim().unwrap();
            match state {
                JobState::Succeeded => {
                    queue.complete(&job_id, geometry(&job_id), vec![]).unwrap();
                }
                JobState::Failed => queue.fail(&job_id, error_info()).unwrap(),
                JobState::Cancelled => queue.mark_cancelled(&job_id).unwrap(),
                _ => unreachable!("Bu dal yalnız terminal durumlar içindir."),
            }
        }
        let before = checked(queue.status(&job_id));
        assert_eq!(before.state, state);
        let expected = Err(QueueError::InvalidState { state });
        assert_eq!(
            queue.report_progress(&job_id, StageKind::Fit, 0.5, None),
            expected
        );
        assert_eq!(queue.complete(&job_id, geometry(&job_id), vec![]), expected);
        assert_eq!(queue.fail(&job_id, error_info()), expected);
        assert_eq!(queue.mark_cancelled(&job_id), expected);
        assert_eq!(checked(queue.status(&job_id)), before);
        if state == JobState::Queued {
            checked(queue.request_cancel(&job_id));
        }
    }
}

#[tokio::test]
async fn subscribe_snapshot_is_current_and_updates_follow() {
    // Snapshot geçmişi yinelemez; sonraki olaylar sıralı ve tektir.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    queue.try_claim().unwrap();
    queue
        .report_progress(&job_id, StageKind::Fit, 0.25, None)
        .unwrap();
    let subscription = subscribe(&queue, &job_id);
    assert_event(&subscription.snapshot, &checked(queue.status(&job_id)));
    let mut updates = subscription.updates.unwrap();
    assert_eq!(
        updates.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    );
    for (stage, progress) in [(StageKind::Refine, 0.5), (StageKind::Package, 0.75)] {
        queue
            .report_progress(&job_id, stage, progress, None)
            .unwrap();
    }
    queue.complete(&job_id, geometry(&job_id), vec![]).unwrap();
    for (stage, progress) in [(StageKind::Refine, 0.5), (StageKind::Package, 0.75)] {
        let update = event(&mut updates).await;
        assert_eq!(update.job_id, job_id);
        assert_eq!(update.state, JobState::Running);
        assert_eq!(update.stage, Some(stage));
        assert_eq!(update.stage_progress, Some(progress));
    }
    let status = checked(queue.status(&job_id));
    assert_event(&event(&mut updates).await, &status);
    closed(&mut updates).await;
    let terminal = subscribe(&queue, &job_id);
    assert_event(&terminal.snapshot, &status);
    assert!(terminal.updates.is_none());
}

#[test]
fn unknown_job_ids_are_not_found() {
    // Bilinmeyen kimlik tüm istemci ve worker işlemlerinde aynı hatayı verir.
    let queue = MemoryJobQueue::new();
    let job_id = JobId("olmayan-is".into());
    assert_eq!(queue.status(&job_id), Err(QueueError::NotFound));
    assert!(matches!(
        queue.subscribe(&job_id),
        Err(QueueError::NotFound)
    ));
    assert_eq!(queue.result_glb(&job_id), Err(QueueError::NotFound));
    assert_eq!(queue.request_cancel(&job_id), Err(QueueError::NotFound));
    assert_eq!(
        queue.report_progress(&job_id, StageKind::Fit, 0.5, None),
        Err(QueueError::NotFound)
    );
    assert_eq!(
        queue.complete(&job_id, geometry(&job_id), vec![]),
        Err(QueueError::NotFound)
    );
    assert_eq!(queue.fail(&job_id, error_info()), Err(QueueError::NotFound));
    assert_eq!(queue.mark_cancelled(&job_id), Err(QueueError::NotFound));
}

#[test]
fn pending_limit_rejects_with_full() {
    // Running işler de sınırı tüketir; terminal geçiş yeni yer açar.
    let queue = MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 2,
        max_finished: 4,
    });
    let first = submit(&queue);
    let second = submit(&queue);
    assert_eq!(queue.submit(request()), Err(QueueError::Full));
    assert_eq!(queue.try_claim().unwrap().job_id, first);
    assert_eq!(queue.submit(request()), Err(QueueError::Full));
    queue.complete(&first, geometry(&first), vec![]).unwrap();
    assert_eq!(checked(queue.status(&first)).state, JobState::Succeeded);
    let third = submit(&queue);
    assert_eq!(queue.submit(request()), Err(QueueError::Full));
    assert_eq!(queue.try_claim().unwrap().job_id, second);
    assert_eq!(queue.try_claim().unwrap().job_id, third);
}

#[test]
fn finished_jobs_are_evicted_oldest_first() {
    // Saklama sırası gönderime değil bitişe bağlıdır; eski GLB de silinir.
    let queue = MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 3,
        max_finished: 1,
    });
    let first_submitted = submit(&queue);
    let second_submitted = submit(&queue);
    let pending = submit(&queue);
    assert_eq!(queue.try_claim().unwrap().job_id, first_submitted);
    assert_eq!(queue.try_claim().unwrap().job_id, second_submitted);
    queue
        .complete(&second_submitted, geometry(&second_submitted), vec![2])
        .unwrap();
    assert_eq!(
        checked(queue.status(&second_submitted)).state,
        JobState::Succeeded
    );
    queue
        .complete(&first_submitted, geometry(&first_submitted), vec![1])
        .unwrap();
    assert_eq!(queue.status(&second_submitted), Err(QueueError::NotFound));
    assert_eq!(
        queue.result_glb(&second_submitted),
        Err(QueueError::NotFound)
    );
    assert!(matches!(
        queue.subscribe(&second_submitted),
        Err(QueueError::NotFound)
    ));
    let retained = checked(queue.status(&first_submitted));
    assert_eq!(retained.state, JobState::Succeeded);
    assert_eq!(retained.result, Some(geometry(&first_submitted)));
    assert_eq!(queue.result_glb(&first_submitted).unwrap().as_ref(), &[1]);
    assert_eq!(checked(queue.status(&pending)).state, JobState::Queued);
    assert_eq!(queue.try_claim().unwrap().job_id, pending);
}

#[tokio::test]
async fn next_job_wakes_waiting_runner() {
    // El sıkışma, submit öncesinde worker'ın gerçekten beklediğini kanıtlar.
    let queue = Arc::new(MemoryJobQueue::new());
    let worker_queue = Arc::clone(&queue);
    let (waiting_tx, waiting_rx) = oneshot::channel();
    let worker = tokio::spawn(async move {
        let mut next = worker_queue.next_job();
        let mut waiting_tx = Some(waiting_tx);
        std::future::poll_fn(|cx| {
            let result = next.as_mut().poll(cx);
            if result.is_pending()
                && let Some(sender) = waiting_tx.take()
            {
                sender.send(()).unwrap();
            }
            result
        })
        .await
    });
    timeout(WAIT, waiting_rx).await.unwrap().unwrap();
    let job_id = submit(&queue);
    let claimed = timeout(WAIT, worker).await.unwrap().unwrap();
    assert_eq!(claimed.job_id, job_id);
    assert_eq!(claimed.request, request());
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Running);
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn next_job_returns_already_queued_job_immediately() {
    // Hazır iş ilk poll çağrısında alınır, uyandırma beklenmez.
    let queue = MemoryJobQueue::new();
    let job_id = submit(&queue);
    let mut next = queue.next_job();
    let mut context = Context::from_waker(Waker::noop());
    let claimed = match next.as_mut().poll(&mut context) {
        Poll::Ready(claimed) => claimed,
        Poll::Pending => panic!("Kuyruktaki iş ilk yoklamada alınmalıdır."),
    };
    assert_eq!(claimed.job_id, job_id);
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Running);
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn dropped_next_job_future_loses_no_job() {
    // Bekleyen gelecek uyandırıldıktan sonra bırakılsa bile iş kuyrukta kalır.
    let queue = MemoryJobQueue::new();
    let mut next = queue.next_job();
    let mut context = Context::from_waker(Waker::noop());
    assert!(next.as_mut().poll(&mut context).is_pending());
    let job_id = submit(&queue);
    drop(next);
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Queued);
    assert_eq!(queue.try_claim().unwrap().job_id, job_id);
    assert_eq!(checked(queue.status(&job_id)).state, JobState::Running);
    assert!(queue.try_claim().is_none());

    // İş gelmeden bırakılan gelecek de sonraki bekleyişi bozmamalıdır.
    let mut next = queue.next_job();
    assert!(next.as_mut().poll(&mut context).is_pending());
    drop(next);
    let second = submit(&queue);
    let claimed = timeout(WAIT, queue.next_job()).await.unwrap();
    assert_eq!(claimed.job_id, second);
    assert_eq!(checked(queue.status(&second)).state, JobState::Running);
}

#[tokio::test]
async fn concurrent_submit_and_claim_deliver_each_job_once() {
    // Dört üretici iş parçacığı ve dört tüketici aynı kuyruğu paylaşır.
    let queue = Arc::new(MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 32,
        max_finished: 32,
    }));
    let mut consumers = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        consumers.push(tokio::spawn(async move {
            let mut ids = Vec::new();
            for _ in 0..8 {
                let claimed = timeout(WAIT, queue.next_job()).await.unwrap();
                assert_eq!(claimed.request, request());
                assert!(!claimed.cancel.is_stopped());
                let status = checked(queue.status(&claimed.job_id));
                assert_eq!(status.state, JobState::Running);
                ids.push(claimed.job_id);
            }
            ids
        }));
    }

    let barrier = Arc::new(Barrier::new(4));
    let mut producers = Vec::new();
    let mut receipts = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        let barrier = Arc::clone(&barrier);
        let (sender, receiver) = oneshot::channel();
        receipts.push(receiver);
        producers.push(std::thread::spawn(move || {
            barrier.wait();
            let ids: Vec<_> = (0..8).map(|_| submit(&queue)).collect();
            sender.send(ids).unwrap();
        }));
    }

    let mut submitted = HashSet::new();
    for receipt in receipts {
        for job_id in timeout(WAIT, receipt).await.unwrap().unwrap() {
            assert!(submitted.insert(job_id));
        }
    }
    for producer in producers {
        producer.join().unwrap();
    }
    let mut claimed = HashSet::new();
    for consumer in consumers {
        for job_id in timeout(WAIT, consumer).await.unwrap().unwrap() {
            assert!(claimed.insert(job_id), "Bir iş birden fazla kez alındı.");
        }
    }
    assert_eq!(submitted.len(), 32);
    assert_eq!(claimed, submitted);
    assert!(queue.try_claim().is_none());
}
