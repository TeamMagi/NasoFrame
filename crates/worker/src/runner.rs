use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use naso_contracts::{
    Artifacts, CancelToken, CaptureValidation, ErrorCode, ErrorInfo, PackagedOutput, Stage,
    StageContext, StageKind,
};
use naso_queue::{ClaimedJob, GpuSemaphore, JobWorkSource, QueueError};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

use crate::{Pipeline, Step};

/// İşin toplam süresini, durdurma payını ve iptal yoklamasını belirler.
#[derive(Debug, Clone, Copy)]
pub struct WorkerConfig {
    /// GPU ve yeniden deneme beklemeleri dahil işin toplam süre sınırı.
    pub job_timeout: Duration,
    /// Durdurma isteğinden sonra aşamanın dönmesi için tanınan süre.
    pub stop_grace: Duration,
    /// İptal belirtecinin yoklama aralığı; en az bir milisaniye kullanılır.
    pub poll_interval: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            job_timeout: Duration::from_secs(20 * 60),
            stop_grace: Duration::from_secs(5),
            poll_interval: Duration::from_millis(50),
        }
    }
}

/// Kuyruktaki işleri birer birer yürüten çalışanı başlatır.
pub struct Worker;

impl Worker {
    /// Tokio çalışma zamanı içinde bağımsız bir çalışan başlatır.
    pub fn spawn(
        source: Arc<dyn JobWorkSource>,
        pipeline: Arc<Pipeline>,
        gpu: GpuSemaphore,
        mut config: WorkerConfig,
    ) -> WorkerHandle {
        config.poll_interval = config.poll_interval.max(Duration::from_millis(1));
        let (stop, mut stopped) = watch::channel(false);
        let task = tokio::spawn(async move {
            loop {
                if *stopped.borrow() {
                    break;
                }
                let job = tokio::select! {
                    biased;
                    _ = stopped.changed() => break,
                    job = source.next_job() => job,
                };
                let deadline = deadline_after(Instant::now(), config.job_timeout);
                let mut execution = Execution {
                    source: Arc::clone(&source),
                    job,
                    gpu: gpu.clone(),
                    config,
                    stopped: stopped.clone(),
                    deadline,
                };
                execution.run(&pipeline).await;
            }
        });
        WorkerHandle {
            stop,
            task: Some(task),
        }
    }
}

