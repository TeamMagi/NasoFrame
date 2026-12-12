use naso_contracts::{FaceDetection, FaceLandmarks, IngestedPhoto, Preprocess};

use crate::{Error, Tensor, TensorData};

#[derive(Clone, Copy)]
pub(crate) struct Roi {
    pub(crate) cx: f32,
    pub(crate) cy: f32,
    pub(crate) side: f32,
    pub(crate) theta: f32,
}

impl Roi {
    const MAX_COORDINATE: f32 = 1.0e7;

    fn validate(self) -> Result<(), Error> {
        if [self.cx, self.cy, self.side, self.theta]
            .iter()
            .all(|v| v.is_finite())
            && self.side > 0.0
            && self.cx.abs() <= Self::MAX_COORDINATE
            && self.cy.abs() <= Self::MAX_COORDINATE
            && self.side <= Self::MAX_COORDINATE
        {
            Ok(())
        } else {
            Err(Error::Internal)
        }
    }

    pub(crate) fn detector(width: u32, height: u32) -> Self {
        Self {
            cx: width as f32 / 2.0,
            cy: height as f32 / 2.0,
            side: width.max(height) as f32,
            theta: 0.0,
        }
    }

    pub(crate) fn face(face: &FaceDetection) -> Result<Self, Error> {
        let b = face.bbox;
        let side = (b.x_max - b.x_min).max(b.y_max - b.y_min) * 1.5;
        let theta = (face.keypoints[1][1] - face.keypoints[0][1])
            .atan2(face.keypoints[1][0] - face.keypoints[0][0]);
        let roi = Self {
            cx: (b.x_min + b.x_max) / 2.0,
            cy: (b.y_min + b.y_max) / 2.0,
            side,
            theta,
        };
        roi.validate()?;
        Ok(roi)
    }

    pub(crate) fn project(self, x: f32, y: f32) -> [f32; 2] {
        let (sin, cos) = self.theta.sin_cos();
        [
            self.cx + (x * cos - y * sin) * self.side,
            self.cy + (x * sin + y * cos) * self.side,
        ]
    }
}

// Tam sayı kaynak koordinatı piksel merkezidir; yarım piksel eklenmez.
pub(crate) fn crop(
    photo: &IngestedPhoto,
    roi: Roi,
    pre: &Preprocess,
    replicate: bool,
) -> Result<Tensor, Error> {
    roi.validate()?;
    let width = photo.info.width as usize;
    let height = photo.info.height as usize;
    let expected = width
        .checked_mul(height)
        .and_then(|v| v.checked_mul(3))
        .ok_or(Error::Input)?;
    if width == 0 || height == 0 || photo.rgb.len() != expected {
        return Err(Error::Input);
    }
    let pixel = |x: i64, y: i64, c: usize| -> f32 {
        if !replicate && (x < 0 || y < 0 || x >= width as i64 || y >= height as i64) {
            return 0.0;
        }
        let x = x.clamp(0, width as i64 - 1) as usize;
        let y = y.clamp(0, height as i64 - 1) as usize;
        f32::from(photo.rgb[(y * width + x) * 3 + c])
    };
    let mut values = Vec::with_capacity(pre.width as usize * pre.height as usize * 3);
    for j in 0..pre.height {
        for i in 0..pre.width {
            let [x, y] = roi.project(
                i as f32 / pre.width as f32 - 0.5,
                j as f32 / pre.height as f32 - 0.5,
            );
            let x0 = x.floor() as i64;
            let y0 = y.floor() as i64;
            let dx = x - x.floor();
            let dy = y - y.floor();
            for c in 0..3 {
                let top = pixel(x0, y0, c) * (1.0 - dx) + pixel(x0 + 1, y0, c) * dx;
                let bottom = pixel(x0, y0 + 1, c) * (1.0 - dx) + pixel(x0 + 1, y0 + 1, c) * dx;
                values.push(
                    ((top * (1.0 - dy) + bottom * dy) * pre.pixel_scale - pre.mean[c]) / pre.std[c],
                );
            }
        }
    }
    Ok(Tensor {
        shape: vec![1, pre.height as usize, pre.width as usize, 3],
        data: TensorData::F32(values),
    })
}

pub(crate) fn project_landmarks(
    raw: &[f32],
    presence: f32,
    roi: Roi,
) -> Result<FaceLandmarks, Error> {
    if raw.len() != 1434 || !presence.is_finite() || !raw.iter().all(|v| v.is_finite()) {
        return Err(Error::Internal);
    }
    roi.validate()?;
    let points = raw
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            let [x, y] = roi.project(p[0] / 256.0 - 0.5, p[1] / 256.0 - 0.5);
            let z = p[2] / 256.0 * roi.side;
            if [x, y, z].iter().all(|v| v.is_finite()) {
                Ok([x, y, z])
            } else {
                Err(Error::Internal)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(FaceLandmarks { points, presence })
}
