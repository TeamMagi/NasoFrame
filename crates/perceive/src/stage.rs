use std::{collections::BTreeMap, path::Path, sync::Arc};

use naso_contracts::{
    Artifacts, ColorOrder, ErrorCode, IngestedPhoto, IngestedPhotos, ModelManifest, PerceivedFace,
    PerceivedPhoto, PerceivedPhotos, Preprocess, SelectedVideoFrames, Stage, StageContext,
    StageError, StageKind, TensorLayout, TensorSpec, TensorType,
};
use naso_imaging::MediaSource;
use naso_license::TrustedKeys;

use crate::{
    Error, ModelKeyAccess, ModelPackage, ModelSession, Provider, Tensor, TensorData,
    ValidationConfig,
    detection::{decode, sigmoid, undo_letterbox, weighted_nms},
    geometry::{Roi, crop, project_landmarks},
    validation::validate_photos,
    video,
};

trait Network: Send + Sync {
    fn run(&self, inputs: BTreeMap<String, Tensor>) -> Result<BTreeMap<String, Tensor>, Error>;
}

impl Network for ModelSession {
    fn run(&self, inputs: BTreeMap<String, Tensor>) -> Result<BTreeMap<String, Tensor>, Error> {
        ModelSession::run(self, inputs)
    }
}

struct Model {
    network: Box<dyn Network>,
    input: String,
    preprocess: Preprocess,
}

/// İmzalı BlazeFace ve Face Mesh V2 paketleriyle fotoğrafları algılayan aşama.
pub struct PerceiveStage {
    detector: Model,
    landmarker: Model,
    validation_config: ValidationConfig,
    video_source: Option<Arc<dyn MediaSource>>,
}

pub(crate) const BUNDLED_MODEL_VERSION: &str = "1.0.0";

fn shape(spec: &TensorSpec, expected: &[u32]) -> bool {
    spec.dtype == TensorType::F32
        && spec.shape == expected.iter().copied().map(Some).collect::<Vec<_>>()
}

pub(crate) fn validate_manifest(manifest: &ModelManifest, detector: bool) -> Result<(), Error> {
    let side = if detector { 128 } else { 256 };
    let pre = &manifest.preprocess;
    if manifest.inputs.len() != 1
        || !shape(&manifest.inputs[0], &[1, side, side, 3])
        || pre.width != side
        || pre.height != side
        || pre.color != ColorOrder::Rgb
        || pre.layout != TensorLayout::Nhwc
    {
        return Err(Error::Incompatible);
    }
    // Eşdeğer ölçek/ortalama gösterimleri kabul edilir, aralık sabittir.
    for c in 0..3 {
        let low = -pre.mean[c] / pre.std[c];
        let high = (255.0 * pre.pixel_scale - pre.mean[c]) / pre.std[c];
        let expected_low = if detector { -1.0 } else { 0.0 };
        if !low.is_finite()
            || !high.is_finite()
            || (low - expected_low).abs() > 1e-5
            || (high - 1.0).abs() > 1e-5
        {
            return Err(Error::Incompatible);
        }
    }
    let expected: &[(&str, &[u32])] = if detector {
        &[
            ("regressors", &[1, 896, 16]),
            ("classificators", &[1, 896, 1]),
        ]
    } else {
        &[
            ("Identity", &[1, 1, 1, 1434]),
            ("Identity_1", &[1, 1, 1, 1]),
        ]
    };
    for (name, dims) in expected {
        if !manifest
            .outputs
            .iter()
            .any(|s| s.name == *name && shape(s, dims))
        {
            return Err(Error::Incompatible);
        }
    }
    for spec in &manifest.outputs {
        if !expected.iter().any(|(name, _)| spec.name == *name)
            && (detector || spec.name != "Identity_2" || !shape(spec, &[1, 1]))
        {
            return Err(Error::Incompatible);
        }
    }
    if manifest.outputs.len() != expected.len()
        && (detector || manifest.outputs.len() != expected.len() + 1)
    {
        return Err(Error::Incompatible);
    }
    Ok(())
}

