use naso_contracts::{
    CAPTURE_SCHEMA_VERSION, CaptureValidation, IngestedPhoto, IngestedPhotos, IssueCode,
    PerceivedPhotos, Severity, ValidationIssue, ViewLabel,
};

use crate::{head_pose, quality};

/// Çekimde gerekli görünümler ve yüz bölgesi kalite eşikleri.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationConfig {
    /// Yüz bulunan fotoğraflarla karşılanması gereken görünümler.
    pub required_views: Vec<ViewLabel>,
    /// Yüz kutusunun en küçük kabul edilen uzun kenarı, piksel.
    pub min_face_px: f64,
    /// En küçük Laplacian varyansı.
    pub min_sharpness: f64,
    /// En küçük ortalama luma.
    pub min_mean_luma: f64,
    /// En büyük ortalama luma.
    pub max_mean_luma: f64,
    /// Luması en az 250 olan piksellerin en büyük oranı.
    pub max_clipped_fraction: f64,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            required_views: vec![ViewLabel::Front],
            min_face_px: 300.0,
            min_sharpness: 30.0,
            min_mean_luma: 50.0,
            max_mean_luma: 205.0,
            max_clipped_fraction: 0.2,
        }
    }
}

fn raw_view(yaw: f64, pitch: f64) -> ViewLabel {
    if pitch <= -30.0 && yaw.abs() < 30.0 {
        ViewLabel::Basal
    } else if yaw.abs() < 25.0 {
        ViewLabel::Front
    } else if yaw.abs() <= 60.0 {
        if yaw < 0.0 {
            ViewLabel::LeftOblique
        } else {
            ViewLabel::RightOblique
        }
    } else if yaw < 0.0 {
        ViewLabel::LeftProfile
    } else {
        ViewLabel::RightProfile
    }
}

pub(crate) fn compatible(view: ViewLabel, yaw: f64, pitch: f64) -> bool {
    match view {
        ViewLabel::Front => yaw.abs() <= 30.0 && pitch > -30.0,
        ViewLabel::LeftOblique => (-70.0..=-20.0).contains(&yaw) && pitch > -30.0,
        ViewLabel::RightOblique => (20.0..=70.0).contains(&yaw) && pitch > -30.0,
        ViewLabel::LeftProfile => yaw <= -45.0,
        ViewLabel::RightProfile => yaw >= 45.0,
        ViewLabel::Basal => pitch <= -15.0 && yaw.abs() <= 30.0,
    }
}

fn mirror(view: ViewLabel) -> ViewLabel {
    match view {
        ViewLabel::LeftOblique => ViewLabel::RightOblique,
        ViewLabel::RightOblique => ViewLabel::LeftOblique,
        ViewLabel::LeftProfile => ViewLabel::RightProfile,
        ViewLabel::RightProfile => ViewLabel::LeftProfile,
        other => other,
    }
}

pub(crate) fn detected_view(requested: Option<ViewLabel>, yaw: f64, pitch: f64) -> ViewLabel {
    if let Some(view) = requested {
        if compatible(view, yaw, pitch) {
            return view;
        }
        if compatible(mirror(view), yaw, pitch) {
            return mirror(view);
        }
    }
    raw_view(yaw, pitch)
}

fn name(view: ViewLabel) -> &'static str {
    match view {
        ViewLabel::Front => "ön",
        ViewLabel::LeftOblique => "sol çapraz",
        ViewLabel::RightOblique => "sağ çapraz",
        ViewLabel::LeftProfile => "sol profil",
        ViewLabel::RightProfile => "sağ profil",
        ViewLabel::Basal => "alttan",
    }
}

/// Girdi ve algılama fotoğraflarını aşamanın koruduğu sırayla eşleştirerek
/// açıları, etkin görünümü ve sıralı doğrulama bulgularını üretir.
/// Dejenere landmark'larda açı ve algılanan görünüm boş bırakılır.
pub fn validate_capture(
    photos: &IngestedPhotos,
    perceived: &PerceivedPhotos,
    config: &ValidationConfig,
) -> CaptureValidation {
    validate_photos(&photos.photos, perceived, config)
}

