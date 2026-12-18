//! Belge yapısı, sözleşme örnekleri ve gerçek yönlendirici yanıtlarının uygunluğu.

mod common;

use std::{collections::BTreeSet, sync::Arc};

use axum::{Router, body::Body, http::Request, response::Response};
use common::*;
use http_body_util::BodyExt;
use naso_api::{
    AppState, FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, MAX_BODY_BYTES, SessionToken, router,
};
use naso_contracts::{
    AuditAction, AuditEntry, AuditObject, AuditOutcome, CaptureValidation, Consent, ErrorCode,
    ErrorInfo, FrameSource, GeometryResult, IntrinsicsSource, IssueCode, JobId, JobRequest,
    JobState, JobStatusResponse, MediaKind, Patient, ProgressEvent, QualityMode, ScaleSource,
    Session, Severity, StageKind, ViewLabel,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, QueueError, QueueLimits, Subscription};
use naso_store::{DeviceKind, DevicePlatform};
use serde_json::{Value, json};
use tokio::time::timeout;
use tower::ServiceExt;

const SCHEMAS: &[&str] = &[
    "LicenseResponse",
    "LicenseActivateRequest",
    "PairingResponse",
    "PairingRequest",
    "DeviceKind",
    "DeviceInfo",
    "UploadInfo",
    "DevicePlatform",
    "DeviceState",
    "UserInfo",
    "UserRole",
    "AuthStatus",
    "LoginResponse",
    "TotpSetupResponse",
    "RecoveryCodes",
    "SetupRequest",
    "LoginRequest",
    "PasswordChangeRequest",
    "TotpBeginRequest",
    "TotpConfirmRequest",
    "TotpDisableRequest",
    "CreateUserRequest",
    "UpdateUserRequest",
    "PasswordResetRequest",
    "Patient",
    "PatientExport",
    "Consent",
    "Session",
    "AuditAction",
    "AuditObject",
    "AuditOutcome",
    "AuditEntry",
    "PatientInput",
    "ConsentInput",
    "SessionInput",
    "SessionMediaRequest",
    "SessionJobRequest",
    "HealthResponse",
    "JobId",
    "JobRequest",
    "MediaInput",
    "MediaKind",
    "QualityMode",
    "ViewLabel",
    "JobState",
    "JobStatusResponse",
    "ProgressEvent",
    "StageKind",
    "ErrorCode",
    "ErrorInfo",
    "GeometryResult",
    "ScaleInfo",
    "ScaleSource",
    "NoseMeasurements",
    "ViewUse",
    "SkippedView",
    "CaptureValidation",
    "PhotoInfo",
    "ValidationIssue",
    "Intrinsics",
    "IntrinsicsSource",
    "FrameSource",
    "Severity",
    "IssueCode",
];

