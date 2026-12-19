//! Video boyutu, iptal ve yerleşik çözücü yön sınaması.

use naso_contracts::{CancelToken, ErrorCode};
use naso_imaging::{MAX_VIDEO_BYTES, MediaSource, sample_stored_video, sample_video};
use naso_store::StoreError;

struct OversizedVideo;

impl MediaSource for OversizedVideo {
    fn size(&self, _: &str) -> Result<u64, StoreError> {
        Ok(MAX_VIDEO_BYTES + 1)
    }

    fn read(&self, _: &str) -> Result<Vec<u8>, StoreError> {
        panic!("Boyut sınırını aşan dosya okunmamalı.");
    }
}

#[test]
fn size_and_cancel_are_checked_before_decoding() {
    let cancel = CancelToken::new();
    let result = sample_stored_video(&OversizedVideo, "video", 4, &cancel, |_| Ok(()));
    assert_eq!(result.unwrap_err().info.code, ErrorCode::InvalidInput);
    cancel.cancel();
    let result = sample_video(vec![0], 4, &cancel, |_| Ok(()));
    assert_eq!(result.unwrap_err().info.code, ErrorCode::Cancelled);
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[test]
fn native_decoder_applies_track_orientation_and_preserves_time_order() {
    let fixture = include_bytes!("fixtures/rotated-quadrants.mp4");
    let mut times = Vec::new();
    sample_video(fixture.to_vec(), 4, &CancelToken::new(), |frame| {
        assert_eq!((frame.width, frame.height), (40, 64));
        let channel = |x: usize, y: usize| &frame.rgb[(y * 40 + x) * 3..(y * 40 + x) * 3 + 3];
        let blue = channel(10, 16);
        assert!(blue[2] > 170 && blue[0] < 70 && blue[1] < 70);
        let red = channel(30, 16);
        assert!(red[0] > 170 && red[1] < 70 && red[2] < 70);
        let yellow = channel(10, 48);
        assert!(yellow[0] > 170 && yellow[1] > 170 && yellow[2] < 70);
        let green = channel(30, 48);
        assert!(green[1] > 170 && green[0] < 70 && green[2] < 70);
        times.push(frame.timestamp_ms);
        Ok(())
    })
    .unwrap();
    assert!(times.len() >= 2);
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
}
