//! Aşama zinciri, çıktı deposu ve işbirlikli durdurma testleri.
use naso_contracts::*;
use std::sync::{Arc, Mutex};

fn context(progress: Arc<dyn Fn(f32) + Send + Sync>) -> StageContext {
    StageContext::new(
        JobId("synthetic-job".into()),
        JobRequest {
            schema_version: JOB_SCHEMA_VERSION,
            quality: QualityMode::Fast,
            media: vec![],
        },
        Artifacts::new(),
        CancelToken::new(),
        progress,
    )
}

#[test]
fn artifacts_keep_old_values_and_merge_atomically() {
    let mut artifacts = Artifacts::new();
    artifacts.insert(5_u32).unwrap();
    assert!(artifacts.insert(9_u32).is_err());
    assert_eq!(artifacts.require::<u32>().unwrap(), &5);
    assert!(artifacts.get::<String>().is_none());
    assert!(artifacts.require::<String>().is_err());

    let mut other = Artifacts::new();
    other.insert("Yeni değer".to_string()).unwrap();
    other.insert(12_u32).unwrap();
    assert!(artifacts.merge(other).is_err());
    assert_eq!(artifacts.get::<u32>(), Some(&5));
    assert!(artifacts.get::<String>().is_none());

    let mut other = Artifacts::new();
    other.insert("Başarılı çıktı".to_string()).unwrap();
    artifacts.merge(other).unwrap();
    assert_eq!(artifacts.require::<String>().unwrap(), "Başarılı çıktı");
    artifacts.merge(Artifacts::new()).unwrap();
}

struct Ingest;
impl Stage for Ingest {
    fn kind(&self) -> StageKind {
        StageKind::Ingest
    }
    fn name(&self) -> &'static str {
        "Sentetik alım"
    }
    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        ctx.cancel().check()?;
        assert_eq!(ctx.job_id().0, "synthetic-job");
        assert_eq!(ctx.request().quality, QualityMode::Fast);
        let mut output = Artifacts::new();
        output.insert(3_u32)?;
        Ok(output)
    }
}
struct Fit {
    fail: bool,
}
impl Stage for Fit {
    fn kind(&self) -> StageKind {
        StageKind::Fit
    }
    fn name(&self) -> &'static str {
        "Sentetik oturtma"
    }
    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        let input = ctx.artifacts().require::<u32>()?;
        let mut output = Artifacts::new();
        output.insert(format!("Çıktı: {input}"))?;
        if self.fail {
            // Yerel çıktı üretilmiş olsa bile hata dönünce worker bunu birleştiremez.
            return Err(StageError {
                info: ErrorInfo {
                    code: ErrorCode::InvalidInput,
                    message: "Sentetik hata".into(),
                    stage: Some(self.kind()),
                    file_id: None,
                    view: None,
                    retryable: false,
                },
                detail: None,
            });
        }
        Ok(output)
    }
}
fn run_chain(ctx: &mut StageContext, stages: Vec<Box<dyn Stage>>) -> Result<(), StageError> {
    for stage in stages {
        assert!(!stage.name().is_empty());
        assert!(!stage.needs_gpu());
        let output = stage.run(ctx)?;
        ctx.artifacts_mut().merge(output)?;
    }
    Ok(())
}

#[test]
fn dynamic_stage_chain_only_merges_successful_outputs() {
    for fail in [false, true] {
        let mut ctx = context(Arc::new(|_| {}));
        let stages: Vec<Box<dyn Stage>> = vec![Box::new(Ingest), Box::new(Fit { fail })];
        let result = run_chain(&mut ctx, stages);
        assert_eq!(result.is_err(), fail);
        assert_eq!(ctx.artifacts().get::<u32>(), Some(&3));
        assert_eq!(ctx.artifacts().get::<String>().is_none(), fail);
    }
}

#[test]
fn cancel_first_transition_wins_and_clones_share_state() {
    let token = CancelToken::new();
    assert_eq!(token.state(), CancelState::Running);
    assert!(!token.is_stopped());
    token.check().unwrap();
    let clone = token.clone();
    clone.cancel();
    token.time_out();
    assert_eq!(token.state(), CancelState::Cancelled);
    assert_eq!(clone.check().unwrap_err().info.code, ErrorCode::Cancelled);
    assert!(token.is_stopped());
    let token = CancelToken::new();
    token.time_out();
    token.cancel();
    token.time_out();
    assert_eq!(token.state(), CancelState::TimedOut);
    assert_eq!(token.check().unwrap_err().info.code, ErrorCode::Timeout);
}

#[test]
fn concurrent_stop_requests_have_one_terminal_state() {
    let token = CancelToken::new();
    std::thread::scope(|scope| {
        scope.spawn(|| token.cancel());
        scope.spawn(|| token.time_out());
    });
    let winner = token.state();
    assert_ne!(winner, CancelState::Running);
    token.cancel();
    token.time_out();
    assert_eq!(token.state(), winner);
}

#[test]
fn progress_is_clamped_and_nan_is_ignored() {
    let values = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&values);
    let ctx = context(Arc::new(move |v| sink.lock().unwrap().push(v)));
    for value in [f32::NAN, -0.5, 0.25, 2.0, f32::NEG_INFINITY, f32::INFINITY] {
        ctx.report_progress(value);
    }
    assert_eq!(*values.lock().unwrap(), [0.0, 0.25, 1.0, 0.0, 1.0]);
}
