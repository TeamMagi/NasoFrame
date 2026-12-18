use std::cmp::Ordering;

use naso_contracts::{
    ErrorCode, ErrorInfo, FrameSource, IngestedPhoto, IngestedPhotos, MediaInput, PerceivedPhoto,
    PhotoInfo, QualityMode, SelectedVideoFrame, StageContext, StageError, StageKind, ViewLabel,
};
use naso_imaging::{MediaSource, VideoFrame, sample_stored_video};

use crate::{
    ValidationConfig, head_pose, quality,
    validation::{compatible, detected_view, quality_warnings},
};

const SLOTS: [(ViewLabel, f64, f64); 6] = [
    (ViewLabel::Front, 0.0, 0.0),
    (ViewLabel::LeftOblique, -20.0, 0.0),
    (ViewLabel::RightOblique, 20.0, 0.0),
    (ViewLabel::LeftProfile, -65.0, 0.0),
    (ViewLabel::RightProfile, 65.0, 0.0),
    (ViewLabel::Basal, 0.0, -30.0),
];

struct Rank {
    angle_distance: f64,
    roll: f64,
    sharpness: f64,
}

impl Rank {
    fn compare(&self, other: &Self) -> Ordering {
        self.angle_distance
            .total_cmp(&other.angle_distance)
            .then(self.roll.total_cmp(&other.roll))
            .then(other.sharpness.total_cmp(&self.sharpness))
    }
}

struct Candidate {
    rank: Rank,
    frame: SelectedVideoFrame,
    detection: PerceivedPhoto,
}

pub(crate) fn select(
    input: &IngestedPhotos,
    perceived: &[PerceivedPhoto],
    source: &dyn MediaSource,
    config: &ValidationConfig,
    ctx: &StageContext,
    mut perceive: impl FnMut(&IngestedPhoto) -> Result<PerceivedPhoto, StageError>,
) -> Result<(Vec<SelectedVideoFrame>, Vec<PerceivedPhoto>), StageError> {
    let occupied = SLOTS.map(|(slot, _, _)| {
        input
            .photos
            .iter()
            .zip(perceived)
            .any(|(photo, detection)| {
                detection.face.as_ref().is_some_and(|face| {
                    let requested = photo.info.requested_view;
                    head_pose(&face.landmarks)
                        .map(|pose| detected_view(requested, pose.yaw_deg, pose.pitch_deg))
                        .or(requested)
                        == Some(slot)
                })
            })
    });
    if occupied.iter().all(|slot| *slot) {
        return Ok((Vec::new(), Vec::new()));
    }
    let count = match ctx.request().quality {
        QualityMode::Fast => 12,
        QualityMode::High => 24,
    };
    let mut winners: [Option<Candidate>; SLOTS.len()] = std::array::from_fn(|_| None);
    for (index, media) in input.videos.iter().enumerate() {
        sample_stored_video(source, &media.file_id, count, ctx.cancel(), |decoded| {
            let timestamp_ms = decoded.timestamp_ms;
            let mut photo = photo_info(media, decoded);
            let detection = perceive(&photo)?;
            if let Some((slot, rank)) = rank_candidate(&photo, &detection, config, &occupied)
                && winners[slot]
                    .as_ref()
                    .is_none_or(|other| rank.compare(&other.rank).is_lt())
            {
                photo.info.requested_view = Some(SLOTS[slot].0);
                winners[slot] = Some(Candidate {
                    rank,
                    frame: SelectedVideoFrame {
                        timestamp_ms,
                        photo,
                    },
                    detection,
                });
            }
            Ok(())
        })
        .map_err(|mut error| {
            error.info.stage = Some(StageKind::Perceive);
            error.info.file_id = Some(media.file_id.clone());
            error.info.view = media.view;
            error
        })?;
        ctx.report_progress(0.5 + 0.49 * (index + 1) as f32 / input.videos.len() as f32);
    }
    Ok(winners
        .into_iter()
        .flatten()
        .map(|winner| (winner.frame, winner.detection))
        .unzip())
}

fn rank_candidate(
    photo: &IngestedPhoto,
    detection: &PerceivedPhoto,
    config: &ValidationConfig,
    occupied: &[bool; SLOTS.len()],
) -> Option<(usize, Rank)> {
    if detection.face_count != 1 {
        return None;
    }
    let face = detection.face.as_ref()?;
    let pose = head_pose(&face.landmarks)?;
    let (slot, distance) = nearest_slot(pose.yaw_deg, pose.pitch_deg, occupied)?;
    let quality = quality::measure(photo, face.detection.bbox)?;
    if quality_warnings(&quality, config)
        .into_iter()
        .any(|issue| issue.0)
    {
        return None;
    }
    Some((
        slot,
        Rank {
            angle_distance: distance,
            roll: pose.roll_deg.abs(),
            sharpness: quality.sharpness,
        },
    ))
}

fn nearest_slot(yaw: f64, pitch: f64, occupied: &[bool; SLOTS.len()]) -> Option<(usize, f64)> {
    SLOTS
        .iter()
        .enumerate()
        .filter(|(index, (slot, _, _))| !occupied[*index] && compatible(*slot, yaw, pitch))
        .map(|(index, (_, target_yaw, target_pitch))| {
            (index, (yaw - target_yaw).hypot(pitch - target_pitch))
        })
        .min_by(|left, right| left.1.total_cmp(&right.1))
}

fn photo_info(input: &MediaInput, frame: VideoFrame) -> IngestedPhoto {
    IngestedPhoto {
        info: PhotoInfo {
            file_id: input.file_id.clone(),
            source: FrameSource::VideoFrame,
            width: frame.width,
            height: frame.height,
            exif_orientation: 1,
            intrinsics: None,
            intrinsics_source: None,
            requested_view: None,
            detected_view: None,
            yaw_deg: None,
            pitch_deg: None,
            roll_deg: None,
        },
        rgb: frame.rgb,
    }
}

pub(crate) fn video_error(code: ErrorCode, message: &str) -> StageError {
    StageError {
        info: ErrorInfo {
            code,
            message: message.to_owned(),
            stage: Some(StageKind::Perceive),
            file_id: None,
            view: None,
            retryable: code == ErrorCode::Internal,
        },
        detail: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angle_selection_respects_photo_slots() {
        let available = [false; SLOTS.len()];
        for (yaw, pitch, expected) in [
            (0.0, 0.0, ViewLabel::Front),
            (-20.0, 0.0, ViewLabel::LeftOblique),
            (20.0, 0.0, ViewLabel::RightOblique),
            (-65.0, 0.0, ViewLabel::LeftProfile),
            (65.0, 0.0, ViewLabel::RightProfile),
            (0.0, -30.0, ViewLabel::Basal),
        ] {
            let index = nearest_slot(yaw, pitch, &available).unwrap().0;
            assert_eq!(SLOTS[index].0, expected);
        }
        let mut occupied = available;
        occupied[0] = true;
        assert!(nearest_slot(0.0, 0.0, &occupied).is_none());
        assert_eq!(nearest_slot(20.0, 0.0, &occupied).unwrap().0, 2);
    }

    #[test]
    fn equal_angles_prefer_upright_and_sharper_frames() {
        let rank = |roll, sharpness| Rank {
            angle_distance: 3.0,
            roll,
            sharpness,
        };
        assert!(rank(1.0, 40.0).compare(&rank(2.0, 80.0)).is_lt());
        assert!(rank(1.0, 80.0).compare(&rank(1.0, 40.0)).is_lt());
    }
}
