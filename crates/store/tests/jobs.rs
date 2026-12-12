//! Şema, anahtar doğrulaması ve disk üzerindeki iş kayıtları.

use naso_contracts::{
    CAPTURE_SCHEMA_VERSION, CaptureValidation, GeometryResult, IssueCode, JobRequest, JobState,
    JobStatusResponse, Severity, ValidationIssue,
};
use naso_store::{JobStore, StoreError, StoredJobStatus};
use rusqlite::Connection;

const KEY: [u8; 32] = [58; 32];

fn queued_status() -> JobStatusResponse {
    let mut status: JobStatusResponse = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_status/example.json"
    ))
    .unwrap();
    status.state = JobState::Queued;
    status.stage = None;
    status.stage_progress = None;
    status.error = None;
    status.result = None;
    status
}

#[test]
fn job_payloads_are_encrypted_and_completion_is_atomic() {
    let directory = tempfile::tempdir().unwrap();
    let mut request: JobRequest = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_request/example.json"
    ))
    .unwrap();
    request.media[0].file_id = "sentetik-istek-disk-isareti".into();
    let status = queued_status();
    let id = status.job_id.clone();

    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    store.insert(&request, status).unwrap();
    assert_eq!(store.oldest_queued().unwrap().unwrap().1, request);
    let mut record = store.status(&id).unwrap().unwrap();
    record.status.state = JobState::Running;
    let validation = CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: vec![],
        issues: vec![ValidationIssue {
            code: IssueCode::Blurry,
            severity: Severity::Warning,
            message: "sentetik-dogrulama-disk-isareti".into(),
            view: None,
            file_id: None,
        }],
    };
    record.validation = Some(validation.clone());
    store.save_status(&record, None).unwrap();

    let mut result: GeometryResult = serde_json::from_str(include_str!(
        "../../../docs/contracts/geometry_result/example.json"
    ))
    .unwrap();
    result.job_id = id.clone();
    result.rig_file_id = "sentetik-sonuc-disk-isareti".into();
    record.status.state = JobState::Succeeded;
    record.status.stage_progress = Some(1.0);
    record.status.result = Some(result.clone());
    assert!(store.save_status(&record, None).is_err());
    assert_eq!(
        store.status(&id).unwrap().unwrap().status.state,
        JobState::Running
    );
    assert!(store.glb(&id).unwrap().is_none());
    let glb = b"glTF-sentetik-glb-disk-isareti";
    store.save_status(&record, Some(glb)).unwrap();
    drop(store);

    let database = std::fs::read(directory.path().join("jobs.sqlite3")).unwrap();
    for marker in [
        request.media[0].file_id.as_bytes(),
        result.rig_file_id.as_bytes(),
        validation.issues[0].message.as_bytes(),
        glb,
    ] {
        assert!(
            !database
                .windows(marker.len())
                .any(|window| window == marker)
        );
    }
    assert!(matches!(
        JobStore::open_with_key(directory.path(), &[59; 32]),
        Err(StoreError::Authentication)
    ));
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(
        store.status(&id).unwrap().unwrap().validation,
        Some(validation)
    );
    assert_eq!(
        store.status(&id).unwrap().unwrap().status.result,
        Some(result)
    );
    assert_eq!(store.glb(&id).unwrap().as_deref(), Some(glb.as_slice()));
}

#[test]
fn legacy_status_without_validation_remains_readable() {
    let legacy = serde_json::json!({
        "status": queued_status(),
        "cancel_requested": false,
    });
    let record: StoredJobStatus = serde_json::from_value(legacy.clone()).unwrap();
    assert!(record.validation.is_none());
    assert_eq!(serde_json::to_value(record).unwrap(), legacy);
}

#[test]
fn open_is_exclusive_and_rejects_newer_schema() {
    let directory = tempfile::tempdir().unwrap();
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(matches!(
        JobStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InUse)
    ));
    drop(store);

    let conn = Connection::open(directory.path().join("jobs.sqlite3")).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 1);
    conn.pragma_update(None, "user_version", 2_u32).unwrap();
    drop(conn);
    assert!(matches!(
        JobStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::SchemaVersion(2))
    ));
}

#[test]
fn ciphertext_cannot_be_copied_between_fields() {
    let directory = tempfile::tempdir().unwrap();
    let request: JobRequest = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_request/example.json"
    ))
    .unwrap();
    let status = queued_status();
    let id = status.job_id.clone();
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    store.insert(&request, status).unwrap();
    drop(store);

    let conn = Connection::open(directory.path().join("jobs.sqlite3")).unwrap();
    assert_eq!(
        conn.execute("UPDATE jobs SET status = request", [])
            .unwrap(),
        1
    );
    drop(conn);
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(matches!(store.status(&id), Err(StoreError::Authentication)));
}

#[test]
fn delete_rejects_active_jobs_and_removes_all_terminal_payloads() {
    let directory = tempfile::tempdir().unwrap();
    let request: JobRequest = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_request/example.json"
    ))
    .unwrap();
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    let missing = naso_contracts::JobId("sentetik-bilinmeyen".into());
    assert!(!store.delete(&missing).unwrap());
    for (index, terminal) in [JobState::Succeeded, JobState::Failed, JobState::Cancelled]
        .into_iter()
        .enumerate()
    {
        let mut status = queued_status();
        status.job_id = naso_contracts::JobId(format!("sentetik-silme-{index}"));
        let id = status.job_id.clone();
        store.insert(&request, status).unwrap();
        assert!(matches!(store.delete(&id), Err(StoreError::ActiveJob)));
        let mut record = store.status(&id).unwrap().unwrap();
        record.status.state = JobState::Running;
        store.save_status(&record, None).unwrap();
        assert!(matches!(store.delete(&id), Err(StoreError::ActiveJob)));
        record.status.state = terminal;
        let glb = (terminal == JobState::Succeeded).then_some(b"sentetik-glb".as_slice());
        store.save_status(&record, glb).unwrap();
        assert!(store.delete(&id).unwrap());
        assert!(!store.delete(&id).unwrap());
        assert!(store.status(&id).unwrap().is_none());
        assert!(store.glb(&id).unwrap().is_none());
        assert_eq!(
            std::fs::metadata(directory.path().join("jobs.sqlite3-wal"))
                .unwrap()
                .len(),
            0
        );
    }
    drop(store);
    let store = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.active_count().unwrap(), 0);
    assert!(store.oldest_queued().unwrap().is_none());
}
