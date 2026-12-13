//! Sentetik JSON sözleşmelerinin uyumluluk ve doğrulama testleri.
use naso_contracts::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn fixture<T: DeserializeOwned>(name: &str) -> T {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/contracts")
        .join(name)
        .join("example.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(
    name: &str,
    validate: impl Fn(&T) -> Result<(), ContractError>,
) {
    let value: Value = fixture(name);
    let typed: T = serde_json::from_value(value.clone()).unwrap();
    validate(&typed).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), value);
}

#[test]
fn fixtures_round_trip() {
    round_trip::<Patient>("patient", Patient::validate);
    round_trip::<Consent>("consent", Consent::validate);
    round_trip::<Session>("session", Session::validate);
    round_trip::<AuditEntry>("audit_entry", AuditEntry::validate);
    round_trip::<JobRequest>("job_request", JobRequest::validate);
    round_trip::<JobStatusResponse>("job_status", JobStatusResponse::validate);
    round_trip::<ProgressEvent>("progress_event", ProgressEvent::validate);
    round_trip::<CaptureValidation>("capture_validation", CaptureValidation::validate);
    round_trip::<GeometryResult>("geometry_result", GeometryResult::validate);
    round_trip::<EditDocument>("edit_document", EditDocument::validate);
    round_trip::<ModelManifest>("model_manifest", ModelManifest::validate);
}

#[test]
fn every_top_level_rejects_unknown_version() {
    macro_rules! rejects {
        ($ty:ty, $name:literal) => {{
            let mut value: $ty = fixture($name);
            value.schema_version = 2;
            assert!(matches!(
                value.validate(),
                Err(ContractError::UnsupportedVersion {
                    expected: 1,
                    actual: 2
                })
            ));
        }};
    }
    rejects!(JobRequest, "job_request");
    rejects!(JobStatusResponse, "job_status");
    rejects!(ProgressEvent, "progress_event");
    rejects!(CaptureValidation, "capture_validation");
    rejects!(GeometryResult, "geometry_result");
    rejects!(EditDocument, "edit_document");
    rejects!(ModelManifest, "model_manifest");
    rejects!(Patient, "patient");
    rejects!(Consent, "consent");
    rejects!(Session, "session");
    rejects!(AuditEntry, "audit_entry");
}

#[test]
fn patient_contract_bounds_and_identifiers() {
    let original: Patient = fixture("patient");
    for name in ["", " Hasta", "Hasta ", "Hasta\n", &"a".repeat(201)] {
        let mut patient = original.clone();
        patient.full_name = name.into();
        assert!(patient.validate().is_err());
    }
    let mut patient = original.clone();
    patient.full_name = "İ".repeat(200);
    patient.validate().unwrap();
    patient.birth_year = Some(1899);
    assert!(patient.validate().is_err());
    patient = original.clone();
    patient.file_number = Some("a".repeat(65));
    assert!(patient.validate().is_err());
    patient = original;
    patient.id = "z".repeat(32);
    assert!(patient.validate().is_err());
    let mut consent: Consent = fixture("consent");
    consent.text_version.clear();
    assert!(consent.validate().is_err());
    let mut session: Session = fixture("session");
    session.jobs = vec![JobId("1".repeat(32)); 257];
    assert!(session.validate().is_err());
    session.jobs.clear();
    session.media = vec![
        MediaInput {
            file_id: "1".repeat(32),
            kind: MediaKind::Photo,
            view: None
        };
        65
    ];
    assert!(session.validate().is_err());
    let mut audit: AuditEntry = fixture("audit_entry");
    audit.object = None;
    assert!(audit.validate().is_err());
}

#[test]
fn progress_must_be_finite_and_in_range() {
    let mut status: JobStatusResponse = fixture("job_status");
    let mut event: ProgressEvent = fixture("progress_event");
    for value in [-0.1, 1.1, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        status.stage_progress = Some(value);
        event.stage_progress = Some(value);
        assert!(status.validate().is_err());
        assert!(event.validate().is_err());
    }
    for value in [None, Some(0.0), Some(1.0)] {
        status.stage_progress = value;
        event.stage_progress = value;
        status.validate().unwrap();
        event.validate().unwrap();
    }
}