impl PerceiveStage {
    /// models_root/face_detector/1.0.0 ve models_root/face_landmarker/1.0.0 paketlerini yükler.
    /// ONNX Runtime çağrıdan önce açık kitaplık yoluyla başlatılmış olmalıdır.
    pub fn load(
        models_root: impl AsRef<Path>,
        keys: &TrustedKeys,
        provider: Provider,
    ) -> Result<Self, Error> {
        let detector = ModelPackage::load_version(
            models_root.as_ref(),
            "face_detector",
            BUNDLED_MODEL_VERSION,
            keys,
        )?;
        let landmarker = ModelPackage::load_version(
            models_root.as_ref(),
            "face_landmarker",
            BUNDLED_MODEL_VERSION,
            keys,
        )?;
        Self::from_packages(&detector, &landmarker, provider)
    }

    /// Gömülü çifti güncel anahtar yetkisiyle bellekte çözer ve oturumlarını açar.
    pub fn load_protected(
        models_root: impl AsRef<Path>,
        keys: &TrustedKeys,
        provider: Provider,
        access: &dyn ModelKeyAccess,
    ) -> Result<Self, Error> {
        let detector = ModelPackage::load_version_protected(
            models_root.as_ref(),
            "face_detector",
            BUNDLED_MODEL_VERSION,
            keys,
            access,
        )?;
        let landmarker = ModelPackage::load_version_protected(
            models_root.as_ref(),
            "face_landmarker",
            BUNDLED_MODEL_VERSION,
            keys,
            access,
        )?;
        Self::from_packages(&detector, &landmarker, provider)
    }

    pub(crate) fn from_packages(
        detector: &ModelPackage,
        landmarker: &ModelPackage,
        provider: Provider,
    ) -> Result<Self, Error> {
        validate_manifest(detector.manifest(), true)?;
        validate_manifest(landmarker.manifest(), false)?;
        let model = |package: &ModelPackage| -> Result<Model, Error> {
            Ok(Model {
                network: Box::new(ModelSession::new(package, provider)?),
                input: package.manifest().inputs[0].name.clone(),
                preprocess: package.manifest().preprocess.clone(),
            })
        };
        Ok(Self {
            detector: model(detector)?,
            landmarker: model(landmarker)?,
            validation_config: ValidationConfig::default(),
            video_source: None,
        })
    }

    /// Çekim görünümü ve kalite doğrulaması için eşikleri ayarlar.
    pub fn with_validation_config(mut self, config: ValidationConfig) -> Self {
        self.validation_config = config;
        self
    }

    /// Eksik görünümler için şifreli medya deposundan video kareleri seçer.
    pub fn with_video_source(mut self, source: Arc<dyn MediaSource>) -> Self {
        self.video_source = Some(source);
        self
    }

    fn perceive(
        &self,
        photo: &IngestedPhoto,
        ctx: &StageContext,
    ) -> Result<PerceivedPhoto, StageError> {
        let process = || -> Result<PerceivedPhoto, StageError> {
            let roi = Roi::detector(photo.info.width, photo.info.height);
            let tensor = crop(photo, roi, &self.detector.preprocess, false).map_err(failure)?;
            let outputs = self
                .detector
                .network
                .run(BTreeMap::from([(self.detector.input.clone(), tensor)]))
                .map_err(failure)?;
            ctx.cancel().check()?;
            let mut faces = weighted_nms(
                decode(
                    values(&outputs, "regressors", &[1, 896, 16]).map_err(failure)?,
                    values(&outputs, "classificators", &[1, 896, 1]).map_err(failure)?,
                )
                .map_err(failure)?,
            );
            for face in &mut faces {
                undo_letterbox(face, roi);
            }
            let face_count = faces.len() as u32;
            let face = if let Some(detection) = faces.into_iter().next() {
                let roi = Roi::face(&detection).map_err(failure)?;
                let tensor =
                    crop(photo, roi, &self.landmarker.preprocess, true).map_err(failure)?;
                ctx.cancel().check()?;
                let outputs = self
                    .landmarker
                    .network
                    .run(BTreeMap::from([(self.landmarker.input.clone(), tensor)]))
                    .map_err(failure)?;
                ctx.cancel().check()?;
                let presence = values(&outputs, "Identity_1", &[1, 1, 1, 1]).map_err(failure)?[0];
                if !presence.is_finite() {
                    return Err(failure(Error::Internal));
                }
                let landmarks = project_landmarks(
                    values(&outputs, "Identity", &[1, 1, 1, 1434]).map_err(failure)?,
                    sigmoid(presence),
                    roi,
                )
                .map_err(failure)?;
                if landmarks.presence < 0.5 {
                    None
                } else {
                    Some(PerceivedFace {
                        detection,
                        landmarks,
                    })
                }
            } else {
                None
            };
            Ok(PerceivedPhoto {
                file_id: photo.info.file_id.clone(),
                width: photo.info.width,
                height: photo.info.height,
                face_count,
                face,
            })
        };
        process().map_err(|err| attach(err, Some(photo)))
    }
}

