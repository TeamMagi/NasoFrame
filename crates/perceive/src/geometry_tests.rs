use naso_contracts::{
    ColorOrder, FaceBox, FaceDetection, FrameSource, IngestedPhoto, PhotoInfo, Preprocess,
    TensorLayout,
};

use crate::{Error, TensorData, detection::*, geometry::*};

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "Değerler uyuşmuyor: {a}, {b}");
}

pub(crate) fn photo(width: u32, height: u32) -> IngestedPhoto {
    IngestedPhoto {
        info: PhotoInfo {
            file_id: "sentetik".into(),
            source: FrameSource::Photo,
            width,
            height,
            exif_orientation: 1,
            intrinsics: None,
            intrinsics_source: None,
            requested_view: Some(naso_contracts::ViewLabel::Front),
            detected_view: None,
            yaw_deg: None,
            pitch_deg: None,
            roll_deg: None,
        },
        rgb: (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0]))
            .collect(),
    }
}

pub(crate) fn pre(side: u32, detector: bool) -> Preprocess {
    Preprocess {
        width: side,
        height: side,
        color: ColorOrder::Rgb,
        layout: TensorLayout::Nhwc,
        pixel_scale: if detector { 2.0 / 255.0 } else { 1.0 / 255.0 },
        mean: if detector { [1.0; 3] } else { [0.0; 3] },
        std: [1.0; 3],
    }
}

fn face(x: f32, score: f32) -> FaceDetection {
    FaceDetection {
        bbox: FaceBox {
            x_min: x,
            y_min: 0.0,
            x_max: x + 10.0,
            y_max: 10.0,
        },
        keypoints: [[x, 1.0]; 6],
        score,
    }
}

#[test]
fn anchor_sayisi_sirasi_ve_merkezleri() {
    let a = anchors();
    assert_eq!(a.len(), 896);
    assert_eq!(a[0], [0.03125, 0.03125]);
    assert_eq!(a[0], a[1]);
    assert_eq!(a[2], [0.09375, 0.03125]);
    assert_eq!(a[32], [0.03125, 0.09375]);
    assert_eq!(a[511], [0.96875, 0.96875]);
    assert_eq!(a[512], [0.0625, 0.0625]);
    assert_eq!(a[517], a[512]);
    assert_eq!(a[518], [0.1875, 0.0625]);
    assert_eq!(a[895], [0.9375, 0.9375]);
}

#[test]
fn elle_kurulmus_tensor_decode_ve_letterbox() {
    let mut boxes = vec![0.0; 896 * 16];
    let mut logits = vec![-100.0; 896];
    boxes[..4].copy_from_slice(&[60.0, 60.0, 32.0, 16.0]);
    boxes[4..6].copy_from_slice(&[28.0, 44.0]);
    logits[0] = 0.0;
    let mut faces = decode(&boxes, &logits).unwrap();
    assert_eq!(faces.len(), 1);
    close(faces[0].bbox.x_min, 0.375);
    close(faces[0].bbox.y_min, 0.4375);
    close(faces[0].keypoints[0][0], 0.25);
    close(faces[0].score, 0.5);
    undo_letterbox(&mut faces[0], Roi::detector(256, 128));
    close(faces[0].bbox.x_min, 96.0);
    close(faces[0].bbox.y_min, 48.0);
    close(faces[0].keypoints[0][0], 64.0);
    assert!(decode(&boxes[..1], &logits).is_err());
    logits[0] = f32::NAN;
    assert!(decode(&boxes, &logits).is_err());
}

#[test]
fn nms_skor_agirlikli_kutu_ve_noktalari_birlestirir() {
    let output = weighted_nms(vec![face(1.0, 0.6), face(30.0, 0.7), face(0.0, 0.9)]);
    assert_eq!(output.len(), 2);
    close(output[0].score, 0.9);
    close(output[0].bbox.x_min, 0.4);
    close(output[0].bbox.x_max, 10.4);
    close(output[0].keypoints[0][0], 0.4);
    close(output[1].bbox.x_min, 30.0);
}

