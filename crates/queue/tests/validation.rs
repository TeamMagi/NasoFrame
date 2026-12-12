//! Çekim doğrulamasının kuyruk yaşam döngüsü boyunca saklanması.

use naso_contracts::{
    CAPTURE_SCHEMA_VERSION, CaptureValidation, ErrorCode, ErrorInfo, GEOMETRY_SCHEMA_VERSION,
    GeometryResult, IssueCode, JOB_SCHEMA_VERSION, JobId, JobRequest, JobState, MediaInput,
    MediaKind, NoseMeasurements, QualityMode, ScaleInfo, ScaleSource, Severity, ValidationIssue,
    ViewLabel,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, QueueError, SqliteJobQueue};
use naso_store::JobStore;

fn request() -> JobRequest {
    JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: "sentetik-dosya".into(),
            kind: MediaKind::Photo,
            view: Some(ViewLabel::Front),
        }],
    }
}

fn validation() -> CaptureValidation {
    CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: vec![],
        issues: vec![ValidationIssue {
            code: IssueCode::MissingRequiredView,
            severity: Severity::Blocking,
            message: "Sentetik görünüm eksik.".into(),
            view: Some(ViewLabel::Basal),
            file_id: None,
        }],
    }
}

fn error() -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::MissingView,
        message: "Sentetik görünüm eksik.".into(),
        stage: None,
        file_id: None,
        view: Some(ViewLabel::Basal),
        retryable: false,
    }
}

fn geometry(id: &JobId) -> GeometryResult {
    GeometryResult {
        schema_version: GEOMETRY_SCHEMA_VERSION,
        job_id: id.clone(),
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
    }
}

fn finish<Q: JobQueue + JobWorkSource>(queue: &Q, id: &JobId, state: JobState) {
    match state {
        JobState::Succeeded => queue.complete(id, geometry(id), vec![1]).unwrap(),
        JobState::Failed => queue.fail(id, error()).unwrap(),
        JobState::Cancelled => queue.mark_cancelled(id).unwrap(),
        _ => unreachable!("Yalnız terminal durumlar sınanır."),
    }
}

fn check_rules<Q: JobQueue + JobWorkSource>(queue: &Q) {
    let missing = JobId("sentetik-olmayan".into());
    assert_eq!(queue.validation(&missing), Err(QueueError::NotFound));
    assert_eq!(
        queue.report_validation(&missing, validation()),
        Err(QueueError::NotFound)
    );
    for terminal in [JobState::Succeeded, JobState::Failed, JobState::Cancelled] {
        for store_result in [false, true] {
            let id = queue.submit(request()).unwrap().job_id;
            assert_eq!(queue.validation(&id), Err(QueueError::ResultNotReady));
            assert_eq!(
                queue.report_validation(&id, validation()),
                Err(QueueError::InvalidState {
                    state: JobState::Queued
                })
            );
            assert_eq!(queue.try_claim().unwrap().job_id, id);
            assert_eq!(queue.validation(&id), Err(QueueError::ResultNotReady));
            if store_result {
                queue.report_validation(&id, validation()).unwrap();
                assert_eq!(queue.validation(&id).unwrap(), validation());
            }
            let before = queue.status(&id).unwrap();
            let mut invalid = validation();
            invalid.schema_version += 1;
            let expected = invalid.validate().unwrap_err();
            assert_eq!(
                queue.report_validation(&id, invalid),
                Err(QueueError::InvalidRequest(expected))
            );
            assert_eq!(queue.status(&id).unwrap(), before);
            assert_eq!(
                queue.validation(&id),
                if store_result {
                    Ok(validation())
                } else {
                    Err(QueueError::ResultNotReady)
                }
            );
            finish(queue, &id, terminal);
            assert_eq!(
                queue.validation(&id),
                if store_result {
                    Ok(validation())
                } else {
                    Err(QueueError::NotFound)
                }
            );
            assert_eq!(
                queue.report_validation(&id, validation()),
                Err(QueueError::InvalidState { state: terminal })
            );
        }
    }
}

#[test]
fn memory_validation_obeys_state_and_atomicity_rules() {
    check_rules(&MemoryJobQueue::new());
}

#[test]
fn sqlite_validation_obeys_state_and_atomicity_rules() {
    let directory = tempfile::tempdir().unwrap();
    let queue = SqliteJobQueue::new(JobStore::open_with_key(directory.path(), &[46; 32]).unwrap());
    check_rules(&queue);
}

#[test]
fn sqlite_reopen_preserves_terminal_results_and_clears_requeued_results() {
    let directory = tempfile::tempdir().unwrap();
    let open =
        || SqliteJobQueue::new(JobStore::open_with_key(directory.path(), &[47; 32]).unwrap());
    let queue = open();
    let mut completed = vec![];
    for terminal in [JobState::Succeeded, JobState::Failed, JobState::Cancelled] {
        let id = queue.submit(request()).unwrap().job_id;
        queue.try_claim().unwrap();
        queue.report_validation(&id, validation()).unwrap();
        finish(&queue, &id, terminal);
        completed.push(id);
    }
    let interrupted = queue.submit(request()).unwrap().job_id;
    queue.try_claim().unwrap();
    queue.report_validation(&interrupted, validation()).unwrap();
    let cancelling = queue.submit(request()).unwrap().job_id;
    queue.try_claim().unwrap();
    queue.report_validation(&cancelling, validation()).unwrap();
    queue.request_cancel(&cancelling).unwrap();
    drop(queue);

    let queue = open();
    assert_eq!(queue.status(&interrupted).unwrap().state, JobState::Queued);
    assert_eq!(
        queue.validation(&interrupted),
        Err(QueueError::ResultNotReady)
    );
    assert_eq!(
        queue.status(&cancelling).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(queue.validation(&cancelling).unwrap(), validation());
    for id in completed {
        assert_eq!(queue.validation(&id).unwrap(), validation());
        assert!(queue.delete(&id).unwrap());
        assert_eq!(queue.validation(&id), Err(QueueError::NotFound));
    }
}
