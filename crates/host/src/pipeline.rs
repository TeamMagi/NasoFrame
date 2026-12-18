use std::sync::Arc;

use naso_contracts::{Artifacts, ErrorCode, ErrorInfo, Stage, StageContext, StageError, StageKind};
use naso_imaging::{IngestLimits, IngestStage};
use naso_license::TrustedKeys;
use naso_perceive::{ModelUpdateCache, PerceiveStage, Provider};
use naso_store::FileStore;
use naso_worker::{Pipeline, Step, StepPolicy};

use crate::{HostConfig, HostError};

pub(crate) fn build(config: &HostConfig, files: Arc<FileStore>) -> Result<Pipeline, HostError> {
    let ingest = Step::new(Arc::new(IngestStage::new(
        files.clone(),
        IngestLimits::default(),
    )));
    let perceive = match load_perceive(config) {
        Some(stage) => {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let stage = stage.with_video_source(files);
            Step::new(Arc::new(stage))
        }
        None => {
            tracing::warn!("Yüz algılama modeli yüklenemedi; algılama kullanılamıyor.");
            unavailable(StageKind::Perceive, "Yüz algılama modeli yüklenemedi.")
        }
    };
    let message = "Bu sürümde 3B model oluşturma henüz hazır değil.";
    Pipeline::new(vec![
        ingest,
        perceive,
        unavailable(StageKind::Fit, message),
        unavailable(StageKind::Package, message),
    ])
    .map_err(|_| HostError::Pipeline)
}

fn load_perceive(config: &HostConfig) -> Option<PerceiveStage> {
    let runtime = match &config.ort_library {
        Some(library) => naso_perceive::init_runtime(library),
        None => naso_perceive::init_runtime_from_env(),
    };
    runtime.ok()?;
    let keys: Vec<&str> = config
        .trusted_model_keys
        .iter()
        .map(String::as_str)
        .collect();
    let keys = TrustedKeys::from_hex(&keys).ok()?;
    let cache = ModelUpdateCache::new(config.data_dir.join("model-updates"));
    match cache.load_active(&keys, Provider::Auto) {
        Ok(Some(stage)) => return Some(stage),
        Ok(None) => {}
        Err(_) => tracing::warn!("Güncellenen modeller yüklenemedi; paket içi modeller deneniyor."),
    }
    let root = config.models_root.as_ref()?;
    PerceiveStage::load(root, &keys, Provider::Auto).ok()
}

fn unavailable(kind: StageKind, message: &'static str) -> Step {
    Step::new(Arc::new(UnavailableStage { kind, message })).with_policy(StepPolicy {
        max_attempts: 1,
        ..StepPolicy::default()
    })
}

struct UnavailableStage {
    kind: StageKind,
    message: &'static str,
}

impl Stage for UnavailableStage {
    fn kind(&self) -> StageKind {
        self.kind
    }

    fn name(&self) -> &'static str {
        match self.kind {
            StageKind::Perceive => "Algılama kullanılamıyor",
            StageKind::Fit => "Model oturtma kullanılamıyor",
            _ => "Paketleme kullanılamıyor",
        }
    }

    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        ctx.cancel().check()?;
        Err(StageError {
            info: ErrorInfo {
                code: ErrorCode::ModelUnavailable,
                message: self.message.into(),
                stage: Some(self.kind),
                file_id: None,
                view: None,
                retryable: false,
            },
            detail: None,
        })
    }
}