fn values<'a>(
    outputs: &'a BTreeMap<String, Tensor>,
    name: &str,
    expected: &[usize],
) -> Result<&'a [f32], Error> {
    let tensor = outputs.get(name).ok_or(Error::Internal)?;
    let TensorData::F32(values) = &tensor.data else {
        return Err(Error::Internal);
    };
    if tensor.shape != expected || values.len() != expected.iter().product::<usize>() {
        return Err(Error::Internal);
    }
    Ok(values)
}

fn failure(error: Error) -> StageError {
    StageError {
        info: error.into(),
        detail: None,
    }
}

fn attach(mut error: StageError, photo: Option<&IngestedPhoto>) -> StageError {
    error.info.stage = Some(StageKind::Perceive);
    if let Some(photo) = photo {
        error.info.file_id = Some(photo.info.file_id.clone());
        error.info.view = photo.info.requested_view;
    }
    error
}

impl Stage for PerceiveStage {
    fn kind(&self) -> StageKind {
        StageKind::Perceive
    }
    fn name(&self) -> &'static str {
        "Algılama"
    }
    fn needs_gpu(&self) -> bool {
        true
    }

    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        ctx.cancel().check().map_err(|e| attach(e, None))?;
        let input = ctx
            .artifacts()
            .require::<IngestedPhotos>()
            .map_err(|e| attach(e, None))?;
        let mut photos = Vec::with_capacity(input.photos.len());
        let photo_share = if self.video_source.is_some() && !input.videos.is_empty() {
            0.5
        } else {
            1.0
        };
        for (index, photo) in input.photos.iter().enumerate() {
            ctx.cancel().check().map_err(|e| attach(e, Some(photo)))?;
            ctx.report_progress(photo_share * index as f32 / input.photos.len() as f32);
            ctx.cancel().check().map_err(|e| attach(e, Some(photo)))?;
            photos.push(self.perceive(photo, ctx)?);
        }
        ctx.cancel()
            .check()
            .map_err(|e| attach(e, input.photos.last()))?;
        let (frames, video_detections) = match &self.video_source {
            Some(source) if !input.videos.is_empty() => video::select(
                input,
                &photos,
                source.as_ref(),
                &self.validation_config,
                ctx,
                |photo| self.perceive(photo, ctx),
            )?,
            _ if input.photos.is_empty() && !input.videos.is_empty() => {
                return Err(video::video_error(
                    ErrorCode::ModelUnavailable,
                    "Bu platformda video kare seçimi kullanılamıyor.",
                ));
            }
            _ => (Vec::new(), Vec::new()),
        };
        photos.extend(video_detections);
        if photos.iter().all(|p| p.face.is_none()) {
            let mut error = failure(Error::Internal);
            error.info.code = ErrorCode::NoFace;
            error.info.message = if input.videos.is_empty() {
                "Fotoğraflarda yüz bulunamadı."
            } else {
                "Girdilerde kullanılabilir yüz bulunamadı."
            }
            .into();
            return Err(attach(error, None));
        }
        let mut output = Artifacts::new();
        let perceived = PerceivedPhotos { photos };
        let validation = validate_photos(
            input
                .photos
                .iter()
                .chain(frames.iter().map(|frame| &frame.photo)),
            &perceived,
            &self.validation_config,
        );
        output.insert(perceived).map_err(|e| attach(e, None))?;
        output.insert(validation).map_err(|e| attach(e, None))?;
        output
            .insert(SelectedVideoFrames { frames })
            .map_err(|e| attach(e, None))?;
        ctx.report_progress(1.0);
        Ok(output)
    }
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
