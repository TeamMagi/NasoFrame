use naso_contracts::{FaceBox, FaceDetection};

use crate::{Error, geometry::Roi};

pub(crate) fn sigmoid(value: f32) -> f32 {
    1.0 / (1.0 + (-value.clamp(-100.0, 100.0)).exp())
}

pub(crate) fn anchors() -> Vec<[f32; 2]> {
    let mut result = Vec::with_capacity(896);
    for (size, count) in [(16, 2), (8, 6)] {
        for y in 0..size {
            for x in 0..size {
                for _ in 0..count {
                    result.push([
                        (x as f32 + 0.5) / size as f32,
                        (y as f32 + 0.5) / size as f32,
                    ]);
                }
            }
        }
    }
    result
}

pub(crate) fn decode(boxes: &[f32], logits: &[f32]) -> Result<Vec<FaceDetection>, Error> {
    if boxes.len() != 896 * 16
        || logits.len() != 896
        || !boxes.iter().chain(logits).all(|v| v.is_finite())
    {
        return Err(Error::Internal);
    }
    let mut result = Vec::new();
    for ((raw, logit), anchor) in boxes.as_chunks::<16>().0.iter().zip(logits).zip(anchors()) {
        let score = sigmoid(*logit);
        if score < 0.5 {
            continue;
        }
        let cx = raw[0] / 128.0 + anchor[0];
        let cy = raw[1] / 128.0 + anchor[1];
        let w = raw[2] / 128.0;
        let h = raw[3] / 128.0;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let mut keypoints = [[0.0; 2]; 6];
        for (point, pair) in keypoints.iter_mut().zip(raw[4..].as_chunks::<2>().0) {
            *point = [pair[0] / 128.0 + anchor[0], pair[1] / 128.0 + anchor[1]];
        }
        result.push(FaceDetection {
            bbox: FaceBox {
                x_min: cx - w / 2.0,
                y_min: cy - h / 2.0,
                x_max: cx + w / 2.0,
                y_max: cy + h / 2.0,
            },
            keypoints,
            score,
        });
    }
    Ok(result)
}

fn iou(a: FaceBox, b: FaceBox) -> f32 {
    let intersection = (a.x_max.min(b.x_max) - a.x_min.max(b.x_min)).max(0.0)
        * (a.y_max.min(b.y_max) - a.y_min.max(b.y_min)).max(0.0);
    let area = |b: FaceBox| (b.x_max - b.x_min) * (b.y_max - b.y_min);
    intersection / (area(a) + area(b) - intersection)
}

pub(crate) fn weighted_nms(mut faces: Vec<FaceDetection>) -> Vec<FaceDetection> {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut output = Vec::new();
    while !faces.is_empty() {
        let seed = faces.remove(0);
        let mut group = vec![seed.clone()];
        let mut rest = Vec::new();
        for face in faces {
            if iou(seed.bbox, face.bbox) > 0.3 {
                group.push(face);
            } else {
                rest.push(face);
            }
        }
        let weight: f32 = group.iter().map(|v| v.score).sum();
        let mut merged = seed;
        let average = |f: fn(&FaceDetection) -> f32| {
            group.iter().map(|v| f(v) * v.score).sum::<f32>() / weight
        };
        merged.bbox = FaceBox {
            x_min: average(|v| v.bbox.x_min),
            y_min: average(|v| v.bbox.y_min),
            x_max: average(|v| v.bbox.x_max),
            y_max: average(|v| v.bbox.y_max),
        };
        for (i, point) in merged.keypoints.iter_mut().enumerate() {
            for (axis, value) in point.iter_mut().enumerate() {
                *value = group
                    .iter()
                    .map(|v| v.keypoints[i][axis] * v.score)
                    .sum::<f32>()
                    / weight;
            }
        }
        output.push(merged);
        faces = rest;
    }
    output
}

pub(crate) fn undo_letterbox(face: &mut FaceDetection, roi: Roi) {
    let [x_min, y_min] = roi.project(face.bbox.x_min - 0.5, face.bbox.y_min - 0.5);
    let [x_max, y_max] = roi.project(face.bbox.x_max - 0.5, face.bbox.y_max - 0.5);
    face.bbox = FaceBox {
        x_min,
        y_min,
        x_max,
        y_max,
    };
    for point in &mut face.keypoints {
        *point = roi.project(point[0] - 0.5, point[1] - 0.5);
    }
}
