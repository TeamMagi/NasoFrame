use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};

use naso_contracts::{
    CancelToken, CaptureValidation, ErrorInfo, GeometryResult, JobId, JobRequest, JobState,
    JobStatusResponse, ProgressEvent, StageKind,
};
use tokio::sync::{Notify, broadcast};

use crate::transition::{
    EVENT_CAPACITY, queued_status, require_running, snapshot, validate_result,
};
use crate::{BoxFuture, ClaimedJob, JobQueue, JobWorkSource, QueueError, Subscription};

/// Bellek içi kuyruğun sınırları.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueLimits {
    /// Bekleyen ve çalışan toplam iş sınırı; doluysa `submit`, `Full` döner. Varsayılan 32.
    pub max_pending: usize,
    /// Saklanan bitmiş iş sınırı; en eski bitmiş işler GLB'leriyle silinir. Varsayılan 128.
    pub max_finished: usize,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            max_pending: 32,
            max_finished: 128,
        }
    }
}

/// Bellek içi `JobQueue` ve `JobWorkSource` uygulaması; `Arc` ile paylaşılabilir.
pub struct MemoryJobQueue {
    limits: QueueLimits,
    inner: Mutex<Inner>,
    available: Notify,
}

#[derive(Default)]
struct Inner {
    jobs: HashMap<JobId, Entry>,
    pending_order: VecDeque<JobId>,
    finished_order: VecDeque<JobId>,
}

struct Entry {
    request: JobRequest,
    status: JobStatusResponse,
    cancel: CancelToken,
    glb: Option<Arc<[u8]>>,
    validation: Option<CaptureValidation>,
    events: Option<broadcast::Sender<ProgressEvent>>,
}

impl Entry {
    // Çağıran kuyruk kilidini tutar; abonelik ile yayın arasında yarış oluşmaz.
    fn publish(&self, message: Option<String>) {
        if let Some(sender) = &self.events {
            let _ = sender.send(snapshot(&self.status, message));
        }
    }

    fn finish(&mut self, state: JobState, message: &str) {
        self.status.state = state;
        self.publish(Some(message.into()));
        // Terminal olay tamponda kalır; son gönderici düşünce alıcılar kapanışı görür.
        self.events = None;
    }
}

impl Inner {
    fn retain_finished(&mut self, job_id: &JobId, max_finished: usize) {
        self.finished_order.push_back(job_id.clone());
        while self.finished_order.len() > max_finished {
            if let Some(oldest) = self.finished_order.pop_front() {
                self.jobs.remove(&oldest);
            }
        }
    }
}

impl MemoryJobQueue {
    /// Varsayılan sınırlarla boş bir kuyruk kurar.
    pub fn new() -> Self {
        Self::with_limits(QueueLimits::default())
    }

