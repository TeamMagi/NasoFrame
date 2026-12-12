use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use naso_contracts::{
    CancelToken, ContractError, ErrorInfo, GeometryResult, JOB_SCHEMA_VERSION, JobId, JobRequest,
    JobState, JobStatusResponse, ProgressEvent, StageKind,
};
use tokio::sync::{Notify, broadcast};

use crate::{BoxFuture, ClaimedJob, JobQueue, JobWorkSource, QueueError, Subscription};

const EVENT_CAPACITY: usize = 256;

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
    events: Option<broadcast::Sender<ProgressEvent>>,
}

impl Entry {
    fn snapshot(&self, message: Option<String>) -> ProgressEvent {
        let at_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        ProgressEvent {
            schema_version: JOB_SCHEMA_VERSION,
            job_id: self.status.job_id.clone(),
            state: self.status.state,
            stage: self.status.stage,
            stage_progress: self.status.stage_progress,
            message,
            error: self.status.error.clone(),
            at_unix_ms,
        }
    }

    // Çağıran kuyruk kilidini tutar; abonelik ile yayın arasında yarış oluşmaz.
    fn publish(&self, message: Option<String>) {
        if let Some(sender) = &self.events {
            let _ = sender.send(self.snapshot(message));
        }
    }

    fn require_running(&self) -> Result<(), QueueError> {
        if self.status.state == JobState::Running {
            Ok(())
        } else {
            Err(QueueError::InvalidState {
                state: self.status.state,
            })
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
        let job_id = loop {
            let candidate = JobId(uuid::Uuid::new_v4().to_string());
            if !inner.jobs.contains_key(&candidate) {
                break candidate;
            }
        };
        let status = JobStatusResponse {
            schema_version: JOB_SCHEMA_VERSION,
            job_id: job_id.clone(),
            state: JobState::Queued,
            stage: None,
            stage_progress: None,
            error: None,
            result: None,
        };
        let (sender, _) = broadcast::channel(EVENT_CAPACITY);
        let entry = Entry {
            request,
            status: status.clone(),
            cancel: CancelToken::new(),
            glb: None,
            events: Some(sender),
        };
        entry.publish(Some("İş kuyruğa alındı.".into()));
        inner.jobs.insert(job_id.clone(), entry);
        inner.pending_order.push_back(job_id);
        drop(inner);
        self.available.notify_one();
        Ok(status)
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
            snapshot: entry.snapshot(None),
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
        entry.require_running()?;
        if progress.is_finite() {
            entry.status.stage = Some(stage);
            entry.status.stage_progress = Some(progress.clamp(0.0, 1.0));
            entry.publish(message);
        }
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
        result.validate().map_err(QueueError::InvalidRequest)?;
        if &result.job_id != job_id {
            return Err(QueueError::InvalidRequest(ContractError::InvalidValue(
                "result.job_id".into(),
            )));
        }
        let glb = Arc::<[u8]>::from(glb);
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        entry.require_running()?;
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
        entry.require_running()?;
        entry.status.error = Some(error);
        entry.status.result = None;
        entry.finish(JobState::Failed, "İş başarısız oldu.");
        inner.retain_finished(job_id, self.limits.max_finished);
        Ok(())
    }

    fn mark_cancelled(&self, job_id: &JobId) -> Result<(), QueueError> {
        let mut inner = self.lock();
        let entry = inner.jobs.get_mut(job_id).ok_or(QueueError::NotFound)?;
        entry.require_running()?;
        entry.status.error = None;
        entry.status.result = None;
        entry.finish(JobState::Cancelled, "İş iptal edildi.");
        inner.retain_finished(job_id, self.limits.max_finished);
        Ok(())
    }
}
