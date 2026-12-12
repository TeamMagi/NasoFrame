use super::*;
use crate::{geometry_tests::photo, pose::tests::landmarks};
use naso_contracts::{FaceBox, FaceDetection, IngestedPhoto, PerceivedFace, PerceivedPhoto};

fn perceived(photo: &IngestedPhoto, pose: Option<(f64, f64)>, count: u32) -> PerceivedPhoto {
    PerceivedPhoto {
        file_id: photo.info.file_id.clone(),
        width: photo.info.width,
        height: photo.info.height,
        face_count: count,
        face: pose.map(|(yaw, pitch)| PerceivedFace {
            detection: FaceDetection {
                bbox: FaceBox {
                    x_min: 0.0,
                    y_min: 0.0,
                    x_max: photo.info.width as f32,
                    y_max: photo.info.height as f32,
                },
                keypoints: [[0.0; 2]; 6],
                score: 1.0,
            },
            landmarks: landmarks(yaw, pitch, 0.0),
        }),
    }
}

fn validate(
    photos: Vec<IngestedPhoto>,
    perceived: Vec<PerceivedPhoto>,
    config: &ValidationConfig,
) -> CaptureValidation {
    let result = validate_capture(
        &IngestedPhotos {
            photos,
            videos: vec![],
        },
        &PerceivedPhotos { photos: perceived },
        config,
    );
    result.validate().unwrap();
    result
}

#[test]
fn ham_siniflandirma_sinirlari() {
    use ViewLabel::*;
    for (yaw, pitch, expected) in [
        (0.0, 0.0, Front),
        (-24.99, 0.0, Front),
        (25.0, 0.0, RightOblique),
        (-25.0, 0.0, LeftOblique),
        (-60.0, 0.0, LeftOblique),
        (60.0, 0.0, RightOblique),
        (-60.01, 0.0, LeftProfile),
        (60.01, 0.0, RightProfile),
        (0.0, -30.0, Basal),
        (29.99, -30.0, Basal),
        (30.0, -30.0, RightOblique),
        (0.0, -29.99, Front),
    ] {
        assert_eq!(detected_view(None, yaw, pitch), expected);
    }
}

#[test]
fn slot_toleranslari_ve_sag_sol_duzeltmesi() {
    use ViewLabel::*;
    for (requested, yaw, pitch, expected) in [
        (Front, 30.0, 0.0, Front),
        (Front, 31.0, 0.0, RightOblique),
        (LeftOblique, -20.0, 0.0, LeftOblique),
        (LeftOblique, -70.0, 0.0, LeftOblique),
        (RightOblique, 20.0, 0.0, RightOblique),
        (RightOblique, 70.0, 0.0, RightOblique),
        (LeftOblique, 40.0, 0.0, RightOblique),
        (RightOblique, -40.0, 0.0, LeftOblique),
        (LeftProfile, -45.0, 0.0, LeftProfile),
        (RightProfile, 45.0, 0.0, RightProfile),
        (LeftProfile, 50.0, 0.0, RightProfile),
        (RightProfile, -50.0, 0.0, LeftProfile),
        (LeftProfile, -44.0, 0.0, LeftOblique),
        (RightProfile, 44.0, 0.0, RightOblique),
        (Basal, 30.0, -15.0, Basal),
        (Basal, 0.0, -14.99, Front),
        (Front, 0.0, -30.0, Basal),
        (LeftProfile, -50.0, -40.0, LeftProfile),
    ] {
        assert_eq!(detected_view(Some(requested), yaw, pitch), expected);
    }
}

#[test]
fn eksik_on_engeller_ve_yuzsuz_on_dosyasini_isaretler() {
    let config = ValidationConfig::default();
    let empty = validate(vec![], vec![], &config);
    assert!(empty.has_blocking());
    assert_eq!(empty.issues.len(), 1);
    assert_eq!(empty.issues[0].file_id, None);
    assert_eq!(
        empty.issues[0].message,
        "Zorunlu “ön” fotoğrafı eksik veya kullanılamıyor."
    );
    let p = photo(32, 32);
    let seen = perceived(&p, None, 0);
    let result = validate(vec![p], vec![seen], &config);
    assert_eq!(result.issues.len(), 2);
    assert_eq!(result.issues[0].code, IssueCode::NoFace);
    assert_eq!(result.issues[0].severity, Severity::Warning);
    assert_eq!(result.issues[0].message, "Fotoğrafta yüz bulunamadı.");
    let issue = &result.issues[1];
    assert_eq!(issue.code, IssueCode::MissingRequiredView);
    assert_eq!(issue.severity, Severity::Blocking);
    assert_eq!(issue.file_id.as_deref(), Some("sentetik"));
    assert_eq!(issue.view, Some(ViewLabel::Front));
}