#[test]
fn mapping_rejects_out_of_bounds_and_status_validates_nested_result() {
    let mut value: GeometryResult = fixture("geometry_result");
    value.glb_to_rig_vertex.push(value.rig_vertex_count);
    assert!(value.validate().is_err());
    let mut status: JobStatusResponse = fixture("job_status");
    status.result = Some(value);
    assert!(status.validate().is_err());
    let mut value: GeometryResult = fixture("geometry_result");
    value.rig_vertex_count = 0;
    assert!(value.validate().is_err());
    value.glb_to_rig_vertex.clear();
    value.validate().unwrap();
}

#[test]
fn edits_reject_duplicate_tools_and_nonfinite_values() {
    let mut value: EditDocument = fixture("edit_document");
    value.edits.push(value.edits[0].clone());
    assert!(value.validate().is_err());
    value.edits.pop();
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        value.edits[0].value = invalid;
        assert!(value.validate().is_err());
    }
}

#[test]
fn model_paths_and_hashes_are_portable_and_safe() {
    let mut value: ModelManifest = fixture("model_manifest");
    for path in [
        "",
        "/model.onnx",
        "\\model.onnx",
        "C:/model.onnx",
        "C:model.onnx",
        "../model.onnx",
        "weights/../model.onnx",
        "weights\\..\\model.onnx",
        "\\\\server\\model.onnx",
    ] {
        value.file.path = path.into();
        assert!(value.validate().is_err(), "{path}");
    }
    for path in ["weights/model.onnx", "weights\\model.onnx", "model.onnx"] {
        value.file.path = path.into();
        value.validate().unwrap();
    }
    for hash in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
        "ğ".repeat(32),
    ] {
        value.file.sha256 = hash;
        assert!(value.validate().is_err());
    }
    value.file.sha256 = "0123456789abcdef".repeat(4);
    value.validate().unwrap();
}

fn assert_invalid(result: Result<(), ContractError>, field: &str) {
    assert_eq!(result, Err(ContractError::InvalidValue(field.into())));
}

const NON_FINITE: [f64; 3] = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

#[test]
fn geometry_rejects_invalid_scale_and_nonfinite_measurements() {
    let valid: GeometryResult = fixture("geometry_result");
    for invalid in NON_FINITE.into_iter().chain([0.0, -1.0]) {
        let mut value = valid.clone();
        value.scale.factor = invalid;
        assert_invalid(value.validate(), "scale.factor");
    }
    for invalid in NON_FINITE.into_iter().chain([-0.1]) {
        let mut value = valid.clone();
        value.scale.sigma_rel = invalid;
        assert_invalid(value.validate(), "scale.sigma_rel");
    }
    let mut value = valid.clone();
    value.scale.sigma_rel = 0.0;
    value.validate().unwrap();

    type Field = fn(&mut NoseMeasurements) -> &mut Option<f64>;
    let fields: [(&str, Field); 6] = [
        ("measurements.nose_length_mm", |m| &mut m.nose_length_mm),
        ("measurements.tip_projection_mm", |m| {
            &mut m.tip_projection_mm
        }),
        ("measurements.alar_width_mm", |m| &mut m.alar_width_mm),
        ("measurements.nasofrontal_angle_deg", |m| {
            &mut m.nasofrontal_angle_deg
        }),
        ("measurements.nasolabial_angle_deg", |m| {
            &mut m.nasolabial_angle_deg
        }),
        ("measurements.dorsal_deviation_mm", |m| {
            &mut m.dorsal_deviation_mm
        }),
    ];
    for (path, field) in fields {
        for invalid in NON_FINITE {
            let mut value = valid.clone();
            *field(&mut value.measurements) = Some(invalid);
            assert_invalid(value.validate(), path);
        }
        let mut value = valid.clone();
        *field(&mut value.measurements) = None;
        value.validate().unwrap();
    }
}

