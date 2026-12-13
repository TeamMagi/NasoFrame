use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use naso_contracts::{
    CancelToken, CaptureValidation, ErrorInfo, GeometryResult, JobId, JobRequest, JobState,
    JobStatusResponse, ProgressEvent, StageKind,
};
use naso_store::{JobStore, StoredJobStatus};
use tokio::sync::{Notify, broadcast};

use crate::transition::{
    EVENT_CAPACITY, queued_status, require_running, snapshot, validate_result,
};
use crate::{
    BoxFuture, ClaimedJob, JobQueue, JobWorkSource, QueueError, QueueLimits, Subscription,
};

/// İşleri ve sonuçları SQLite'da saklayan süreç içi FIFO kuyruk.
/// Bellekte yalnız etkin işlerin olay göndericileri ve iptal belirteçleri tutulur.
pub struct SqliteJobQueue {
    max_pending: usize,
    inner: Mutex<Inner>,
    available: Notify,
}

struct Inner {
    store: JobStore,
    active: HashMap<JobId, ActiveJob>,
}

struct ActiveJob {
    cancel: CancelToken,
    events: broadcast::Sender<ProgressEvent>,
}

impl Default for ActiveJob {
    fn default() -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            cancel: CancelToken::new(),
            events,
        }
    }
}

impl Inner {
    fn record(&self, job_id: &JobId) -> Result<StoredJobStatus, QueueError> {
        self.store.status(job_id)?.ok_or(QueueError::NotFound)
    }

    fn finish(
        &mut self,
        mut record: StoredJobStatus,
        state: JobState,
        message: &str,
        glb: Option<&[u8]>,
    ) -> Result<JobStatusResponse, QueueError> {
        record.status.state = state;
        record.cancel_requested = false;
        self.store.save_status(&record, glb)?;
        if let Some(active) = self.active.remove(&record.status.job_id) {
            let _ = active
                .events
                .send(snapshot(&record.status, Some(message.into())));
        }
        Ok(record.status)
    }
}

impl SqliteJobQueue {
    /// Varsayılan bekleyen ve çalışan iş sınırıyla (32) depoyu sarar.
    pub fn new(store: JobStore) -> Self {
        Self::with_max_pending(store, QueueLimits::default().max_pending)
    }

    /// Etkin iş sınırını belirler. Terminal işler kalıcı depoda tutulur.
    pub fn with_max_pending(store: JobStore, max_pending: usize) -> Self {
        Self {
            max_pending,
            inner: Mutex::new(Inner {
                store,
                active: HashMap::new(),
            }),
            available: Notify::new(),
        }
    }

    /// Terminal işi ve sonucunu kalıcı depodan siler; etkin işleri reddeder.
    pub fn delete(&self, job_id: &JobId) -> Result<bool, QueueError> {
        let mut inner = self.lock();
        if let Some(record) = inner.store.status(job_id)?
            && matches!(record.status.state, JobState::Queued | JobState::Running)
        {
            return Err(QueueError::InvalidState {
                state: record.status.state,
            });
        }
        let deleted = inner.store.delete(job_id)?;
        inner.active.remove(job_id);
        Ok(deleted)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn claim(&self) -> Result<Option<ClaimedJob>, QueueError> {
        let mut inner = self.lock();
        let Some((mut record, request)) = inner.store.oldest_queued()? else {
            return Ok(None);
        };
        record.status.state = JobState::Running;
        inner.store.save_status(&record, None)?;

        let job_id = record.status.job_id.clone();
        let active = inner.active.entry(job_id.clone()).or_default();
        let _ = active
            .events
            .send(snapshot(&record.status, Some("İş başladı.".into())));
        Ok(Some(ClaimedJob {
            job_id,
            request,
            cancel: active.cancel.clone(),
        }))
    }
}

impl JobQueue for SqliteJobQueue {
    fn submit(&self, request: JobRequest) -> Result<JobStatusResponse, QueueError> {
        self.submit_with_id(JobId(uuid::Uuid::new_v4().to_string()), request)
    }

    fn submit_with_id(
        &self,
        job_id: JobId,
        request: JobRequest,
    ) -> Result<JobStatusResponse, QueueError> {
        request.validate().map_err(QueueError::InvalidRequest)?;
        let inner = self.lock();
        if inner.store.active_count()? >= self.max_pending {
            return Err(QueueError::Full);
        }
        let status = queued_status(job_id);
        inner.store.insert(&request, status.clone())?;
        drop(inner);
        self.available.notify_one();
        Ok(status)
    }

    fn cancel_and_delete(&self, job_id: &JobId) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let Some(record) = inner.store.status(job_id)? else {
            return Ok(());
        };
        if matches!(record.status.state, JobState::Queued | JobState::Running) {
            if let Some(active) = inner.active.get(job_id) {
                active.cancel.cancel();
            }
            inner.finish(record, JobState::Cancelled, "İş iptal edildi.", None)?;
        }
        inner.store.delete(job_id)?;
        Ok(())
    }