    /// Verilen sınırlarla boş bir kuyruk kurar; sıfır sınır da geçerlidir.
    pub fn with_limits(limits: QueueLimits) -> Self {
        Self {
            limits,
            inner: Mutex::new(Inner::default()),
            available: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for MemoryJobQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl JobQueue for MemoryJobQueue {
    fn submit(&self, request: JobRequest) -> Result<JobStatusResponse, QueueError> {
        self.submit_with_id(JobId(uuid::Uuid::new_v4().to_string()), request)
    }

    fn submit_with_id(
        &self,
        job_id: JobId,
        request: JobRequest,
    ) -> Result<JobStatusResponse, QueueError> {
        request.validate().map_err(QueueError::InvalidRequest)?;
        let mut inner = self.lock();
        let pending = inner
            .jobs
            .values()
            .filter(|entry| matches!(entry.status.state, JobState::Queued | JobState::Running))
            .count();
        if pending >= self.limits.max_pending {
            return Err(QueueError::Full);
        }
        if inner.jobs.contains_key(&job_id) {
            return Err(QueueError::Storage);
        }
        let status = queued_status(job_id.clone());
        let (sender, _) = broadcast::channel(EVENT_CAPACITY);
        let entry = Entry {
            request,
            status: status.clone(),
            cancel: CancelToken::new(),
            glb: None,
            validation: None,
            events: Some(sender),
        };
        entry.publish(Some("İş kuyruğa alındı.".into()));
        inner.jobs.insert(job_id.clone(), entry);
        inner.pending_order.push_back(job_id);
        drop(inner);
        self.available.notify_one();
        Ok(status)
    }

    fn cancel_and_delete(&self, job_id: &JobId) -> Result<(), QueueError> {
        let mut inner = self.lock();
        if let Some(mut entry) = inner.jobs.remove(job_id) {
            if matches!(entry.status.state, JobState::Queued | JobState::Running) {
                entry.cancel.cancel();
                entry.finish(JobState::Cancelled, "İş iptal edildi.");
            }
            inner.pending_order.retain(|id| id != job_id);
            inner.finished_order.retain(|id| id != job_id);
        }
        Ok(())
    }

    fn status(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError> {
        let inner = self.lock();
        let entry = inner.jobs.get(job_id).ok_or(QueueError::NotFound)?;
        Ok(entry.status.clone())
    }

    fn subscribe(&self, job_id: &JobId) -> Result<Subscription, QueueError> {
        let inner = self.lock();
        let entry = inner.jobs.get(job_id).ok_or(QueueError::NotFound)?;
        Ok(Subscription {
            snapshot: snapshot(&entry.status, None),
            updates: entry.events.as_ref().map(broadcast::Sender::subscribe),
        })
    }

    fn result_glb(&self, job_id: &JobId) -> Result<Arc<[u8]>, QueueError> {
        let inner = self.lock();
        let entry = inner.jobs.get(job_id).ok_or(QueueError::NotFound)?;
        match entry.status.state {
            JobState::Succeeded => entry.glb.clone().ok_or(QueueError::ResultNotReady),
            JobState::Queued | JobState::Running => Err(QueueError::ResultNotReady),
            state => Err(QueueError::InvalidState { state }),
        }
    }

    fn validation(&self, job_id: &JobId) -> Result<CaptureValidation, QueueError> {
        let inner = self.lock();
        let entry = inner.jobs.get(job_id).ok_or(QueueError::NotFound)?;
        entry.validation.clone().ok_or(match entry.status.state {
            JobState::Queued | JobState::Running => QueueError::ResultNotReady,
            _ => QueueError::NotFound,
        })
    }

    fn request_cancel(&self, job_id: &JobId) -> Result<JobStatusResponse, QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        match entry.status.state {
            JobState::Queued => {
                entry.cancel.cancel();
                entry.status.error = None;
                entry.status.result = None;
                entry.finish(JobState::Cancelled, "İş iptal edildi.");
                let status = entry.status.clone();
                inner.pending_order.retain(|pending| pending != job_id);
                inner.retain_finished(job_id, self.limits.max_finished);
                Ok(status)
            }
            JobState::Running => {
                entry.cancel.cancel();
                Ok(entry.status.clone())
            }
            state => Err(QueueError::InvalidState { state }),
        }
    }
}

impl JobWorkSource for MemoryJobQueue {
    fn next_job(&self) -> BoxFuture<'_, ClaimedJob> {
        Box::pin(async move {
            loop {
                // Birden çok çalışan için bildirime, kuyruğu denetlemeden önce kaydolunur.
                let mut notified = std::pin::pin!(self.available.notified());
                notified.as_mut().enable();
                if let Some(job) = self.try_claim() {
                    return job;
                }
                // İş alma ile dönüş arasında bekleme yoktur; bırakılan gelecek iş tüketmez.
                notified.await;
            }
        })
    }

    fn try_claim(&self) -> Option<ClaimedJob> {
        let mut inner = self.lock();
        while let Some(job_id) = inner.pending_order.pop_front() {
            let Some(entry) = inner.jobs.get_mut(&job_id) else {
                continue;
            };
            if entry.status.state != JobState::Queued {
                continue;
            }
            entry.status.state = JobState::Running;
            entry.publish(Some("İş başladı.".into()));
            return Some(ClaimedJob {
                job_id,
                request: entry.request.clone(),
                cancel: entry.cancel.clone(),
            });
        }
        None
    }

    fn report_progress(
        &self,
        job_id: &JobId,
        stage: StageKind,
        progress: f32,
        message: Option<String>,
    ) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        require_running(&entry.status)?;
        if progress.is_finite() {
            entry.status.stage = Some(stage);
            entry.status.stage_progress = Some(progress.clamp(0.0, 1.0));
            entry.publish(message);
        }
        Ok(())
    }

    fn report_validation(
        &self,
        job_id: &JobId,
        validation: CaptureValidation,
    ) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        require_running(&entry.status)?;
        validation.validate().map_err(QueueError::InvalidRequest)?;
        entry.validation = Some(validation);
        Ok(())
    }

    fn complete(
        &self,
        job_id: &JobId,
        result: GeometryResult,
        glb: Vec<u8>,
    ) -> Result<(), QueueError> {
        // Bilinmeyen kimlik her durumda NotFound döner; pahalı doğrulama kilit dışında yapılır.
        {
            let inner = self.lock();
            if !inner.jobs.contains_key(job_id) {
                return Err(QueueError::NotFound);
            }
        }
        validate_result(job_id, &result)?;
        let glb = Arc::<[u8]>::from(glb);
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        require_running(&entry.status)?;
        entry.status.result = Some(result);
        entry.status.error = None;
        entry.status.stage_progress = Some(1.0);
        entry.glb = Some(glb);
        entry.finish(JobState::Succeeded, "İş tamamlandı.");
        inner.retain_finished(job_id, self.limits.max_finished);
        Ok(())
    }

    fn fail(&self, job_id: &JobId, error: ErrorInfo) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        require_running(&entry.status)?;
        entry.status.error = Some(error);
        entry.status.result = None;
        entry.finish(JobState::Failed, "İş başarısız oldu.");
        inner.retain_finished(job_id, self.limits.max_finished);
        Ok(())
    }

    fn mark_cancelled(&self, job_id: &JobId) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        require_running(&entry.status)?;
        entry.status.error = None;
        entry.status.result = None;
        entry.finish(JobState::Cancelled, "İş iptal edildi.");
        inner.retain_finished(job_id, self.limits.max_finished);
        Ok(())
    }
}