#[test]
fn capture_rejects_invalid_intrinsics_and_angles() {
    let mut valid: CaptureValidation = fixture("capture_validation");
    // Denetimin ilk fotoğrafla sınırlı kalmadığı ikinci fotoğraf üzerinden sınanır.
    valid.photos.push(valid.photos[0].clone());
    type Set = fn(&mut PhotoInfo, f64);
    let fields: [(&str, Set); 7] = [
        ("photos.intrinsics.fx", |p, v| {
            p.intrinsics.as_mut().unwrap().fx = v
        }),
        ("photos.intrinsics.fy", |p, v| {
            p.intrinsics.as_mut().unwrap().fy = v
        }),
        ("photos.intrinsics.cx", |p, v| {
            p.intrinsics.as_mut().unwrap().cx = v
        }),
        ("photos.intrinsics.cy", |p, v| {
            p.intrinsics.as_mut().unwrap().cy = v
        }),
        ("photos.yaw_deg", |p, v| p.yaw_deg = Some(v)),
        ("photos.pitch_deg", |p, v| p.pitch_deg = Some(v)),
        ("photos.roll_deg", |p, v| p.roll_deg = Some(v)),
    ];
    for (path, set) in fields {
        for invalid in NON_FINITE {
            let mut value = valid.clone();
            set(&mut value.photos[1], invalid);
            assert_invalid(value.validate(), path);
        }
    }
    // Odak uzaklıkları (ilk iki alan) ayrıca pozitif olmalıdır.
    for (path, set) in &fields[..2] {
        for invalid in [0.0, -600.0] {
            let mut value = valid.clone();
            set(&mut value.photos[1], invalid);
            assert_invalid(value.validate(), path);
        }
    }
    for photo in &mut valid.photos {
        photo.intrinsics = None;
        photo.yaw_deg = None;
        photo.pitch_deg = None;
        photo.roll_deg = None;
    }
    valid.validate().unwrap();
}

#[test]
fn job_request_requires_media_with_file_ids() {
    let valid: JobRequest = fixture("job_request");
    let mut value = valid.clone();
    value.media.clear();
    assert_invalid(value.validate(), "media");
    let mut value = valid.clone();
    value.media[1].file_id.clear();
    assert_invalid(value.validate(), "media.file_id");
    valid.validate().unwrap();
}

#[test]
fn model_preprocess_must_be_finite_with_nonzero_std() {
    let valid: ModelManifest = fixture("model_manifest");
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut value = valid.clone();
        value.preprocess.pixel_scale = invalid;
        assert_invalid(value.validate(), "preprocess.pixel_scale");
        for channel in 0..3 {
            let mut value = valid.clone();
            value.preprocess.mean[channel] = invalid;
            assert_invalid(value.validate(), "preprocess.mean");
            let mut value = valid.clone();
            value.preprocess.std[channel] = invalid;
            assert_invalid(value.validate(), "preprocess.std");
        }
    }
    for channel in 0..3 {
        for zero in [0.0, -0.0] {
            let mut value = valid.clone();
            value.preprocess.std[channel] = zero;
            assert_invalid(value.validate(), "preprocess.std");
        }
    }
    for (field, zero_width) in [("preprocess.width", true), ("preprocess.height", false)] {
        let mut value = valid.clone();
        if zero_width {
            value.preprocess.width = 0;
        } else {
            value.preprocess.height = 0;
        }
        assert_invalid(value.validate(), field);
    }
    let mut value = valid.clone();
    value.preprocess.mean = [0.0; 3];
    value.validate().unwrap();
}

#[test]
fn blocking_issues_and_forward_compatible_fields() {
    let mut capture: CaptureValidation = fixture("capture_validation");
    assert!(!capture.has_blocking());
    capture.issues[0].severity = Severity::Blocking;
    assert!(capture.has_blocking());
    capture.issues.clear();
    assert!(!capture.has_blocking());
    let mut request: Value = fixture("job_request");
    request["future_field"] = true.into();
    serde_json::from_value::<JobRequest>(request)
        .unwrap()
        .validate()
        .unwrap();
}