#[test]
fn yuzsuz_profil_ve_bazal_yalniz_uyari_verir() {
    for view in [
        ViewLabel::LeftProfile,
        ViewLabel::RightProfile,
        ViewLabel::Basal,
    ] {
        let mut p = photo(32, 32);
        p.info.requested_view = Some(view);
        // Önceden kalan ölçümler yüz yokken taşınmaz.
        p.info.detected_view = Some(ViewLabel::Front);
        p.info.yaw_deg = Some(12.0);
        let seen = perceived(&p, None, 0);
        let config = ValidationConfig {
            required_views: vec![],
            ..ValidationConfig::default()
        };
        let result = validate(vec![p], vec![seen], &config);
        assert!(!result.has_blocking());
        assert_eq!(result.issues.len(), 1);
        assert_eq!(
            result.issues[0].message,
            "Bu görünümde yüz otomatik olarak doğrulanamadı; fotoğrafı gözle kontrol edin."
        );
        assert_eq!(result.issues[0].view, Some(view));
        assert_eq!(result.photos[0].detected_view, None);
        assert_eq!(result.photos[0].yaw_deg, None);
    }
}

#[test]
fn sentetik_kalite_uyarilari() {
    let config = ValidationConfig {
        min_face_px: 30.0,
        ..ValidationConfig::default()
    };
    for (value, expected) in [
        (10, IssueCode::TooDark),
        (128, IssueCode::Blurry),
        (255, IssueCode::TooBright),
    ] {
        let mut p = photo(32, 32);
        p.rgb.fill(value);
        let seen = perceived(&p, Some((0.0, 0.0)), 1);
        let result = validate(vec![p], vec![seen], &config);
        assert!(result.issues.iter().any(|i| i.code == expected));
        assert!(!result.has_blocking());
        assert!(
            result
                .issues
                .iter()
                .all(|i| i.severity == Severity::Warning)
        );
    }
    let mut p = photo(32, 32);
    for (i, pixel) in p.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        pixel.fill(if (i % 32 + i / 32).is_multiple_of(2) {
            64
        } else {
            192
        });
    }
    let seen = perceived(&p, Some((0.0, 0.0)), 1);
    let result = validate(vec![p.clone()], vec![seen.clone()], &config);
    assert!(result.issues.is_empty());
    let result = validate(vec![p], vec![seen], &ValidationConfig::default());
    assert_eq!(result.issues.len(), 1);
    assert_eq!(result.issues[0].code, IssueCode::FaceTooSmall);
}

#[test]
fn coklu_yuz_yanlis_slot_etkin_gorunum_ve_sira() {
    let mut p = photo(32, 32);
    p.rgb.fill(128);
    p.info.requested_view = Some(ViewLabel::LeftProfile);
    let seen = perceived(&p, Some((50.0, 0.0)), 2);
    let result = validate(vec![p], vec![seen], &ValidationConfig::default());
    let codes: Vec<_> = result.issues.iter().map(|i| i.code).collect();
    assert_eq!(
        codes,
        vec![
            IssueCode::MultipleFaces,
            IssueCode::FaceTooSmall,
            IssueCode::Blurry,
            IssueCode::WrongSlot,
            IssueCode::MissingRequiredView
        ]
    );
    assert_eq!(
        result.photos[0].detected_view,
        Some(ViewLabel::RightProfile)
    );
    for issue in &result.issues[..4] {
        assert_eq!(issue.view, Some(ViewLabel::RightProfile));
        assert_eq!(issue.file_id.as_deref(), Some("sentetik"));
    }
    assert_eq!(
        result.issues[3].message,
        "Fotoğraf “sol profil” olarak işaretlenmiş ama “sağ profil” görünüyor; algılanan görünüm kullanılacak."
    );
}

#[test]
fn etkin_gorunum_kullanilir_ve_fotograf_sirasi_korunur() {
    let mut first = photo(32, 32);
    first.info.file_id = "ilk".into();
    first.info.requested_view = Some(ViewLabel::LeftProfile);
    let mut second = photo(32, 32);
    second.info.file_id = "ikinci".into();
    second.info.requested_view = None;
    let seen = vec![
        perceived(&first, Some((0.0, 0.0)), 1),
        perceived(&second, None, 0),
    ];
    let result = validate(vec![first, second], seen, &ValidationConfig::default());
    assert!(!result.has_blocking());
    assert_eq!(result.photos[0].file_id, "ilk");
    assert_eq!(result.photos[1].file_id, "ikinci");
    assert_eq!(result.photos[0].detected_view, Some(ViewLabel::Front));
    assert_eq!(
        result.issues.last().unwrap().file_id.as_deref(),
        Some("ikinci")
    );
}

#[test]
fn ortalama_normal_olsa_da_kirpiklik_orani_uyarisi_verilir() {
    let mut p = photo(32, 32);
    p.rgb.fill(80);
    // Piksellerin dörtte biri kırpık, ortalama ise 205'in altında.
    p.rgb[..32 * 8 * 3].fill(255);
    let seen = perceived(&p, Some((0.0, 0.0)), 1);
    let result = validate(vec![p], vec![seen], &ValidationConfig::default());
    assert!(result.issues.iter().any(|i| i.code == IssueCode::TooBright));
}

#[test]
fn dejenere_pozda_istenen_gorunum_ve_girdi_bilgileri_korunur() {
    let mut p = photo(32, 32);
    p.info.requested_view = Some(ViewLabel::Front);
    let mut seen = perceived(&p, Some((0.0, 0.0)), 1);
    seen.face.as_mut().unwrap().landmarks.points.fill([0.0; 3]);
    let original = p.info.clone();
    let result = validate(vec![p], vec![seen], &ValidationConfig::default());
    assert!(!result.has_blocking());
    assert_eq!(result.photos[0], original);
}