// Klinik yolları isteğe bağlıdır; kendi tablosunu taşır ve ortak tablolara bağlı değildir.
const CLINIC_ROUTES: &[(&str, &str, &str, &[u16])] = &[
    ("/v1/patients", "get", "listPatients", &[200, 401, 403, 500]),
    (
        "/v1/patients",
        "post",
        "createPatient",
        &[201, 400, 401, 403, 413, 415, 500],
    ),
    (
        "/v1/patients/{id}",
        "get",
        "getPatient",
        &[200, 400, 401, 403, 404, 500],
    ),
    (
        "/v1/patients/{id}",
        "put",
        "updatePatient",
        &[200, 400, 401, 403, 404, 413, 415, 500],
    ),
    (
        "/v1/patients/{id}",
        "delete",
        "deletePatient",
        &[204, 400, 401, 403, 404, 500, 503],
    ),
    (
        "/v1/patients/{id}/consent",
        "get",
        "listConsents",
        &[200, 400, 401, 403, 404, 500],
    ),
    (
        "/v1/patients/{id}/consent",
        "post",
        "grantConsent",
        &[201, 400, 401, 403, 404, 413, 415, 500],
    ),
    (
        "/v1/patients/{id}/consent",
        "delete",
        "withdrawConsent",
        &[204, 400, 401, 403, 404, 500],
    ),
    (
        "/v1/patients/{id}/sessions",
        "get",
        "listPatientSessions",
        &[200, 400, 401, 403, 404, 500],
    ),
    (
        "/v1/patients/{id}/sessions",
        "post",
        "createSession",
        &[201, 400, 401, 403, 404, 413, 415, 500],
    ),
    (
        "/v1/sessions/{id}",
        "get",
        "getSession",
        &[200, 400, 401, 403, 404, 500],
    ),
    (
        "/v1/sessions/{id}/media",
        "post",
        "addSessionMedia",
        &[200, 400, 401, 403, 404, 409, 413, 415, 500, 503],
    ),
    (
        "/v1/sessions/{id}/jobs",
        "post",
        "createSessionJob",
        &[202, 400, 401, 403, 404, 409, 413, 415, 500, 503],
    ),
    (
        "/v1/patients/{id}/export",
        "get",
        "exportPatient",
        &[200, 400, 401, 403, 404, 500],
    ),
    ("/v1/audit", "get", "listAudit", &[200, 400, 401, 403, 500]),
];

#[test]
fn document_top_level_structure() {
    let doc = openapi();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(doc["info"]["version"], "1");
    for field in ["title", "version", "description"] {
        assert!(!doc["info"][field].as_str().unwrap().trim().is_empty());
    }
    assert_eq!(doc["servers"][0]["url"], "http://127.0.0.1:48080");
    // Boş gereksinim: belirteç yapılandırılmadan açılan sunucu kimlik istemez.
    assert_eq!(doc["security"], json!([{"oturumBelirteci": []}, {}]));
    let scheme = &doc["components"]["securitySchemes"]["oturumBelirteci"];
    assert_eq!(scheme["type"], "http");
    assert_eq!(scheme["scheme"], "bearer");
    let session = &doc["components"]["securitySchemes"]["kullaniciOturumu"];
    assert_eq!(session["type"], "apiKey");
    assert_eq!(session["in"], "header");
    assert_eq!(session["name"], "X-NasoFrame-Session");
    assert!(!doc["tags"].as_array().unwrap().is_empty());
    // Belgedeki yollar sabit tabloyla birebir aynı olmalıdır.
    let paths: BTreeSet<_> = doc["paths"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        paths,
        TABLE
            .iter()
            .chain(ACCOUNT_TABLE)
            .chain(LINK_TABLE)
            .chain(LICENSE_TABLE)
            .chain(CLINIC_ROUTES)
            .map(|row| row.0)
            .collect()
    );
    let mut ids = BTreeSet::new();
    let actual: BTreeSet<_> = operations(&doc)
        .into_iter()
        .map(|(path, method, op)| {
            let id = op["operationId"].as_str().unwrap();
            assert!(ids.insert(id), "İşlem kimliği benzersiz olmalı: {id}");
            assert!(!op["summary"].as_str().unwrap().trim().is_empty());
            let tags = op["tags"].as_array().unwrap();
            assert!(!tags.is_empty());
            assert!(
                tags.iter()
                    .all(|tag| !tag.as_str().unwrap().trim().is_empty())
            );
            (path, method, id)
        })
        .collect();
    assert_eq!(
        actual,
        TABLE
            .iter()
            .chain(ACCOUNT_TABLE)
            .chain(LINK_TABLE)
            .chain(LICENSE_TABLE)
            .chain(CLINIC_ROUTES)
            .map(|row| (row.0, row.1, row.2))
            .collect()
    );
}

fn visit(value: &Value, action: &mut impl FnMut(&Value)) {
    action(value);
    match value {
        Value::Object(object) => {
            for child in object.values() {
                visit(child, action);
            }
        }
        Value::Array(array) => {
            for child in array {
                visit(child, action);
            }
        }
        _ => {}
    }
}