#[test]
fn blocking_error_maps_first_blocker_and_preserves_issue_fields() {
    for code in [
        IssueCode::NoFace,
        IssueCode::MissingRequiredView,
        IssueCode::Blurry,
        IssueCode::TooDark,
        IssueCode::TooBright,
        IssueCode::FaceTooSmall,
        IssueCode::MultipleFaces,
        IssueCode::WrongSlot,
        IssueCode::Glasses,
        IssueCode::HairOcclusion,
    ] {
        let warning = ValidationIssue {
            code: IssueCode::NoFace,
            severity: Severity::Warning,
            message: "Sentetik uyarı.".into(),
            view: None,
            file_id: None,
        };
        let blocker = ValidationIssue {
            code,
            severity: Severity::Blocking,
            message: "Sentetik engelleyici bulgu.".into(),
            view: Some(ViewLabel::LeftProfile),
            file_id: Some("sentetik-dosya".into()),
        };
        let mut validation = CaptureValidation {
            schema_version: CAPTURE_SCHEMA_VERSION,
            photos: vec![],
            issues: vec![],
        };
        assert_eq!(validation.blocking_error(), None);
        validation.issues.push(warning);
        assert_eq!(validation.blocking_error(), None);
        validation.issues.push(blocker.clone());
        validation.issues.push(ValidationIssue {
            code: IssueCode::MissingRequiredView,
            message: "Sonraki bulgu.".into(),
            ..blocker.clone()
        });
        assert_eq!(
            validation.blocking_error(),
            Some(ErrorInfo {
                code: match code {
                    IssueCode::NoFace => ErrorCode::NoFace,
                    IssueCode::MissingRequiredView => ErrorCode::MissingView,
                    _ => ErrorCode::InvalidInput,
                },
                message: blocker.message,
                stage: Some(StageKind::Perceive),
                file_id: blocker.file_id,
                view: blocker.view,
                retryable: false,
            })
        );
    }
}

#[test]
fn error_conversion_drops_log_detail() {
    let error = StageError {
        info: ErrorInfo {
            code: ErrorCode::Internal,
            message: "Sentetik hata.".into(),
            stage: Some(StageKind::Fit),
            file_id: None,
            view: None,
            retryable: false,
        },
        detail: Some("YALNIZ_LOG_TEKNIK_AYRINTI".into()),
    };
    let message = error.to_string();
    assert!(!message.contains("YALNIZ_LOG"));
    let json = serde_json::to_string(&ErrorInfo::from(error)).unwrap();
    assert!(!json.contains("detail"));
    assert!(!json.contains("YALNIZ_LOG"));
    assert_eq!(
        serde_json::from_str::<ErrorInfo>(&json).unwrap().code,
        ErrorCode::Internal
    );
}

#[test]
fn error_codes_use_stable_snake_case_names() {
    // Web ve yerel API bu adlara güvenir; ad değişirse sözleşme sürümü artmalıdır.
    for (code, name) in [
        (ErrorCode::InvalidInput, "invalid_input"),
        (ErrorCode::NoFace, "no_face"),
        (ErrorCode::MissingView, "missing_view"),
        (ErrorCode::ModelUnavailable, "model_unavailable"),
        (ErrorCode::GpuUnavailable, "gpu_unavailable"),
        (ErrorCode::Timeout, "timeout"),
        (ErrorCode::Cancelled, "cancelled"),
        (ErrorCode::NotFound, "not_found"),
        (ErrorCode::Conflict, "conflict"),
        (ErrorCode::Unauthorized, "unauthorized"),
        (ErrorCode::Forbidden, "forbidden"),
        (ErrorCode::SecondFactorRequired, "second_factor_required"),
        (ErrorCode::Internal, "internal"),
    ] {
        let json = Value::String(name.into());
        assert_eq!(serde_json::to_value(code).unwrap(), json);
        assert_eq!(serde_json::from_value::<ErrorCode>(json).unwrap(), code);
    }
}

#[test]
fn units_form_a_right_handed_basis_and_angle_signs() {
    fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    assert_eq!(MM_PER_M, 1000.0);
    assert_eq!(cross(MODEL_LEFT, MODEL_UP), MODEL_FORWARD);
    // Pozitif yaw yüzü sola, pitch aşağıya; roll başın üstünü kişinin sağına taşır.
    assert_eq!(cross(MODEL_UP, MODEL_FORWARD), MODEL_LEFT);
    assert_eq!(cross(MODEL_LEFT, MODEL_FORWARD), MODEL_UP.map(|v| -v));
    assert_eq!(cross(MODEL_FORWARD, MODEL_UP), MODEL_LEFT.map(|v| -v));
}
