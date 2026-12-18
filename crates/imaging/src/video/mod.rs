use std::sync::Arc;

use naso_contracts::{CancelToken, ErrorCode, StageError, StageKind};
use naso_store::StoreError;

use crate::{MediaSource, decode::error};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

/// Bellekten çözülebilen tek klibin sıkıştırılmış bayt sınırı.
pub const MAX_VIDEO_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SAMPLES: usize = 24;
const MAX_DIMENSION: u32 = 4096;
const MAX_PIXELS: u64 = 4096 * 2160;

/// Kaynak videodan zaman damgasıyla alınan, yönü düzeltilmiş RGB8 kare.
pub struct VideoFrame {
    /// Düzeltilmiş genişlik, piksel.
    pub width: u32,
    /// Düzeltilmiş yükseklik, piksel.
    pub height: u32,
    /// Klip başlangıcına göre kare zamanı, milisaniye.
    pub timestamp_ms: u64,
    /// Üst satırdan başlayan, boşluksuz RGB8 baytları.
    pub rgb: Vec<u8>,
}

type Visitor<'a> = dyn FnMut(VideoFrame) -> Result<(), StageError> + 'a;

/// Boyutu depoda denetleyip doğrulanmış video baytlarını yalnız belleğe okur.
pub fn sample_stored_video(
    source: &dyn MediaSource,
    id: &str,
    count: usize,
    cancel: &CancelToken,
    emit: impl FnMut(VideoFrame) -> Result<(), StageError>,
) -> Result<(), StageError> {
    cancel.check()?;
    let store_error = |failure| {
        if matches!(failure, StoreError::NotFound) {
            error(ErrorCode::NotFound, "Video dosyası bulunamadı.")
        } else {
            error(ErrorCode::Internal, "Video dosyası okunamadı.")
        }
    };
    if source.size(id).map_err(store_error)? > MAX_VIDEO_BYTES {
        return Err(error(
            ErrorCode::InvalidInput,
            "Kare seçimi için video boyutu 128 MiB sınırını aşıyor.",
        ));
    }
    sample_video(source.read(id).map_err(store_error)?, count, cancel, emit)
}

/// Videoyu işletim sistemi çözücüsüyle bellekte örnekler ve her kareyi bir kez teslim eder.
/// Başarılı bir çözümleme en az bir kare teslim eder. İptal veya ziyaretçi hatası yayılır.
pub fn sample_video(
    data: Vec<u8>,
    count: usize,
    cancel: &CancelToken,
    mut emit: impl FnMut(VideoFrame) -> Result<(), StageError>,
) -> Result<(), StageError> {
    cancel.check()?;
    if data.is_empty() || data.len() as u64 > MAX_VIDEO_BYTES || !(1..=MAX_SAMPLES).contains(&count)
    {
        return Err(invalid_video());
    }
    let mut delivered = 0;
    platform::sample(Arc::new(data), count, cancel, &mut |frame| {
        cancel.check()?;
        if delivered == count || frame.rgb.len() != frame_bytes(frame.width, frame.height)? {
            return Err(invalid_video());
        }
        emit(frame)?;
        delivered += 1;
        Ok(())
    })?;
    cancel.check()?;
    if delivered == 0 {
        return Err(invalid_video());
    }
    Ok(())
}

fn invalid_video() -> StageError {
    let mut failure = error(
        ErrorCode::InvalidInput,
        "Video çözülemedi veya işleme sınırlarına uymuyor.",
    );
    failure.info.stage = Some(StageKind::Perceive);
    failure
}

fn frame_bytes(width: u32, height: u32) -> Result<usize, StageError> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION || pixels > MAX_PIXELS {
        return Err(invalid_video());
    }
    usize::try_from(pixels * 3).map_err(|_| invalid_video())
}

#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn sample_times_ms(duration_ms: u64, count: usize) -> Vec<u64> {
    let count = (count as u64).min(duration_ms.max(1));
    (0..count)
        .map(|index| (u128::from(duration_ms) * u128::from(index) / u128::from(count)) as u64)
        .collect()
}

#[cfg(any(test, target_os = "windows"))]
fn rotate_clockwise(mut frame: VideoFrame, degrees: u32) -> Result<VideoFrame, StageError> {
    if degrees == 0 {
        return Ok(frame);
    }
    let rgb = image::RgbImage::from_raw(frame.width, frame.height, frame.rgb)
        .ok_or_else(invalid_video)?;
    let rotated = match degrees {
        90 => image::imageops::rotate90(&rgb),
        180 => image::imageops::rotate180(&rgb),
        270 => image::imageops::rotate270(&rgb),
        _ => return Err(invalid_video()),
    };
    (frame.width, frame.height) = rotated.dimensions();
    frame.rgb = rotated.into_raw();
    Ok(frame)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::*;

    pub(super) fn sample(
        _data: Arc<Vec<u8>>,
        _count: usize,
        _cancel: &CancelToken,
        _emit: &mut Visitor<'_>,
    ) -> Result<(), StageError> {
        let mut failure = error(
            ErrorCode::ModelUnavailable,
            "Bu platformda video çözümleme kullanılamıyor.",
        );
        failure.info.stage = Some(StageKind::Perceive);
        Err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_stay_distinct_and_before_end() {
        assert_eq!(sample_times_ms(1000, 4), [0, 250, 500, 750]);
        assert_eq!(sample_times_ms(2, 24), [0, 1]);
    }

    #[test]
    fn turns_upper_left_pixel_to_upper_right() {
        let frame = VideoFrame {
            width: 2,
            height: 2,
            timestamp_ms: 17,
            rgb: vec![255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        let rotated = rotate_clockwise(frame, 90).unwrap();
        assert_eq!(rotated.timestamp_ms, 17);
        assert_eq!(&rotated.rgb[3..6], &[255, 0, 0]);
        assert!(frame_bytes(4096, 4096).is_err());
    }
}
