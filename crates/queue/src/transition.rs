use std::time::{SystemTime, UNIX_EPOCH};

use naso_contracts::{
    ContractError, GeometryResult, JOB_SCHEMA_VERSION, JobId, JobState, JobStatusResponse,
    ProgressEvent,
};

use crate::QueueError;

pub(crate) const EVENT_CAPACITY: usize = 256;

pub(crate) fn queued_status(job_id: JobId) -> JobStatusResponse {
    JobStatusResponse {
        schema_version: JOB_SCHEMA_VERSION,
        job_id,
        state: JobState::Queued,
        stage: None,
        stage_progress: None,
        error: None,
        result: None,
    }
}

pub(crate) fn snapshot(status: &JobStatusResponse, message: Option<String>) -> ProgressEvent {
    let at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    ProgressEvent {
        schema_version: JOB_SCHEMA_VERSION,
        job_id: status.job_id.clone(),
        state: status.state,
        stage: status.stage,
        stage_progress: status.stage_progress,
        message,
        error: status.error.clone(),
        at_unix_ms,
    }
}

pub(crate) fn require_running(status: &JobStatusResponse) -> Result<(), QueueError> {
    if status.state == JobState::Running {
        Ok(())
    } else {
        Err(QueueError::InvalidState {
            state: status.state,
        })
    }
}

pub(crate) fn validate_result(job_id: &JobId, result: &GeometryResult) -> Result<(), QueueError> {
    result.validate().map_err(QueueError::InvalidRequest)?;
    if &result.job_id != job_id {
        return Err(QueueError::InvalidRequest(ContractError::InvalidValue(
            "result.job_id".into(),
        )));
    }
    Ok(())
}