/// Çalışana kapanış sinyali verir; bırakmak arka plan görevini kesmez.
#[must_use = "tutamaç bırakılınca çalışan durur"]
pub struct WorkerHandle {
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    /// Yeni iş alımını durdurur ve çalışan işin sonlandırılmasını bekler.
    pub async fn shutdown(mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take()
            && task.await.is_err()
        {
            tracing::error!("Çalışan görevi beklenmedik biçimde sonlandı.");
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Cancelled,
    Shutdown,
    JobTimeout,
    StageTimeout,
}

enum Failure {
    Error(ErrorInfo),
    Stop(Stop),
}

struct AttemptFailure {
    failure: Failure,
    retry: bool,
    terminal: bool,
}

struct Execution {
    source: Arc<dyn JobWorkSource>,
    job: ClaimedJob,
    gpu: GpuSemaphore,
    config: WorkerConfig,
    stopped: watch::Receiver<bool>,
    deadline: Instant,
}

impl Execution {
    fn stop_reason(&self) -> Option<Stop> {
        if self.job.cancel.is_stopped() {
            Some(Stop::Cancelled)
        } else if *self.stopped.borrow() {
            Some(Stop::Shutdown)
        } else if Instant::now() >= self.deadline {
            Some(Stop::JobTimeout)
        } else {
            None
        }
    }

    // GPU ve yeniden deneme beklemeleri de işin toplam süresini tüketir.
    async fn wait<F: Future>(&mut self, future: F) -> Result<F::Output, Stop> {
        tokio::pin!(future);
        let mut poll = tokio::time::interval(self.config.poll_interval);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if let Some(reason) = self.stop_reason() {
                return Err(reason);
            }
            tokio::select! {
                biased;
                _ = self.stopped.changed() => {},
                _ = tokio::time::sleep_until(self.deadline) => {},
                _ = poll.tick() => {},
                value = &mut future => return Ok(value),
            }
        }
    }

    fn progress(&self, kind: StageKind, message: Option<&str>) {
        if self
            .source
            .report_progress(&self.job.job_id, kind, 0.0, message.map(str::to_owned))
            .is_err()
        {
            tracing::warn!(job_id = %self.job.job_id.0, ?kind, "İlerleme bildirilemedi.");
        }
    }

    async fn run(&mut self, pipeline: &Pipeline) {
        let mut ctx = StageContext::new(
            self.job.job_id.clone(),
            self.job.request.clone(),
            Artifacts::new(),
            CancelToken::new(),
            Arc::new(|_| {}),
        );
        let mut validation_reported = false;
        for step in &pipeline.steps {
            let kind = step.stages[0].kind();
            if let Some(reason) = self.stop_reason() {
                self.finish(Failure::Stop(reason), Some(kind));
                return;
            }
            self.progress(kind, None);
            if let Err(failure) = self.run_step(step, &mut ctx).await {
                self.finish(failure, Some(kind));
                return;
            }
            if !validation_reported
                && let Some(validation) = ctx.artifacts().get::<CaptureValidation>()
            {
                if let Err(error) = self
                    .source
                    .report_validation(&self.job.job_id, validation.clone())
                {
                    self.finish(
                        Failure::Error(error_info(
                            ErrorCode::Internal,
                            "Çekim doğrulama sonucu kaydedilemedi.",
                            matches!(error, QueueError::Storage),
                        )),
                        Some(kind),
                    );
                    return;
                }
                validation_reported = true;
                if let Some(error) = validation.blocking_error() {
                    self.finish(Failure::Error(error), Some(kind));
                    return;
                }
            }
        }
        if let Some(reason) = self.stop_reason() {
            self.finish(Failure::Stop(reason), Some(StageKind::Package));
            return;
        }
        let output = match ctx.artifacts().require::<PackagedOutput>() {
            Ok(output) => output,
            Err(error) => {
                self.finish(Failure::Error(error.info), Some(StageKind::Package));
                return;
            }
        };
        if let Err(error) =
            self.source
                .complete(&self.job.job_id, output.result.clone(), output.glb.clone())
        {
            tracing::error!(job_id = %self.job.job_id.0, "İş sonucu kuyruğa teslim edilemedi.");
            // Yalnız depo hatası geçicidir; reddedilen sonuç yeniden denemede de reddedilir.
            let retryable = matches!(error, QueueError::Storage);
            self.finish(
                Failure::Error(error_info(ErrorCode::Internal, "İç hata.", retryable)),
                Some(StageKind::Package),
            );
        }
    }

    async fn run_step(&mut self, step: &Step, ctx: &mut StageContext) -> Result<(), Failure> {
        for (index, stage) in step.stages.iter().enumerate() {
            for attempt in 1..=step.policy.max_attempts {
                let failure = match self
                    .attempt(Arc::clone(stage), step.policy.timeout, ctx, attempt)
                    .await
                {
                    Ok(()) => return Ok(()),
                    Err(failure) => failure,
                };
                if failure.terminal {
                    return Err(failure.failure);
                }
                let Failure::Error(info) = failure.failure else {
                    return Err(failure.failure);
                };
                // Girdi kaynaklı hatalar, yeniden denenebilir olarak işaretlense de sonlandırılır.
                let fallback = matches!(
                    info.code,
                    ErrorCode::ModelUnavailable
                        | ErrorCode::GpuUnavailable
                        | ErrorCode::Timeout
                        | ErrorCode::Internal
                );
                if !fallback {
                    return Err(Failure::Error(info));
                }
                if failure.retry && attempt < step.policy.max_attempts {
                    self.wait(tokio::time::sleep(step.policy.retry_delay))
                        .await
                        .map_err(Failure::Stop)?;
                    self.progress(stage.kind(), Some("Yeniden deneniyor."));
                    continue;
                }
                if index + 1 == step.stages.len() {
                    return Err(Failure::Error(info));
                }
                self.progress(stage.kind(), Some("Yedek yöntem deneniyor."));
                break;
            }
        }
        Err(Failure::Error(error_info(
            ErrorCode::Internal,
            "İç hata.",
            false,
        )))
    }

    async fn attempt(
        &mut self,
        stage: Arc<dyn Stage>,
        timeout: Duration,
        ctx: &mut StageContext,
        attempt: u32,
    ) -> Result<(), AttemptFailure> {
        let gpu = self.gpu.clone();
        let permit = if stage.needs_gpu() {
            Some(self.wait(gpu.acquire()).await.map_err(stopped_failure)?)
        } else {
            None
        };
        if let Some(reason) = self.stop_reason() {
            return Err(stopped_failure(reason));
        }
        let kind = stage.kind();
        let name = stage.name();
        let active = Arc::new(AtomicBool::new(true));
        let progress_active = Arc::clone(&active);
        // Kontrol ile kuyruk çağrısı arasına denemenin sonlandırılması giremez.
        let progress_gate = Arc::new(Mutex::new(()));
        let callback_gate = Arc::clone(&progress_gate);
        let source = Arc::clone(&self.source);
        let job_id = self.job.job_id.clone();
        let cancel = CancelToken::new();
        let attempt_ctx = StageContext::new(
            job_id.clone(),
            self.job.request.clone(),
            std::mem::take(ctx.artifacts_mut()),
            cancel.clone(),
            Arc::new(move |value| {
                let _guard = callback_gate
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if progress_active.load(Ordering::Acquire)
                    && source.report_progress(&job_id, kind, value, None).is_err()
                {
                    tracing::warn!(job_id = %job_id.0, ?kind, "İlerleme bildirilemedi.");
                }
            }),
        );
        let started = Instant::now();
        let stage_deadline = deadline_after(started, timeout);
        let finished_active = Arc::clone(&active);
        let finished_gate = Arc::clone(&progress_gate);
        let mut task = tokio::task::spawn_blocking(move || {
            // İzin, görev terk edilse de aşama gerçekten dönene kadar tutulur.
            let _permit = permit;
            let result = catch_unwind(AssertUnwindSafe(|| stage.run(&attempt_ctx)));
            deactivate_progress(&finished_active, &finished_gate);
            (attempt_ctx, result)
        });
        let outcome = self
            .wait(async {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(stage_deadline) => Err(Stop::StageTimeout),
                    result = &mut task => Ok(result),
                }
            })
            .await;
        let (joined, reason) = match outcome {
            Ok(Ok(joined)) => (joined, None),
            Err(reason) | Ok(Err(reason)) => {
                deactivate_progress(&active, &progress_gate);
                match reason {
                    Stop::Cancelled | Stop::Shutdown => cancel.cancel(),
                    Stop::JobTimeout | Stop::StageTimeout => cancel.time_out(),
                }
                match tokio::time::timeout(self.config.stop_grace, &mut task).await {
                    Ok(joined) => (joined, Some(reason)),
                    Err(_) => {
                        let reason = self.stop_reason().unwrap_or(reason);
                        return Err(stopped_failure(reason));
                    }
                }
            }
        };
        deactivate_progress(&active, &progress_gate);
        tracing::debug!(job_id = %self.job.job_id.0, stage = name, attempt,
            elapsed_ms = started.elapsed().as_millis(), "Aşama denemesi sonlandı.");
        // Koşul dışında tamamlanan bir görevde de son iptal/kapanış isteği önceliklidir.
        let reason = self.stop_reason().or(reason);
        let (returned_ctx, result) = match joined {
            Ok(value) => value,
            Err(_) => {
                return Err(reason.map_or_else(
                    || AttemptFailure {
                        failure: Failure::Error(error_info(ErrorCode::Internal, "İç hata.", false)),
                        retry: false,
                        terminal: true,
                    },
                    stopped_failure,
                ));
            }
        };
        *ctx = returned_ctx;
        if let Some(reason) = reason {
            if matches!(reason, Stop::StageTimeout) {
                return Err(AttemptFailure {
                    failure: Failure::Error(stop_error(reason)),
                    retry: false,
                    terminal: false,
                });
            }
            return Err(stopped_failure(reason));
        }
        match result {
            Ok(Ok(output)) => ctx
                .artifacts_mut()
                .merge(output)
                .map_err(|error| AttemptFailure {
                    failure: Failure::Error(error.info),
                    retry: false,
                    terminal: true,
                }),
            Ok(Err(error)) => {
                tracing::debug!(job_id = %self.job.job_id.0, stage = name, attempt,
                    code = ?error.info.code, detail = ?error.detail, "Aşama hata döndürdü.");
                Err(AttemptFailure {
                    retry: error.info.retryable,
                    failure: Failure::Error(error.info),
                    terminal: false,
                })
            }
            Err(_) => Err(AttemptFailure {
                failure: Failure::Error(error_info(ErrorCode::Internal, "İç hata.", false)),
                retry: false,
                terminal: false,
            }),
        }
    }

