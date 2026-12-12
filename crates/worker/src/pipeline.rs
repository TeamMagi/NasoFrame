use std::{sync::Arc, time::Duration};

use naso_contracts::{Stage, StageKind};

use crate::PipelineError;

/// Her gerçekleme için deneme, süre ve bekleme politikası.
#[derive(Debug, Clone, Copy)]
pub struct StepPolicy {
    /// GPU beklemesi dışındaki her denemenin süre sınırı.
    pub timeout: Duration,
    /// Bir gerçeklemenin toplam deneme sınırı.
    pub max_attempts: u32,
    /// Aynı gerçeklemeyi yeniden denemeden önce beklenecek süre.
    pub retry_delay: Duration,
}

impl Default for StepPolicy {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(300),
            max_attempts: 2,
            retry_delay: Duration::from_millis(500),
        }
    }
}

/// Asıl aşama, sıralı yedekleri ve deneme politikası.
pub struct Step {
    pub(crate) stages: Vec<Arc<dyn Stage>>,
    pub(crate) policy: StepPolicy,
}

impl Step {
    /// Asıl aşamayla bir adım oluşturur.
    pub fn new(primary: Arc<dyn Stage>) -> Self {
        Self {
            stages: vec![primary],
            policy: StepPolicy::default(),
        }
    }

    /// Yedek aşamayı deneme sırasının sonuna ekler.
    pub fn with_fallback(mut self, fallback: Arc<dyn Stage>) -> Self {
        self.stages.push(fallback);
        self
    }

    /// Adımın deneme politikasını belirler.
    pub fn with_policy(mut self, policy: StepPolicy) -> Self {
        self.policy = policy;
        self
    }
}

/// Kuruluşta doğrulanan, çalışanlar arasında paylaşılabilen işleme hattı.
pub struct Pipeline {
    pub(crate) steps: Vec<Step>,
}

impl Pipeline {
    /// Sırayı, paketlemeyi, yedek türlerini ve deneme sınırlarını doğrular.
    pub fn new(steps: Vec<Step>) -> Result<Self, PipelineError> {
        if steps.is_empty() {
            return Err(PipelineError::Empty);
        }
        let mut previous = None;
        for step in &steps {
            if step.policy.max_attempts == 0 {
                return Err(PipelineError::ZeroAttempts);
            }
            if step.policy.timeout.is_zero() {
                return Err(PipelineError::ZeroTimeout);
            }
            let kind = step.stages[0].kind();
            if step.stages.iter().any(|stage| stage.kind() != kind) {
                return Err(PipelineError::FallbackKindMismatch);
            }
            let rank = stage_rank(kind);
            if previous.is_some_and(|value| value >= rank) {
                return Err(PipelineError::InvalidOrder);
            }
            previous = Some(rank);
        }
        if previous != Some(stage_rank(StageKind::Package)) {
            return Err(PipelineError::MissingPackage);
        }
        Ok(Self { steps })
    }
}

fn stage_rank(kind: StageKind) -> u8 {
    match kind {
        StageKind::Ingest => 0,
        StageKind::Perceive => 1,
        StageKind::Fit => 2,
        StageKind::Refine => 3,
        StageKind::Texture => 4,
        StageKind::Package => 5,
    }
}