#[test]
fn roi_gozlerden_donme_ve_kutudan_kare_uretir() {
    let mut f = face(0.0, 0.9);
    f.keypoints[0] = [1.0, 1.0];
    f.keypoints[1] = [1.0, 3.0];
    let r = Roi::face(&f).unwrap();
    close(r.cx, 5.0);
    close(r.cy, 5.0);
    close(r.side, 15.0);
    close(r.theta, std::f32::consts::FRAC_PI_2);
    let [x, y] = r.project(0.25, 0.0);
    close(x, 5.0);
    close(y, 8.75);
}

#[test]
fn donmus_bilinear_kirpma_izdusumle_tutarlidir() {
    let p = photo(32, 32);
    let roi = Roi {
        cx: 15.5,
        cy: 15.25,
        side: 12.0,
        theta: 0.37,
    };
    let TensorData::F32(values) = crop(&p, roi, &pre(8, false), true).unwrap().data else {
        panic!("Tür uyuşmuyor");
    };
    for j in 0..8 {
        for i in 0..8 {
            let [x, y] = roi.project(i as f32 / 8.0 - 0.5, j as f32 / 8.0 - 0.5);
            close(values[(j * 8 + i) * 3] * 255.0, x);
            close(values[(j * 8 + i) * 3 + 1] * 255.0, y);
        }
    }
    let mut raw = vec![0.0; 1434];
    for p in raw.as_chunks_mut::<3>().0 {
        *p = [96.0, 160.0, -32.0];
    }
    let landmarks = project_landmarks(&raw, 0.9, roi).unwrap();
    let [x, y] = roi.project(-0.125, 0.125);
    close(landmarks.points[0][0], x);
    close(landmarks.points[0][1], y);
    close(landmarks.points[0][2], -1.5);
    close(values[(5 * 8 + 3) * 3] * 255.0, landmarks.points[0][0]);
    close(values[(5 * 8 + 3) * 3 + 1] * 255.0, landmarks.points[0][1]);
}

#[test]
fn siyah_dolgu_ve_kenar_tekrari_farklidir() {
    let mut p = photo(2, 2);
    p.rgb.fill(255);
    let roi = Roi {
        cx: 0.0,
        cy: 0.0,
        side: 4.0,
        theta: 0.0,
    };
    let TensorData::F32(black) = crop(&p, roi, &pre(4, true), false).unwrap().data else {
        panic!("Tür uyuşmuyor");
    };
    let TensorData::F32(edge) = crop(&p, roi, &pre(4, false), true).unwrap().data else {
        panic!("Tür uyuşmuyor");
    };
    close(black[0], -1.0);
    close(edge[0], 1.0);
    p.rgb.pop();
    assert!(crop(&p, roi, &pre(4, false), true).is_err());
}

#[test]
fn cok_buyuk_roi_kirpma_hatasi_dondurur() {
    let roi = Roi {
        cx: 1.0e30,
        cy: 0.0,
        side: 10.0,
        theta: 0.0,
    };
    assert!(matches!(
        crop(&photo(2, 2), roi, &pre(2, false), true),
        Err(Error::Internal)
    ));
}

#[test]
fn cok_buyuk_landmark_izdusumu_hatasi_dondurur() {
    let mut raw = vec![0.0; 1434];
    // Sonlu ama çok büyük ham değer: ölçeklenince sonsuza taşar.
    raw[0] = f32::MAX;
    assert!(matches!(
        project_landmarks(
            &raw,
            0.9,
            Roi {
                cx: 0.0,
                cy: 0.0,
                side: 1.0e6,
                theta: 0.0,
            },
        ),
        Err(Error::Internal)
    ));
}

#[test]
fn debug_noktalari_ve_kutuyu_gizler() {
    let f = face(12345.0, 0.9);
    let l = naso_contracts::FaceLandmarks {
        points: vec![[12345.0; 3]; 478],
        presence: 0.9,
    };
    assert!(!format!("{f:?}").contains("12345"));
    assert!(!format!("{l:?}").contains("12345"));
    assert!(format!("{l:?}").contains("478"));
}
