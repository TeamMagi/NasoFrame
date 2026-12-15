use crate::error::{validate_field, validate_version};
use crate::{ContractError, Intrinsics, IntrinsicsSource};

/// Videodan rekonstrüksiyon girdi sözleşmesinin sürümü.
pub const RECON_INPUT_SCHEMA_VERSION: u32 = 1;

/// Kare piksellerinin dik göstermek için saat yönünde döndürülmesi gereken açı.
///
/// Telefon videosunun yön meta verisinden gelir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum FrameRotation {
    /// Döndürme yok.
    None,
    /// Saat yönünde 90 derece.
    Cw90,
    /// 180 derece.
    Cw180,
    /// Saat yönünde 270 derece.
    Cw270,
}

/// Çözülmüş tek video karesi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct VideoFrameRef {
    /// Videodaki kare sırası.
    pub index: u32,
    /// Kare zaman damgası; milisaniye.
    pub timestamp_ms: f64,
    /// Kare dosyasının kimliği; hasta verisi içermez.
    pub file_id: String,
}

/// Videodan rekonstrüksiyon girdisi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ReconInput {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Kaynak video dosyasının kimliği.
    pub video_file_id: String,
    /// Ham kare genişliği; dönüşten önce, piksel.
    pub width: u32,
    /// Ham kare yüksekliği; dönüşten önce, piksel.
    pub height: u32,
    /// Karelerin dik gösterilmesi için gereken döndürme.
    pub rotation: FrameRotation,
    /// Ham kare çerçevesinde OpenCV pinhole içselleri.
    pub intrinsics: Option<Intrinsics>,
    /// İçsellerin kaynağı.
    pub intrinsics_source: Option<IntrinsicsSource>,
    /// Saniyedeki kare sayısı.
    pub fps: f64,
    /// Çözülmüş kareler.
    pub frames: Vec<VideoFrameRef>,
}

impl ReconInput {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_version(self.schema_version, RECON_INPUT_SCHEMA_VERSION)?;
        validate_field(!self.video_file_id.is_empty(), "video_file_id")?;
        validate_field(self.width > 0, "width")?;
        validate_field(self.height > 0, "height")?;
        validate_field(self.fps.is_finite() && self.fps > 0.0, "fps")?;
        validate_field(self.frames.len() >= 2, "frames")?;
        for (i, frame) in self.frames.iter().enumerate() {
            validate_field(!frame.file_id.is_empty(), "frames.file_id")?;
            validate_field(
                frame.timestamp_ms.is_finite() && frame.timestamp_ms >= 0.0,
                "frames.timestamp_ms",
            )?;
            if i > 0 {
                let prev = &self.frames[i - 1];
                validate_field(frame.index > prev.index, "frames.index")?;
                validate_field(
                    frame.timestamp_ms >= prev.timestamp_ms,
                    "frames.timestamp_ms",
                )?;
            }
        }
        if let Some(k) = &self.intrinsics {
            validate_field(k.fx.is_finite() && k.fx > 0.0, "intrinsics.fx")?;
            validate_field(k.fy.is_finite() && k.fy > 0.0, "intrinsics.fy")?;
            validate_field(k.cx.is_finite(), "intrinsics.cx")?;
            validate_field(k.cy.is_finite(), "intrinsics.cy")?;
            validate_field(self.intrinsics_source.is_some(), "intrinsics_source")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> ReconInput {
        ReconInput {
            schema_version: RECON_INPUT_SCHEMA_VERSION,
            video_file_id: "video-1".into(),
            width: 1920,
            height: 1080,
            rotation: FrameRotation::Cw90,
            intrinsics: Some(Intrinsics {
                fx: 1500.0,
                fy: 1500.0,
                cx: 960.0,
                cy: 540.0,
            }),
            intrinsics_source: Some(IntrinsicsSource::Exif),
            fps: 30.0,
            frames: (0..3)
                .map(|i| VideoFrameRef {
                    index: i * 2,
                    timestamp_ms: f64::from(i) * 66.0,
                    file_id: format!("frame-{i}"),
                })
                .collect(),
        }
    }

    fn rejects(mutate: impl FnOnce(&mut ReconInput), field: &str) {
        let mut input = valid();
        mutate(&mut input);
        assert_eq!(
            input.validate(),
            Err(ContractError::InvalidValue(field.into()))
        );
    }

    #[test]
    fn valid_passes() {
        valid().validate().unwrap();
        let mut no_k = valid();
        no_k.intrinsics = None;
        no_k.intrinsics_source = None;
        no_k.validate().unwrap();
    }

    #[test]
    fn rejects_version() {
        let mut input = valid();
        input.schema_version = 2;
        assert_eq!(
            input.validate(),
            Err(ContractError::UnsupportedVersion {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn rejects_size_and_fps() {
        rejects(|i| i.width = 0, "width");
        rejects(|i| i.height = 0, "height");
        rejects(|i| i.fps = 0.0, "fps");
        rejects(|i| i.fps = f64::NAN, "fps");
        rejects(|i| i.fps = f64::INFINITY, "fps");
        rejects(|i| i.video_file_id.clear(), "video_file_id");
    }

    #[test]
    fn rejects_frames() {
        rejects(|i| i.frames.truncate(1), "frames");
        rejects(|i| i.frames[1].index = i.frames[0].index, "frames.index");
        rejects(|i| i.frames[2].index = 0, "frames.index");
        rejects(
            |i| i.frames[1].timestamp_ms = f64::NAN,
            "frames.timestamp_ms",
        );
        rejects(|i| i.frames[0].timestamp_ms = -1.0, "frames.timestamp_ms");
        rejects(
            |i| i.frames[2].timestamp_ms = f64::INFINITY,
            "frames.timestamp_ms",
        );
        rejects(
            |i| {
                i.frames[0].timestamp_ms = 100.0;
                i.frames[1].timestamp_ms = 50.0;
            },
            "frames.timestamp_ms",
        );
        rejects(|i| i.frames[1].file_id.clear(), "frames.file_id");
    }

    #[test]
    fn rejects_intrinsics() {
        rejects(|i| i.intrinsics.as_mut().unwrap().fx = 0.0, "intrinsics.fx");
        rejects(
            |i| i.intrinsics.as_mut().unwrap().fy = f64::NAN,
            "intrinsics.fy",
        );
        rejects(
            |i| i.intrinsics.as_mut().unwrap().cx = f64::INFINITY,
            "intrinsics.cx",
        );
        rejects(
            |i| i.intrinsics.as_mut().unwrap().cy = f64::NAN,
            "intrinsics.cy",
        );
        rejects(|i| i.intrinsics_source = None, "intrinsics_source");
    }

    #[test]
    fn json_round_trip() {
        let input = valid();
        let json = serde_json::to_string(&input).unwrap();
        let back: ReconInput = serde_json::from_str(&json).unwrap();
        assert_eq!(back, input);
    }

    #[test]
    fn rotation_is_snake_case() {
        for (rotation, text) in [
            (FrameRotation::None, "\"none\""),
            (FrameRotation::Cw90, "\"cw90\""),
            (FrameRotation::Cw180, "\"cw180\""),
            (FrameRotation::Cw270, "\"cw270\""),
        ] {
            assert_eq!(serde_json::to_string(&rotation).unwrap(), text);
        }
    }
}