#[test]
fn every_ref_resolves() {
    let doc = openapi();
    visit(&doc, &mut |node| {
        if let Some(reference) = node.get("$ref") {
            let reference = reference.as_str().unwrap();
            assert!(reference.starts_with("#/components/"));
            assert!(
                doc.pointer(&reference[1..]).is_some(),
                "Başvuru yok: {reference}"
            );
        }
    });
    let names: BTreeSet<_> = doc["components"]["schemas"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(names, SCHEMAS.iter().copied().collect());
}

#[test]
fn every_schema_compiles() {
    let doc = openapi();
    for name in SCHEMAS {
        let root = schema_root(
            &doc,
            &json!({"$ref": format!("#/components/schemas/{name}")}),
        );
        jsonschema::validator_for(&root)
            .unwrap_or_else(|error| panic!("{name} şeması derlenemedi: {error}"));
    }
}

#[test]
fn documented_status_codes_match_table() {
    let doc = openapi();
    for (_, _, id, statuses) in TABLE
        .iter()
        .chain(ACCOUNT_TABLE)
        .chain(LINK_TABLE)
        .chain(LICENSE_TABLE)
        .chain(CLINIC_ROUTES)
    {
        let actual: BTreeSet<u16> = operation(&doc, id)["responses"]
            .as_object()
            .unwrap()
            .keys()
            .map(|key| key.parse().expect("Durum kodu sayı olmalı."))
            .collect();
        assert_eq!(actual, statuses.iter().copied().collect(), "İşlem: {id}");
    }
}

fn assert_rust_example(name: &str, example: &Value) {
    match name {
        "CaptureValidation" => serde_json::from_value::<CaptureValidation>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "JobRequest" => serde_json::from_value::<JobRequest>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "JobStatusResponse" => serde_json::from_value::<JobStatusResponse>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "ProgressEvent" => serde_json::from_value::<ProgressEvent>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "GeometryResult" => serde_json::from_value::<GeometryResult>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "Patient" => serde_json::from_value::<Patient>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "Consent" => serde_json::from_value::<Consent>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "Session" => serde_json::from_value::<Session>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "AuditEntry" => serde_json::from_value::<AuditEntry>(example.clone())
            .unwrap()
            .validate()
            .unwrap(),
        "ErrorInfo" => {
            let _: ErrorInfo = serde_json::from_value(example.clone()).unwrap();
        }
        _ => {}
    }
}

fn check_example(doc: &Value, schema: &Value, example: &Value) {
    assert_value_schema(doc, schema, example);
    for name in [
        "JobRequest",
        "JobStatusResponse",
        "ProgressEvent",
        "ErrorInfo",
        "GeometryResult",
        "CaptureValidation",
        "Patient",
        "Consent",
        "Session",
        "AuditEntry",
    ] {
        if schema.get("$ref").and_then(Value::as_str)
            == Some(format!("#/components/schemas/{name}").as_str())
            || schema == &doc["components"]["schemas"][name]
        {
            assert_rust_example(name, example);
        }
    }
}

// Şema örnekleri ile medya/parametre örnekleri aynı düğümde farklı konumlarda bulunur.
fn check_examples(doc: &Value, node: &Value) {
    if let Some(object) = node.as_object() {
        let schema = object.get("schema").or_else(|| {
            if object.contains_key("type")
                || object.contains_key("$ref")
                || object.contains_key("properties")
                || object.contains_key("oneOf")
                || object.contains_key("anyOf")
                || object.contains_key("allOf")
                || object.contains_key("enum")
                || object.contains_key("const")
            {
                Some(node)
            } else {
                None
            }
        });
        if let Some(schema) = schema {
            if let Some(example) = object.get("example") {
                check_example(doc, schema, example);
            }
            if let Some(examples) = object.get("examples") {
                match examples {
                    Value::Array(values) => {
                        for example in values {
                            check_example(doc, schema, example);
                        }
                    }
                    Value::Object(values) => {
                        for example in values.values() {
                            let example = resolve(doc, example);
                            assert!(
                                example.get("externalValue").is_none(),
                                "Örnek yerel olmalı."
                            );
                            check_example(doc, schema, example.get("value").unwrap());
                        }
                    }
                    _ => panic!("Örnek listesi nesne veya dizi olmalı."),
                }
            }
        }
        for (key, child) in object {
            if !matches!(key.as_str(), "example" | "examples") {
                check_examples(doc, child);
            }
        }
    } else if let Some(array) = node.as_array() {
        for child in array {
            check_examples(doc, child);
        }
    }
}

#[test]
fn examples_are_valid() {
    let doc = openapi();
    check_examples(&doc, &doc);
}

#[test]
fn contract_fixtures_satisfy_schemas() {
    let doc = openapi();
    for (directory, name) in [
        ("job_request", "JobRequest"),
        ("job_status", "JobStatusResponse"),
        ("progress_event", "ProgressEvent"),
        ("geometry_result", "GeometryResult"),
        ("capture_validation", "CaptureValidation"),
    ] {
        let path = format!(
            "{}/../../docs/contracts/{directory}/example.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let example: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_schema(&doc, name, &example);
        assert_rust_example(name, &example);
    }
}

// Her match kapsamlıdır; enum genişlerse bu test derleme sırasında güncellenmek zorundadır.
macro_rules! check_enum {
    ($doc:expr, $kind:ident, [$($variant:ident),+ $(,)?]) => {{
        fn exhaustive(value: $kind) -> Value {
            match value { $($kind::$variant => serde_json::to_value($kind::$variant).unwrap()),+ }
        }
        let expected: BTreeSet<String> = [$($kind::$variant),+].into_iter()
            .map(|value| exhaustive(value).as_str().unwrap().into())
            .collect();
        let actual: BTreeSet<String> = $doc["components"]["schemas"][stringify!($kind)]["enum"]
            .as_array().unwrap().iter().map(|value| value.as_str().unwrap().into()).collect();
        assert_eq!(actual, expected, "Enum: {}", stringify!($kind));
    }};
}

#[test]
fn enums_match_rust_contracts() {
    let doc = openapi();
    check_enum!(doc, DeviceKind, [Phone, Seat]);
    check_enum!(doc, DevicePlatform, [Ios, Android, Windows, Macos]);
    check_enum!(
        doc,
        ErrorCode,
        [
            InvalidInput,
            NoFace,
            MissingView,
            ModelUnavailable,
            GpuUnavailable,
            Timeout,
            Cancelled,
            NotFound,
            Conflict,
            Unauthorized,
            Forbidden,
            SecondFactorRequired,
            Internal
        ]
    );
    check_enum!(
        doc,
        JobState,
        [Queued, Running, Succeeded, Failed, Cancelled]
    );
    check_enum!(
        doc,
        StageKind,
        [Ingest, Perceive, Fit, Refine, Texture, Package]
    );
    check_enum!(doc, QualityMode, [Fast, High]);
    check_enum!(doc, MediaKind, [Photo, Video]);
    check_enum!(
        doc,
        ViewLabel,
        [
            Front,
            LeftOblique,
            RightOblique,
            LeftProfile,
            RightProfile,
            Basal
        ]
    );
    check_enum!(doc, ScaleSource, [KnownIpd, Iris, IpdPrior, Combined]);
    check_enum!(doc, IntrinsicsSource, [Exif, Assumed]);
    check_enum!(doc, FrameSource, [Photo, VideoFrame]);
    check_enum!(doc, Severity, [Blocking, Warning]);
    check_enum!(
        doc,
        IssueCode,
        [
            Blurry,
            TooDark,
            TooBright,
            FaceTooSmall,
            NoFace,
            MultipleFaces,
            WrongSlot,
            MissingRequiredView,
            Glasses,
            HairOcclusion
        ]
    );
    check_enum!(
        doc,
        AuditAction,
        [
            Login,
            LoginFailed,
            PatientCreated,
            PatientViewed,
            PatientUpdated,
            PatientDeleted,
            PatientExported,
            ConsentGranted,
            ConsentWithdrawn,
            SessionCreated,
            MediaAdded,
            JobCreated,
            DevicePaired,
            DeviceRemoved,
            UserCreated,
            UserUpdated,
            UserDeleted
        ]
    );
    check_enum!(
        doc,
        AuditObject,
        [User, Patient, Session, Job, Device, Consent]
    );
    check_enum!(doc, AuditOutcome, [Success, Denied, Failed]);
}

fn app(queue: &Arc<MemoryJobQueue>) -> Router {
    router(AppState::new(queue.clone()))
}

fn request(
    method: &str,
    path: &str,
    body: Vec<u8>,
    content_type: &str,
    forbidden: bool,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:48080")
        .header("content-type", content_type);
    if forbidden {
        builder = builder.header("origin", "http://evil.example");
    }
    builder.body(Body::from(body)).unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> Response {
    timeout(WAIT, app.clone().oneshot(request))
        .await
        .expect("Yönlendirici zamanında yanıtlamalı.")
        .unwrap()
}

async fn observe(
    doc: &Value,
    seen: &mut BTreeSet<(String, u16)>,
    id: &str,
    response: Response,
) -> RawResponse {
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_str().unwrap().into()))
        .collect();
    let body = timeout(WAIT, response.into_body().collect())
        .await
        .expect("Yanıt gövdesi zamanında bitmeli.")
        .unwrap()
        .to_bytes()
        .to_vec();
    let response = RawResponse {
        status,
        headers,
        body,
    };
    assert_response(doc, id, &response);
    seen.insert((id.into(), status));
    response
}

fn assert_error(response: &RawResponse, code: &str, message: &str, retryable: bool) {
    assert_eq!(
        response.json(),
        json!({
            "code": code, "message": message, "stage": null,
            "file_id": null, "view": null, "retryable": retryable,
        })
    );
}

struct UnavailableStore;

impl JobQueue for UnavailableStore {
    fn validation(&self, _: &JobId) -> Result<naso_contracts::CaptureValidation, QueueError> {
        Err(QueueError::Storage)
    }

    fn submit(&self, _: JobRequest) -> Result<JobStatusResponse, QueueError> {
        Err(QueueError::Storage)
    }

    fn status(&self, _: &JobId) -> Result<JobStatusResponse, QueueError> {
        Err(QueueError::Storage)
    }

    fn subscribe(&self, _: &JobId) -> Result<Subscription, QueueError> {
        Err(QueueError::Storage)
    }

    fn result_glb(&self, _: &JobId) -> Result<Arc<[u8]>, QueueError> {
        Err(QueueError::Storage)
    }

    fn request_cancel(&self, _: &JobId) -> Result<JobStatusResponse, QueueError> {
        Err(QueueError::Storage)
    }
}

#[tokio::test]
async fn conformance_matches_documentation() {
    let doc = openapi();
    let mut seen = BTreeSet::new();
    struct FailedLicense;
    impl naso_api::LicenseControl for FailedLicense {
        fn status(
            &mut self,
            _: i64,
        ) -> Result<naso_license::LicenseState, naso_license::ManagerError> {
            Err(naso_license::ManagerError::Storage)
        }
        fn activate(
            &mut self,
            _: naso_license::LicenseKey,
            now: i64,
        ) -> Result<naso_license::LicenseState, naso_license::ManagerError> {
            self.status(now)
        }
        fn refresh(
            &mut self,
            now: i64,
        ) -> Result<naso_license::LicenseState, naso_license::ManagerError> {
            self.status(now)
        }
        fn deactivate(
            &mut self,
            now: i64,
        ) -> Result<naso_license::LicenseState, naso_license::ManagerError> {
            self.status(now)
        }
    }
    let failed_license = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_license(naso_api::LicenseHandle::new(FailedLicense)),
    );
    let response = observe(
        &doc,
        &mut seen,
        "createJob",
        call(
            &failed_license,
            "POST",
            "/v1/jobs",
            &[],
            serde_json::to_vec(&job_request()).unwrap(),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 500);
    assert_error(&response, "internal", "İç hata.", false);
    let protected = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_token(SessionToken::new("sentetik-belirtec-0123456789abcdef").unwrap()),
    );
    for (path, method, id, _) in TABLE {
        let response = send(
            &protected,
            request(
                &method.to_ascii_uppercase(),
                &path.replace("{job_id}", "yok"),
                Vec::new(),
                "application/json",
                false,
            ),
        )
        .await;
        let response = observe(&doc, &mut seen, id, response).await;
        assert_eq!(response.status, 401);
        assert_error(
            &response,
            "invalid_input",
            "Oturum belirteci eksik ya da geçersiz.",
            false,
        );
    }
    for (path, method, id, _) in TABLE {
        let app = app(&Arc::new(MemoryJobQueue::new()));
        let response = send(
            &app,
            request(
                &method.to_ascii_uppercase(),
                &path.replace("{job_id}", "yok"),
                Vec::new(),
                "application/json",
                true,
            ),
        )
        .await;
        let response = observe(&doc, &mut seen, id, response).await;
        assert_eq!(response.status, 403);
        assert_error(
            &response,
            "invalid_input",
            "Bu kaynaktan erişime izin verilmiyor.",
            false,
        );
    }
    let unavailable = router(AppState::new(Arc::new(UnavailableStore)));
    for (path, method, id, _) in TABLE.iter().copied().filter(|row| row.2 != "getHealth") {
        let response = send(
            &unavailable,
            request(
                &method.to_ascii_uppercase(),
                &path.replace("{job_id}", "sentetik"),
                serde_json::to_vec(&job_request()).unwrap(),
                "application/json",
                false,
            ),
        )
        .await;
        let response = observe(&doc, &mut seen, id, response).await;
        assert_eq!(response.status, 503);
        assert_error(
            &response,
            "internal",
            "İş deposuna erişilemedi, biraz sonra yeniden deneyin.",
            true,
        );
    }
    let health = app(&Arc::new(MemoryJobQueue::new()));
    let response = observe(
        &doc,
        &mut seen,
        "getHealth",
        send(
            &health,
            request("GET", "/v1/health", Vec::new(), "application/json", false),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 200);

    let valid = serde_json::to_vec(&job_request()).unwrap();
    let mut invalid = job_request();
    invalid.media.clear();
    let mut large = valid.clone();
    large.resize(MAX_BODY_BYTES + 1, b' ');
    for (body, content_type, status, message) in [
        (
            b"{".to_vec(),
            "application/json",
            400,
            "Geçersiz istek gövdesi.",
        ),
        (
            serde_json::to_vec(&invalid).unwrap(),
            "application/json",
            400,
            "Geçersiz iş isteği.",
        ),
        (large, "application/json", 413, "İstek gövdesi çok büyük."),
        (
            valid.clone(),
            "text/plain",
            415,
            "İçerik türü application/json olmalı.",
        ),
    ] {
        let app = app(&Arc::new(MemoryJobQueue::new()));
        let response = observe(
            &doc,
            &mut seen,
            "createJob",
            send(&app, request("POST", "/v1/jobs", body, content_type, false)).await,
        )
        .await;
        assert_eq!(response.status, status);
        assert_error(&response, "invalid_input", message, false);
    }

    let full = Arc::new(MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 1,
        max_finished: 4,
    }));
    let full_app = app(&full);
    for status in [202, 503] {
        let response = observe(
            &doc,
            &mut seen,
            "createJob",
            send(
                &full_app,
                request("POST", "/v1/jobs", valid.clone(), "application/json", false),
            )
            .await,
        )
        .await;
        assert_eq!(response.status, status);
        if status == 503 {
            assert_error(
                &response,
                "internal",
                "Kuyruk dolu, biraz sonra yeniden deneyin.",
                true,
            );
        } else {
            assert_eq!(response.json()["state"], "queued");
        }
    }

    for (path, method, id, _) in &TABLE[2..] {
        let app = app(&Arc::new(MemoryJobQueue::new()));
        let response = observe(
            &doc,
            &mut seen,
            id,
            send(
                &app,
                request(
                    &method.to_ascii_uppercase(),
                    &path.replace("{job_id}", "yok"),
                    Vec::new(),
                    "application/json",
                    false,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(response.status, 404);
        assert_error(&response, "not_found", "İş bulunamadı.", false);
    }

    let queue = Arc::new(MemoryJobQueue::new());
    let queued_app = app(&queue);
    let created = queue.submit(job_request()).unwrap();
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let response = observe(
        &doc,
        &mut seen,
        "getJob",
        send(
            &queued_app,
            request("GET", &path, Vec::new(), "application/json", false),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), serde_json::to_value(&created).unwrap());
    let response = observe(
        &doc,
        &mut seen,
        "getJobGlb",
        send(
            &queued_app,
            request(
                "GET",
                &format!("{path}/glb"),
                Vec::new(),
                "application/json",
                false,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 409);
    assert_error(&response, "conflict", "İş sonucu henüz hazır değil.", true);
    let response = observe(
        &doc,
        &mut seen,
        "getJobValidation",
        send(
            &queued_app,
            request(
                "GET",
                &format!("{path}/validation"),
                Vec::new(),
                "application/json",
                false,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 409);
    assert_error(&response, "conflict", "İş sonucu henüz hazır değil.", true);
    let response = observe(
        &doc,
        &mut seen,
        "cancelJob",
        send(
            &queued_app,
            request(
                "POST",
                &format!("{path}/cancel"),
                Vec::new(),
                "application/json",
                false,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["state"], "cancelled");

    for fail in [false, true] {
        let queue = Arc::new(MemoryJobQueue::new());
        let app = app(&queue);
        let mut input = job_request();
        if fail {
            input.media[0].file_id = FAKE_NO_FACE_FILE_ID.into();
        }
        let created = queue.submit(input).unwrap();
        let path = format!("/v1/jobs/{}", created.job_id.0);
        // Abonelik koşucudan önce kurulur; ilk olayın queued olduğu deterministiktir.
        let response = send(
            &app,
            request(
                "GET",
                &format!("{path}/events"),
                Vec::new(),
                "application/json",
                false,
            ),
        )
        .await;
        let _runner = FakeRunner::spawn(queue.clone(), FakeConfig::instant());
        let response = observe(&doc, &mut seen, "streamJobEvents", response).await;
        assert_eq!(response.status, 200);
        let events = parse_sse(std::str::from_utf8(&response.body).unwrap());
        let first: Value = serde_json::from_str(&events[0].data).unwrap();
        assert_eq!(first["state"], "queued");
        let last: Value = serde_json::from_str(&events.last().unwrap().data).unwrap();
        assert_eq!(last["state"], if fail { "failed" } else { "succeeded" });
        let response = observe(
            &doc,
            &mut seen,
            "getJobValidation",
            send(
                &app,
                request(
                    "GET",
                    &format!("{path}/validation"),
                    Vec::new(),
                    "application/json",
                    false,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(response.status, if fail { 404 } else { 200 });
        if fail {
            assert_error(&response, "not_found", "İş bulunamadı.", false);
        } else {
            assert_rust_example("CaptureValidation", &response.json());
        }
        let mut reconnect = request(
            "GET",
            &format!("{path}/events"),
            Vec::new(),
            "application/json",
            false,
        );
        reconnect
            .headers_mut()
            .insert("last-event-id", "1".parse().unwrap());
        let response = observe(
            &doc,
            &mut seen,
            "streamJobEvents",
            send(&app, reconnect).await,
        )
        .await;
        assert_eq!(response.status, 204);
        let response = observe(
            &doc,
            &mut seen,
            "getJobGlb",
            send(
                &app,
                request(
                    "GET",
                    &format!("{path}/glb"),
                    Vec::new(),
                    "application/json",
                    false,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(response.status, if fail { 409 } else { 200 });
        if fail {
            assert_error(
                &response,
                "conflict",
                "İşin durumu bu işleme izin vermiyor.",
                false,
            );
        }
        let response = observe(
            &doc,
            &mut seen,
            "cancelJob",
            send(
                &app,
                request(
                    "POST",
                    &format!("{path}/cancel"),
                    Vec::new(),
                    "application/json",
                    false,
                ),
            )
            .await,
        )
        .await;
        assert_eq!(response.status, 409);
        assert_error(
            &response,
            "conflict",
            "İşin durumu bu işleme izin vermiyor.",
            false,
        );
    }
    assert_eq!(
        seen,
        expected_observations(),
        "Gözlenen yanıtlar sabit tabloyla birebir örtüşmeli."
    );
}

// Belge, bilinmeyen alanların yok sayıldığını ve hiç gönderilmeyen `view` alanının
// kabul edildiğini söyler; bu davranış değişirse belge de değişmelidir.
#[tokio::test]
async fn request_tolerance_matches_documentation() {
    let doc = openapi();
    let description = doc["components"]["schemas"]["JobRequest"]["description"]
        .as_str()
        .unwrap();
    assert!(description.contains("yok sayar"));
    assert!(description.contains("hiç içermeyen"));
    let queue = Arc::new(MemoryJobQueue::new());
    let body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "quality": "fast",
        "bilinmeyen_alan": true,
        "media": [{"file_id": "dosya-1", "kind": "photo"}]
    }))
    .unwrap();
    let response = send(
        &app(&queue),
        request("POST", "/v1/jobs", body, "application/json", false),
    )
    .await;
    assert_eq!(response.status().as_u16(), 202);
    let claimed = queue.try_claim().expect("Kabul edilen iş sırada olmalı.");
    assert!(claimed.request.media[0].view.is_none());
}

#[tokio::test]
async fn account_responses_match_documented_schemas() {
    let doc = openapi();
    let (_directory, service) = auth_service();
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())).with_auth(service));
    let status = raw(call(&app, "GET", "/v1/auth/status", &[], Vec::new()).await).await;
    assert_eq!(status.status, 200);
    assert_schema(&doc, "AuthStatus", &status.json());
    let setup = raw(call(
        &app,
        "POST",
        "/v1/auth/setup",
        &[],
        serde_json::to_vec(&json!({"username":"admin", "display_name":"Yönetici", "password":"sentetik-parola-123"})).unwrap(),
    ).await).await;
    assert_eq!(setup.status, 201);
    assert_schema(&doc, "UserInfo", &setup.json());
    let login = raw(call(
        &app,
        "POST",
        "/v1/auth/login",
        &[],
        serde_json::to_vec(&json!({"username":"admin", "password":"sentetik-parola-123"})).unwrap(),
    )
    .await)
    .await;
    assert_eq!(login.status, 200);
    assert_schema(&doc, "LoginResponse", &login.json());
    let denied = raw(call(&app, "GET", "/v1/auth/me", &[], Vec::new()).await).await;
    assert_eq!(denied.status, 401);
    assert_eq!(denied.json()["code"], "unauthorized");
    assert_response(&doc, "getCurrentUser", &denied);
}
