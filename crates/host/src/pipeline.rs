use std::sync::Arc;

use naso_contracts::{Artifacts, ErrorCode, ErrorInfo, Stage, StageContext, StageError, StageKind};
use naso_imaging::{IngestLimits, IngestStage};
use naso_store::FileStore;
use naso_worker::{Pipeline, Step, StepPolicy};

use crate::{
    HostConfig, HostError,
    lazy_perceive::{LazyPerceiveStage, RealModelLoader},
};
use naso_api::LicenseHandle;
use tokio::runtime::Handle;

pub(crate) fn build(
    config: &HostConfig,
    files: Arc<FileStore>,
    license: Option<LicenseHandle>,
    runtime: Handle,
) -> Result<Pipeline, HostError> {
    let ingest = Step::new(Arc::new(IngestStage::new(
        files.clone(),
        IngestLimits::default(),
    )));
    let perceive = Step::new(Arc::new(LazyPerceiveStage::new(
        Arc::new(RealModelLoader {
            ort_library: config.ort_library.clone(),
            data_dir: config.data_dir.clone(),
            models_root: config.models_root.clone(),
            trusted_model_keys: config.trusted_model_keys.clone(),
            files,
        }),
        license,
        runtime,
    )));
    let message = "Bu sürümde 3B model oluşturma henüz hazır değil.";
    Pipeline::new(vec![
        ingest,
        perceive,
        unavailable(StageKind::Fit, message),
        unavailable(StageKind::Package, message),
    ])
    .map_err(|_| HostError::Pipeline)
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
