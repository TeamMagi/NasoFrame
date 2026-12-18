use super::*;
use crate::geometry_tests::{photo, pre};
use naso_contracts::{
    CancelToken, CaptureValidation, IssueCode, JobId, JobRequest, QualityMode, ViewLabel,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct Fake {
    output: BTreeMap<String, Tensor>,
    error: Option<Error>,
    calls: Arc<AtomicUsize>,
}

impl Network for Fake {
    fn run(&self, input: BTreeMap<String, Tensor>) -> Result<BTreeMap<String, Tensor>, Error> {
        assert_eq!(input.len(), 1);
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(self.output.clone())
    }
}

fn tensor(shape: &[usize], values: Vec<f32>) -> Tensor {
    Tensor {
        shape: shape.into(),
        data: TensorData::F32(values),
    }
}

fn stage(count: usize, presence: f32, error: Option<Error>) -> (PerceiveStage, Arc<AtomicUsize>) {
    let mut boxes = vec![0.0; 896 * 16];
    let mut scores = vec![-100.0; 896];
    // İki uzak kutu; ilk kutu en yüksek skorludur.
    for (index, score) in [(0, 4.0), (510, 2.0)].into_iter().take(count) {
        boxes[index * 16 + 2] = 16.0;
        boxes[index * 16 + 3] = 16.0;
        boxes[index * 16 + 6] = 8.0;
        scores[index] = score;
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let detector = Model {
        input: "input".into(),
        preprocess: pre(128, true),
        network: Box::new(Fake {
            output: BTreeMap::from([
                ("regressors".into(), tensor(&[1, 896, 16], boxes)),
                ("classificators".into(), tensor(&[1, 896, 1], scores)),
            ]),
            error,
            calls: calls.clone(),
        }),
    };
    let landmarker = Model {
        input: "input".into(),
        preprocess: pre(256, false),
        network: Box::new(Fake {
            output: BTreeMap::from([
                (
                    "Identity".into(),
                    tensor(&[1, 1, 1, 1434], [128.0, 128.0, 0.0].repeat(478)),
                ),
                ("Identity_1".into(), tensor(&[1, 1, 1, 1], vec![presence])),
            ]),
            error: None,
            calls: calls.clone(),
        }),
    };
    (
        PerceiveStage {
            detector,
            landmarker,
            validation_config: ValidationConfig::default(),
            video_source: None,
        },
        calls,
    )
}

fn context(
    photos: Vec<IngestedPhoto>,
    cancel: CancelToken,
    progress: Arc<dyn Fn(f32) + Send + Sync>,
) -> StageContext {
    let mut artifacts = Artifacts::new();
    artifacts
        .insert(IngestedPhotos {
            photos,
            videos: vec![],
        })
        .unwrap();
    StageContext::new(
        JobId("sentetik-is".into()),
        JobRequest {
            schema_version: 1,
            quality: QualityMode::Fast,
            media: vec![],
        },
        artifacts,
        cancel,
        progress,
    )
}

#[test]
fn yuz_yok_ve_dusuk_presence_no_face_verir() {
    for (count, presence) in [(0, 10.0), (1, -10.0)] {
        let (stage, calls) = stage(count, presence, None);
        let ctx = context(vec![photo(32, 32)], CancelToken::new(), Arc::new(|_| {}));
        let error = stage.run(&ctx).err().unwrap();
        assert_eq!(error.info.code, ErrorCode::NoFace);
        assert_eq!(error.info.message, "Fotoğraflarda yüz bulunamadı.");
        assert_eq!(error.info.stage, Some(StageKind::Perceive));
        assert_eq!(calls.load(Ordering::SeqCst), if count == 0 { 1 } else { 2 });
    }
}

#[test]
fn coklu_yuz_sayisi_en_iyi_yuz_ve_ilerleme() {
    let (stage, calls) = stage(2, 0.0, None);
    assert_eq!(stage.kind(), StageKind::Perceive);
    assert_eq!(stage.name(), "Algılama");
    assert!(stage.needs_gpu());
    let progress = Arc::new(Mutex::new(Vec::new()));
    let observed = progress.clone();
    let ctx = context(
        vec![photo(32, 32), photo(32, 32)],
        CancelToken::new(),
        Arc::new(move |p| observed.lock().unwrap().push(p)),
    );
    let result = stage.run(&ctx).unwrap();
    let photos = &result.require::<PerceivedPhotos>().unwrap().photos;
    assert_eq!(photos.len(), 2);
    for photo in photos {
        assert_eq!(photo.face_count, 2);
        let face = photo.face.as_ref().unwrap();
        assert!(face.detection.score > 0.98);
        assert_eq!(face.landmarks.points.len(), 478);
        assert_eq!(face.landmarks.presence, 0.5);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(*progress.lock().unwrap(), vec![0.0, 0.5, 1.0]);
    let validation = result.require::<CaptureValidation>().unwrap();
    validation.validate().unwrap();
    assert_eq!(validation.photos.len(), 2);
    assert!(
        validation
            .issues
            .iter()
            .any(|i| i.code == IssueCode::MultipleFaces)
    );
}

#[test]
fn engelleyici_dogrulama_asama_hatasi_degil_cikti_olur() {
    let (stage, _) = stage(1, 10.0, None);
    let stage = stage.with_validation_config(ValidationConfig {
        required_views: vec![ViewLabel::Basal],
        ..ValidationConfig::default()
    });
    let ctx = context(vec![photo(32, 32)], CancelToken::new(), Arc::new(|_| {}));
    let result = stage.run(&ctx).unwrap();
    assert!(
        result.require::<PerceivedPhotos>().unwrap().photos[0]
            .face
            .is_some()
    );
    let validation = result.require::<CaptureValidation>().unwrap();
    validation.validate().unwrap();
    assert!(validation.has_blocking());
    assert_eq!(
        validation.issues.last().unwrap().code,
        IssueCode::MissingRequiredView
    );
    assert_eq!(
        validation.issues.last().unwrap().view,
        Some(ViewLabel::Basal)
    );
}

#[test]
fn iptal_baslangicta_ve_fotograflar_arasinda_denetlenir() {
    for initial in [false, true] {
        let (stage, calls) = stage(1, 10.0, None);
        let cancel = CancelToken::new();
        if initial {
            cancel.cancel();
        }
        let trigger = cancel.clone();
        let ctx = context(
            vec![photo(32, 32), photo(32, 32)],
            cancel,
            Arc::new(move |p| {
                if p >= 0.5 {
                    trigger.cancel();
                }
            }),
        );
        let error = stage.run(&ctx).err().unwrap();
        assert_eq!(error.info.code, ErrorCode::Cancelled);
        assert_eq!(error.info.stage, Some(StageKind::Perceive));
        assert_eq!(calls.load(Ordering::SeqCst), if initial { 0 } else { 2 });
    }
}

#[test]
fn cikarim_hatasi_dosya_gorunum_ve_asama_tasir() {
    for (cause, code) in [
        (Error::Runtime, ErrorCode::ModelUnavailable),
        (Error::Gpu, ErrorCode::GpuUnavailable),
        (Error::Internal, ErrorCode::Internal),
    ] {
        let (stage, _) = stage(1, 10.0, Some(cause));
        let ctx = context(vec![photo(32, 32)], CancelToken::new(), Arc::new(|_| {}));
        let error = stage.run(&ctx).err().unwrap();
        assert_eq!(error.info.code, code);
        assert_eq!(error.info.file_id.as_deref(), Some("sentetik"));
        assert_eq!(error.info.view, Some(ViewLabel::Front));
        assert_eq!(error.info.stage, Some(StageKind::Perceive));
        assert!(error.detail.is_none());
    }
}

#[test]
fn eksik_ingest_ve_bos_fotograf_listesi_hatasi() {
    let (stage, _) = stage(0, 0.0, None);
    let mut ctx = context(vec![], CancelToken::new(), Arc::new(|_| {}));
    assert_eq!(stage.run(&ctx).err().unwrap().info.code, ErrorCode::NoFace);
    ctx = StageContext::new(
        JobId("sentetik".into()),
        ctx.request().clone(),
        Artifacts::new(),
        CancelToken::new(),
        Arc::new(|_| {}),
    );
    assert_eq!(
        stage.run(&ctx).err().unwrap().info.stage,
        Some(StageKind::Perceive)
    );
}