    fn finish(&self, failure: Failure, kind: Option<StageKind>) {
        // Kullanıcı iptali ile kapanış aynı anda gözlenirse iptal kazanır.
        let failure = self.stop_reason().map_or(failure, Failure::Stop);
        let result = match failure {
            Failure::Stop(Stop::Cancelled) => self.source.mark_cancelled(&self.job.job_id),
            failure => {
                let mut info = match failure {
                    Failure::Error(info) => info,
                    Failure::Stop(reason) => stop_error(reason),
                };
                info.stage = info.stage.or(kind);
                tracing::warn!(job_id = %self.job.job_id.0, code = ?info.code, "İş başarısız sonlandı.");
                self.source.fail(&self.job.job_id, info)
            }
        };
        if result.is_err() {
            tracing::error!(job_id = %self.job.job_id.0, "İşin son durumu kuyruğa yazılamadı.");
        }
    }
}

// `Duration::MAX` gibi taşan bir süre paniğe yol açmaz; 30 yıl sonrası sınırsız sayılır.
fn deadline_after(start: Instant, timeout: Duration) -> Instant {
    start
        .checked_add(timeout)
        .unwrap_or_else(|| start + Duration::from_secs(30 * 365 * 24 * 60 * 60))
}

fn error_info(code: ErrorCode, message: &str, retryable: bool) -> ErrorInfo {
    ErrorInfo {
        code,
        message: message.into(),
        stage: None,
        file_id: None,
        view: None,
        retryable,
    }
}

fn stop_error(reason: Stop) -> ErrorInfo {
    match reason {
        Stop::Cancelled => error_info(ErrorCode::Cancelled, "İş iptal edildi.", false),
        Stop::Shutdown => error_info(
            ErrorCode::Internal,
            "Uygulama kapatıldığı için iş yarıda kaldı.",
            true,
        ),
        Stop::JobTimeout => error_info(ErrorCode::Timeout, "İşin süresi doldu.", true),
        Stop::StageTimeout => error_info(ErrorCode::Timeout, "Aşamanın süresi doldu.", true),
    }
}

fn stopped_failure(reason: Stop) -> AttemptFailure {
    AttemptFailure {
        failure: Failure::Stop(reason),
        retry: false,
        terminal: true,
    }
}

fn deactivate_progress(active: &AtomicBool, gate: &Mutex<()>) {
    let _guard = gate
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    active.store(false, Ordering::Release);
}