pub(crate) fn validate_photos<'a>(
    photos: impl IntoIterator<Item = &'a IngestedPhoto>,
    perceived: &PerceivedPhotos,
    config: &ValidationConfig,
) -> CaptureValidation {
    let mut result = CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: Vec::with_capacity(perceived.photos.len()),
        issues: Vec::new(),
    };
    for (index, photo) in photos.into_iter().enumerate() {
        let mut info = photo.info.clone();
        info.yaw_deg = None;
        info.pitch_deg = None;
        info.roll_deg = None;
        info.detected_view = None;
        let perceived = perceived.photos.get(index);
        let face = perceived.and_then(|p| p.face.as_ref());
        if let Some(pose) = face.and_then(|f| head_pose(&f.landmarks)) {
            info.yaw_deg = Some(pose.yaw_deg);
            info.pitch_deg = Some(pose.pitch_deg);
            info.roll_deg = Some(pose.roll_deg);
            info.detected_view = Some(detected_view(
                info.requested_view,
                pose.yaw_deg,
                pose.pitch_deg,
            ));
        }
        let view = info.detected_view.or(info.requested_view);
        let mut warn = |code, message: String| {
            result.issues.push(ValidationIssue {
                code,
                severity: Severity::Warning,
                message,
                view,
                file_id: Some(info.file_id.clone()),
            })
        };
        if face.is_none() {
            let message = if matches!(
                info.requested_view,
                Some(ViewLabel::LeftProfile | ViewLabel::RightProfile | ViewLabel::Basal)
            ) {
                "Bu görünümde yüz otomatik olarak doğrulanamadı; fotoğrafı gözle kontrol edin."
            } else {
                "Fotoğrafta yüz bulunamadı."
            };
            warn(IssueCode::NoFace, message.into());
        }
        if perceived.is_some_and(|p| p.face_count > 1) {
            warn(
                IssueCode::MultipleFaces,
                "Fotoğrafta birden çok yüz var; en belirgin yüz kullanıldı.".into(),
            );
        }
        if let Some(q) = face.and_then(|f| quality::measure(photo, f.detection.bbox)) {
            for (condition, code, message) in quality_warnings(&q, config) {
                if condition {
                    warn(code, message.into());
                }
            }
        }
        if let (Some(requested), Some(detected)) = (info.requested_view, info.detected_view)
            && requested != detected
        {
            warn(
                IssueCode::WrongSlot,
                format!(
                    "Fotoğraf “{}” olarak işaretlenmiş ama “{}” görünüyor; algılanan görünüm kullanılacak.",
                    name(requested),
                    name(detected)
                ),
            );
        }
        result.photos.push(info);
    }
    for &required in &config.required_views {
        let available = result.photos.iter().enumerate().any(|(i, p)| {
            perceived.photos.get(i).is_some_and(|p| p.face.is_some())
                && p.detected_view.or(p.requested_view) == Some(required)
        });
        if !available {
            let file_id = result
                .photos
                .iter()
                .enumerate()
                .find(|(i, p)| {
                    p.requested_view == Some(required)
                        && perceived.photos.get(*i).is_none_or(|p| p.face.is_none())
                })
                .map(|(_, p)| p.file_id.clone());
            result.issues.push(ValidationIssue {
                code: IssueCode::MissingRequiredView,
                severity: Severity::Blocking,
                message: format!(
                    "Zorunlu “{}” fotoğrafı eksik veya kullanılamıyor.",
                    name(required)
                ),
                view: Some(required),
                file_id,
            });
        }
    }
    result
}

pub(crate) fn quality_warnings(
    quality: &quality::Quality,
    config: &ValidationConfig,
) -> [(bool, IssueCode, &'static str); 4] {
    [
        (
            quality.face_px < config.min_face_px,
            IssueCode::FaceTooSmall,
            "Yüz fotoğrafta çok küçük görünüyor; daha yakından çekin.",
        ),
        (
            quality.sharpness < config.min_sharpness,
            IssueCode::Blurry,
            "Fotoğraf bulanık görünüyor; yeniden çekin.",
        ),
        (
            quality.mean_luma < config.min_mean_luma,
            IssueCode::TooDark,
            "Fotoğraf çok karanlık; daha aydınlık bir ortamda yeniden çekin.",
        ),
        (
            quality.mean_luma > config.max_mean_luma
                || quality.clipped_fraction > config.max_clipped_fraction,
            IssueCode::TooBright,
            "Fotoğraf çok parlak; ışığı azaltıp yeniden çekin.",
        ),
    ]
}

#[cfg(test)]
#[path = "validation_tests.rs"]
mod tests;