    fn status(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError> {
        Ok(self.lock().record(job_id)?.status)
    }

    fn subscribe(&self, job_id: &JobId) -> Result<Subscription, QueueError> {
        let mut inner = self.lock();
        let status = inner.record(job_id)?.status;
        let updates = match status.state {
            JobState::Queued | JobState::Running => Some(
                inner
                    .active
                    .entry(job_id.clone())
                    .or_default()
                    .events
                    .subscribe(),
            ),
            _ => None,
        };
        Ok(Subscription {
            snapshot: snapshot(&status, None),
            updates,
        })
    }

    fn result_glb(&self, job_id: &JobId) -> Result<Arc<[u8]>, QueueError> {
        let inner = self.lock();
        match inner.record(job_id)?.status.state {
            JobState::Succeeded => inner
                .store
                .glb(job_id)?
                .map(Arc::from)
                .ok_or(QueueError::ResultNotReady),
            JobState::Queued | JobState::Running => Err(QueueError::ResultNotReady),
            state => Err(QueueError::InvalidState { state }),
        }
    }

    fn validation(&self, job_id: &JobId) -> Result<CaptureValidation, QueueError> {
        let record = self.lock().record(job_id)?;
        record.validation.ok_or(match record.status.state {
            JobState::Queued | JobState::Running => QueueError::ResultNotReady,
            _ => QueueError::NotFound,
        })
    }

    fn request_cancel(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError> {
        let mut inner = self.lock();
        let mut record = inner.record(job_id)?;
        match record.status.state {
            JobState::Queued => inner.finish(record, JobState::Cancelled, "İş iptal edildi.", None),
            JobState::Running => {
                if !record.cancel_requested {
                    record.cancel_requested = true;
                    inner.store.save_status(&record, None)?;
                }
                if let Some(active) = inner.active.get(job_id) {
                    active.cancel.cancel();
                }
                Ok(record.status)
            }
            state => Err(QueueError::InvalidState { state }),
        }
    }
}

impl JobWorkSource for SqliteJobQueue {
    fn next_job(&self) -> BoxFuture<'_, ClaimedJob> {
        Box::pin(async move {
            loop {
                let mut notified = std::pin::pin!(self.available.notified());
                notified.as_mut().enable();
                match self.claim() {
                    Ok(Some(job)) => return job,
                    Ok(None) => notified.await,
                    Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
                }
            }
        })
    }

    fn try_claim(&self) -> Option<ClaimedJob> {
        self.claim().ok().flatten()
    }

    fn report_progress(
        &self,
        job_id: &JobId,
        stage: StageKind,
        progress: f32,
        message: Option<String>,
    ) -> Result<(), QueueError> {
        let inner = self.lock();
        let mut record = inner.record(job_id)?;
        require_running(&record.status)?;
        if progress.is_finite() {
            record.status.stage = Some(stage);
            record.status.stage_progress = Some(progress.clamp(0.0, 1.0));
            inner.store.save_status(&record, None)?;
            if let Some(active) = inner.active.get(job_id) {
                let _ = active.events.send(snapshot(&record.status, message));
            }
        }
        Ok(())
    }

    fn report_validation(
        &self,
        job_id: &JobId,
        validation: CaptureValidation,
    ) -> Result<(), QueueError> {
        let inner = self.lock();
        let mut record = inner.record(job_id)?;
        require_running(&record.status)?;
        validation.validate().map_err(QueueError::InvalidRequest)?;
        record.validation = Some(validation);
        inner.store.save_status(&record, None)?;
        Ok(())
    }

    fn complete(
        &self,
        job_id: &JobId,
        result: GeometryResult,
        glb: Vec<u8>,
    ) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let mut record = inner.record(job_id)?;
        validate_result(job_id, &result)?;
        require_running(&record.status)?;
        record.status.result = Some(result);
        record.status.stage_progress = Some(1.0);
        inner.finish(record, JobState::Succeeded, "İş tamamlandı.", Some(&glb))?;
        Ok(())
    }

    fn fail(&self, job_id: &JobId, error: ErrorInfo) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let mut record = inner.record(job_id)?;
        require_running(&record.status)?;
        record.status.error = Some(error);
        inner.finish(record, JobState::Failed, "İş başarısız oldu.", None)?;
        Ok(())
    }

    fn mark_cancelled(&self, job_id: &JobId) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let record = inner.record(job_id)?;
        require_running(&record.status)?;
        inner.finish(record, JobState::Cancelled, "İş iptal edildi.", None)?;
        Ok(())
    }
}
