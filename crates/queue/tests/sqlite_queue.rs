//! Kalıcı kuyruğun kesintiden sonra açılışı ve canlı iş olayları.

use naso_contracts::{
    ErrorCode, ErrorInfo, JOB_SCHEMA_VERSION, JobRequest, JobState, MediaInput, MediaKind,
    QualityMode, StageKind,
};
use naso_queue::{JobQueue, JobWorkSource, QueueError, SqliteJobQueue};
use naso_store::JobStore;

fn request(file_id: &str) -> JobRequest {
    JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: file_id.into(),
            kind: MediaKind::Photo,
            view: None,
        }],
    }
}

#[test]
fn interrupted_jobs_retain_fifo_order_and_cancel_intent() {
    let directory = tempfile::tempdir().unwrap();
    let open = || {
        SqliteJobQueue::with_max_pending(
            JobStore::open_with_key(directory.path(), &[43; 32]).unwrap(),
            3,
        )
    };
    let queue = open();
    let interrupted = queue.submit(request("sentetik-yarim")).unwrap().job_id;
    let cancelling = queue.submit(request("sentetik-iptal")).unwrap().job_id;
    let waiting = queue.submit(request("sentetik-bekleyen")).unwrap().job_id;
    assert_eq!(queue.try_claim().unwrap().job_id, interrupted);
    assert_eq!(
        queue.submit(request("sentetik-sinir")),
        Err(QueueError::Full)
    );
    let cancelled = queue.try_claim().unwrap();
    assert_eq!(cancelled.job_id, cancelling);
    assert_eq!(
        queue.request_cancel(&cancelling).unwrap().state,
        JobState::Running
    );
    assert!(cancelled.cancel.is_stopped());
    queue
        .report_progress(&cancelling, StageKind::Fit, 0.25, None)
        .unwrap();
    queue
        .report_progress(&interrupted, StageKind::Fit, 0.5, None)
        .unwrap();
    drop(queue);

    let queue = open();
    let status = queue.status(&interrupted).unwrap();
    assert_eq!(status.state, JobState::Queued);
    assert_eq!(status.stage, None);
    assert_eq!(status.stage_progress, None);
    assert_eq!(
        queue.status(&cancelling).unwrap().state,
        JobState::Cancelled
    );
    assert!(queue.subscribe(&cancelling).unwrap().updates.is_none());
    let claimed = queue.try_claim().unwrap();
    assert_eq!(claimed.job_id, interrupted);
    assert_eq!(claimed.request, request("sentetik-yarim"));
    assert!(!claimed.cancel.is_stopped());
    assert_eq!(queue.try_claim().unwrap().job_id, waiting);
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn subscription_observes_committed_progress_and_failure() {
    let directory = tempfile::tempdir().unwrap();
    let open =
        || SqliteJobQueue::new(JobStore::open_with_key(directory.path(), &[44; 32]).unwrap());
    let queue = open();
    let job_id = queue.submit(request("sentetik-olaylar")).unwrap().job_id;
    let subscription = queue.subscribe(&job_id).unwrap();
    assert_eq!(subscription.snapshot.state, JobState::Queued);
    let mut events = subscription.updates.unwrap();

    assert_eq!(queue.next_job().await.job_id, job_id);
    assert_eq!(events.try_recv().unwrap().state, JobState::Running);
    queue
        .report_progress(&job_id, StageKind::Fit, 0.4, Some("Sentetik adım".into()))
        .unwrap();
    let progress = events.try_recv().unwrap();
    assert_eq!(
        progress.stage_progress,
        queue.status(&job_id).unwrap().stage_progress
    );
    let error = ErrorInfo {
        code: ErrorCode::Internal,
        message: "Sentetik hata".into(),
        stage: Some(StageKind::Fit),
        file_id: None,
        view: None,
        retryable: true,
    };
    queue.fail(&job_id, error.clone()).unwrap();
    assert_eq!(events.try_recv().unwrap().error, Some(error.clone()));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Closed)
    ));
    drop(queue);

    let queue = open();
    assert_eq!(queue.status(&job_id).unwrap().error, Some(error));
    assert_eq!(
        queue.result_glb(&job_id),
        Err(QueueError::InvalidState {
            state: JobState::Failed
        })
    );
}

#[test]
fn deleting_terminal_jobs_preserves_active_queue_rules() {
    let directory = tempfile::tempdir().unwrap();
    let queue = SqliteJobQueue::new(JobStore::open_with_key(directory.path(), &[45; 32]).unwrap());
    let missing = naso_contracts::JobId("sentetik-bilinmeyen".into());
    assert!(!queue.delete(&missing).unwrap());
    let id = queue.submit(request("sentetik-silme")).unwrap().job_id;
    assert_eq!(
        queue.delete(&id),
        Err(QueueError::InvalidState {
            state: JobState::Queued
        })
    );
    assert_eq!(queue.try_claim().unwrap().job_id, id);
    assert_eq!(
        queue.delete(&id),
        Err(QueueError::InvalidState {
            state: JobState::Running
        })
    );
    queue.mark_cancelled(&id).unwrap();
    assert!(queue.delete(&id).unwrap());
    assert!(!queue.delete(&id).unwrap());
    assert_eq!(queue.status(&id), Err(QueueError::NotFound));
    assert!(matches!(queue.subscribe(&id), Err(QueueError::NotFound)));
    assert_eq!(queue.result_glb(&id), Err(QueueError::NotFound));

    let id = queue
        .submit(request("sentetik-bekleyen-iptal"))
        .unwrap()
        .job_id;
    queue.request_cancel(&id).unwrap();
    assert!(queue.delete(&id).unwrap());
    assert!(queue.try_claim().is_none());
}
