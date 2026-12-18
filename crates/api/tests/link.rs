//! Telefon yönetimi: sentetik kayıtlarla güvenlik, roller ve iş bağlantısı.

mod common;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use axum::Router;
use common::*;
use naso_api::{AppState, LicenseControl, LicenseHandle, SESSION_HEADER, SessionToken, router};
use naso_auth::Role;
use naso_contracts::{CaptureValidation, JobId, JobRequest, JobStatusResponse, MediaKind};
use naso_license::{LicenseClaims, LicenseKey, LicenseState, ManagerError};
use naso_link::{Clock, LinkConfig, LinkService};
use naso_queue::{JobQueue, MemoryJobQueue, QueueError, Subscription};
use naso_store::{
    ClinicStore, DeviceKind, DevicePlatform, DeviceState, FileStore, LinkDevice, LinkStore,
    LinkUpload, StoreError, UploadState,
};
use serde_json::{Value, json};

const DEVICE: &str = "11111111111111111111111111111111";
const UPLOAD: &str = "22222222222222222222222222222222";
const SEAT: &str = "33333333333333333333333333333333";

fn pending_seat() -> LinkDevice {
    LinkDevice {
        id: SEAT.into(),
        name: "Sentetik koltuk".into(),
        platform: DevicePlatform::Windows,
        kind: DeviceKind::Seat,
        token_hash: [88; 32],
        state: DeviceState::Pending,
        created_at: 1000,
        last_seen_at: 1000,
    }
}
const TOKEN: &str = "sentetik-kabuk-belirteci-0000000000";
const PASSWORD: &str = "sentetik-parola-123456";

struct TestClock(AtomicU64);
impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Api {
    app: Router,
    link: Arc<LinkService>,
    files: Arc<FileStore>,
    file_id: String,
    clock: Arc<TestClock>,
    directory: tempfile::TempDir,
}

impl Api {
    async fn new() -> Self {
        Self::with_devices(&[]).await
    }

    /// Depo kilidi tek sahiplidir: ek cihaz kayıtları hizmet açılmadan önce yazılır.
    async fn with_devices(extra: &[LinkDevice]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[41; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[41; 32]).unwrap());
        let file_id = files.put(&b"sentetik ortam"[..]).unwrap();
        store
            .insert_device(&LinkDevice {
                id: DEVICE.into(),
                name: "Sentetik telefon".into(),
                platform: DevicePlatform::Android,
                kind: DeviceKind::Phone,
                token_hash: [99; 32],
                state: DeviceState::Pending,
                created_at: 1000,
                last_seen_at: 1000,
            })
            .unwrap();
        for device in extra {
            store.insert_device(device).unwrap();
        }
        store
            .insert_upload(&LinkUpload {
                id: UPLOAD.into(),
                device_id: DEVICE.into(),
                capture_id: "sentetik".into(),
                kind: MediaKind::Photo,
                view: None,
                size: 14,
                sha256: [0; 32],
                offset: 14,
                chunk_file_ids: vec![],
                pending_file_ids: vec![],
                state: UploadState::Complete,
                file_id: Some(file_id.clone()),
                created_at: 1000,
                updated_at: 1000,
            })
            .unwrap();
        let clock = Arc::new(TestClock(AtomicU64::new(1000)));
        let link = Arc::new(
            LinkService::open(
                store,
                files.clone(),
                LinkConfig {
                    bind_addr: ([127, 0, 0, 1], 0).into(),
                    mdns: false,
                    clock: clock.clone(),
                    ..Default::default()
                },
            )
            .await
            .unwrap(),
        );
        let app = router(
            AppState::new(Arc::new(MemoryJobQueue::new()))
                .with_link(link.clone())
                .with_token(SessionToken::new(TOKEN).unwrap()),
        );
        Self {
            app,
            link,
            files,
            file_id,
            clock,
            directory,
        }
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> RawResponse {
        let authorization = format!("Bearer {TOKEN}");
        raw(call(
            &self.app,
            method,
            path,
            &[("authorization", &authorization)],
            if body.is_null() {
                vec![]
            } else {
                serde_json::to_vec(&body).unwrap()
            },
        )
        .await)
        .await
    }
}

#[tokio::test]
async fn management_routes_security_and_safe_views() {
    let api = Api::new().await;
    let doc = openapi();
    for (path, method, id, _) in LINK_TABLE {
        let path = path.replace("{id}", DEVICE);
        let response =
            raw(call(&api.app, &method.to_ascii_uppercase(), &path, &[], vec![]).await).await;
        assert_eq!(response.status, 401);
        assert_response(&doc, id, &response);
    }
    let pair = api.send("POST", "/v1/link/pairings", Value::Null).await;
    assert_eq!(pair.status, 200);
    assert_response(&doc, "startLinkPairing", &pair);
    assert!(
        pair.json()["uri"]
            .as_str()
            .unwrap()
            .starts_with("nasoframe://pair?d=")
    );
    assert!(pair.json()["svg"].as_str().unwrap().contains("<svg"));
    assert_eq!(pair.json()["expires_at"], 1300);
    let devices = api.send("GET", "/v1/link/devices", Value::Null).await;
    assert_response(&doc, "listLinkDevices", &devices);
    assert_eq!(devices.json()[0]["state"], "pending");
    assert_eq!(devices.json()[0]["kind"], "phone");
    assert!(!String::from_utf8(devices.body).unwrap().contains("token"));
    let response = api
        .send(
            "POST",
            &format!("/v1/link/devices/{DEVICE}/approve"),
            Value::Null,
        )
        .await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "approveLinkDevice", &response);
    assert_eq!(
        api.send("GET", "/v1/link/devices", Value::Null)
            .await
            .json()[0]["state"],
        "active"
    );
    let uploads = api.send("GET", "/v1/link/uploads", Value::Null).await;
    assert_eq!(uploads.status, 200);
    assert_response(&doc, "listLinkUploads", &uploads);
    let response = api
        .send("DELETE", &format!("/v1/link/uploads/{UPLOAD}"), Value::Null)
        .await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "deleteLinkUpload", &response);
    assert!(api.files.read(&api.file_id).is_err());
    let response = api
        .send("DELETE", &format!("/v1/link/devices/{DEVICE}"), Value::Null)
        .await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "revokeLinkDevice", &response);
    assert_eq!(
        api.send("GET", "/v1/link/devices", Value::Null)
            .await
            .json(),
        json!([])
    );
    for (method, path, id) in [
        (
            "POST",
            format!("/v1/link/devices/{DEVICE}/approve"),
            "approveLinkDevice",
        ),
        (
            "DELETE",
            format!("/v1/link/devices/{DEVICE}"),
            "revokeLinkDevice",
        ),
        (
            "DELETE",
            format!("/v1/link/uploads/{UPLOAD}"),
            "deleteLinkUpload",
        ),
        (
            "DELETE",
            "/v1/link/uploads/invalid".into(),
            "deleteLinkUpload",
        ),
    ] {
        let response = api.send(method, &path, Value::Null).await;
        assert_eq!(response.status, 404);
        assert_response(&doc, id, &response);
    }
    let auth = format!("Bearer {TOKEN}");
    let forbidden = raw(call(
        &api.app,
        "POST",
        "/v1/link/pairings",
        &[("authorization", &auth), ("origin", "https://evil.invalid")],
        vec![],
    )
    .await)
    .await;
    assert_eq!(forbidden.status, 403);
    let forbidden = raw(call(
        &api.app,
        "GET",
        "http://evil.invalid/v1/link/devices",
        &[("authorization", &auth)],
        vec![],
    )
    .await)
    .await;
    assert_eq!(forbidden.status, 403);
    let preflight = raw(call(
        &api.app,
        "OPTIONS",
        "/v1/link/uploads/invalid",
        &[
            ("origin", "tauri://localhost"),
            ("access-control-request-method", "DELETE"),
            ("access-control-request-headers", "authorization"),
        ],
        vec![],
    )
    .await)
    .await;
    assert_eq!(preflight.status, 200);
    assert!(
        preflight
            .header("access-control-allow-methods")
            .unwrap()
            .contains("DELETE")
    );
    api.link.shutdown().await;
}

#[tokio::test]
async fn accepted_job_binds_upload_and_rejected_job_does_not() {
    let api = Api::new().await;
    let mut body = serde_json::to_value(job_request()).unwrap();
    body["media"][0]["file_id"] = json!(api.file_id);
    body["schema_version"] = json!(999);
    assert_eq!(api.send("POST", "/v1/jobs", body.clone()).await.status, 400);
    assert!(!api.link.uploads().await.unwrap()[0].bound);
    body["schema_version"] = json!(1);
    assert_eq!(api.send("POST", "/v1/jobs", body).await.status, 202);
    assert!(api.link.uploads().await.unwrap()[0].bound);
    api.clock
        .0
        .store(1000 + 31 * 24 * 60 * 60, Ordering::SeqCst);
    assert!(api.link.uploads().await.unwrap()[0].bound);
    assert!(api.files.read(&api.file_id).is_ok());
    assert_eq!(
        api.send("DELETE", &format!("/v1/link/uploads/{UPLOAD}"), Value::Null)
            .await
            .status,
        409
    );
    assert!(api.link.uploads().await.unwrap()[0].bound);
    assert!(api.files.read(&api.file_id).is_ok());
    // Telefon dışı dosya kimlikleriyle mevcut iş akışı da çalışır.
    assert_eq!(
        api.send(
            "POST",
            "/v1/jobs",
            serde_json::to_value(job_request()).unwrap()
        )
        .await
        .status,
        202
    );
    api.link.shutdown().await;
}

#[tokio::test]
async fn erasing_a_patient_removes_the_attached_phone_upload() {
    let mut api = Api::new().await;
    let clinic = Arc::new(ClinicStore::open_with_key(api.directory.path(), &[41; 32]).unwrap());
    api.app = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_token(SessionToken::new(TOKEN).unwrap())
            .with_link(api.link.clone())
            .with_clinic(clinic.clone(), api.files.clone()),
    );
    let approval = api
        .send(
            "POST",
            &format!("/v1/link/devices/{DEVICE}/approve"),
            Value::Null,
        )
        .await;
    assert_eq!(approval.status, 204);
    let patient = api
        .send(
            "POST",
            "/v1/patients",
            json!({"full_name": "Sentetik Hasta"}),
        )
        .await;
    assert_eq!(patient.status, 201);
    let patient_id = patient.json()["id"].as_str().unwrap().to_owned();
    let patient = format!("/v1/patients/{patient_id}");
    let session = api
        .send("POST", &format!("{patient}/sessions"), json!({}))
        .await;
    assert_eq!(session.status, 201);
    let session_id = session.json()["id"].as_str().unwrap().to_owned();
    let attached = api
        .send(
            "POST",
            &format!("/v1/sessions/{session_id}/media"),
            json!({"file_id": api.file_id, "kind": "photo"}),
        )
        .await;
    assert_eq!(attached.status, 200);
    assert!(api.link.uploads().await.unwrap()[0].bound);
    assert_eq!(api.send("DELETE", &patient, Value::Null).await.status, 204);
    assert!(matches!(
        api.files.size(&api.file_id),
        Err(StoreError::NotFound)
    ));
    assert!(api.link.uploads().await.unwrap().is_empty());
    assert!(clinic.audit(None, 100).unwrap().iter().any(|entry| {
        entry.action == naso_contracts::AuditAction::DevicePaired
            && entry.object_id.as_deref() == Some(DEVICE)
    }));
    api.link.shutdown().await;
}

struct PausedQueue {
    inner: MemoryJobQueue,
    started: tokio::sync::Notify,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl JobQueue for PausedQueue {
    fn submit(&self, request: JobRequest) -> Result<JobStatusResponse, QueueError> {
        self.started.notify_one();
        self.release.lock().unwrap().recv().unwrap();
        self.inner.submit(request)
    }
    fn status(&self, id: &JobId) -> Result<JobStatusResponse, QueueError> {
        self.inner.status(id)
    }
    fn subscribe(&self, id: &JobId) -> Result<Subscription, QueueError> {
        self.inner.subscribe(id)
    }
    fn result_glb(&self, id: &JobId) -> Result<Arc<[u8]>, QueueError> {
        self.inner.result_glb(id)
    }
    fn request_cancel(&self, id: &JobId) -> Result<JobStatusResponse, QueueError> {
        self.inner.request_cancel(id)
    }
    fn validation(&self, id: &JobId) -> Result<CaptureValidation, QueueError> {
        self.inner.validation(id)
    }
}

#[tokio::test]
async fn binding_precedes_queue_submit_and_blocks_deletion_until_acceptance() {
    let mut api = Api::new().await;
    let (release, receive) = std::sync::mpsc::channel();
    let queue = Arc::new(PausedQueue {
        inner: MemoryJobQueue::new(),
        started: tokio::sync::Notify::new(),
        release: std::sync::Mutex::new(receive),
    });
    api.app = router(AppState::new(queue.clone()).with_link(api.link.clone()));
    let mut body = serde_json::to_value(job_request()).unwrap();
    body["media"][0]["file_id"] = json!(api.file_id);
    let app = api.app.clone();
    let submit = tokio::spawn(async move {
        raw(call(
            &app,
            "POST",
            "/v1/jobs",
            &[],
            serde_json::to_vec(&body).unwrap(),
        )
        .await)
        .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), queue.started.notified())
        .await
        .unwrap();
    // Kuyruk henüz kabul etmeden bağlıdır; 30 günlük temizlik dosyayı korur.
    api.clock
        .0
        .store(1000 + 31 * 24 * 60 * 60, Ordering::SeqCst);
    assert!(api.link.uploads().await.unwrap()[0].bound);
    let delete = api.link.delete_upload(UPLOAD);
    tokio::pin!(delete);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(25), &mut delete)
            .await
            .is_err()
    );
    assert!(api.files.read(&api.file_id).is_ok());
    release.send(()).unwrap();
    assert_eq!(submit.await.unwrap().status, 202);
    assert!(matches!(delete.await, Err(naso_link::LinkError::Conflict)));
    api.link.shutdown().await;
}

#[tokio::test]
async fn rejected_reuse_does_not_unbind_a_previously_accepted_upload() {
    let api = Api::new().await;
    let mut body = serde_json::to_value(job_request()).unwrap();
    body["media"][0]["file_id"] = json!(api.file_id);
    assert_eq!(api.send("POST", "/v1/jobs", body.clone()).await.status, 202);
    body["schema_version"] = json!(999);
    assert_eq!(api.send("POST", "/v1/jobs", body).await.status, 400);
    assert!(api.link.uploads().await.unwrap()[0].bound);
    api.link.shutdown().await;
}

#[tokio::test]
async fn deleted_upload_cannot_be_submitted_as_an_untracked_file() {
    let api = Api::new().await;
    let mut body = serde_json::to_value(job_request()).unwrap();
    body["media"][0]["file_id"] = json!(api.file_id);
    api.link.delete_upload(UPLOAD).await.unwrap();
    assert_ne!(api.send("POST", "/v1/jobs", body).await.status, 202);
    api.link.shutdown().await;
}

#[tokio::test]
async fn roles_and_setup_mode_apply_to_link_routes() {
    let mut api = Api::new().await;
    let (_directory, auth) = auth_service();
    api.app = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_auth(auth)
            .with_link(api.link.clone()),
    );
    assert_eq!(
        raw(call(&api.app, "POST", "/v1/link/pairings", &[], vec![]).await)
            .await
            .status,
        200
    );
    let (_users_directory, mut auth) = auth_service();
    auth.setup("admin", "Admin", PASSWORD).unwrap();
    let admin = auth.login("admin", PASSWORD, None).unwrap();
    auth.create_user(
        admin.expose(),
        "assistant",
        "Assistant",
        Role::Assistant,
        PASSWORD,
    )
    .unwrap();
    auth.create_user(admin.expose(), "doctor", "Doctor", Role::Doctor, PASSWORD)
        .unwrap();
    let assistant = auth.login("assistant", PASSWORD, None).unwrap();
    let doctor = auth.login("doctor", PASSWORD, None).unwrap();
    api.app = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_auth(auth)
            .with_link(api.link.clone()),
    );
    for (path, method, _, _) in LINK_TABLE {
        let path = path.replace("{id}", DEVICE);
        assert_eq!(
            raw(call(&api.app, &method.to_ascii_uppercase(), &path, &[], vec![]).await)
                .await
                .status,
            401
        );
        if path != "/v1/link/uploads" {
            let response = raw(call(
                &api.app,
                &method.to_ascii_uppercase(),
                &path,
                &[(SESSION_HEADER, assistant.expose())],
                vec![],
            )
            .await)
            .await;
            assert_eq!(response.status, 403);
        }
    }
    assert_eq!(
        raw(call(
            &api.app,
            "GET",
            "/v1/link/uploads",
            &[(SESSION_HEADER, assistant.expose())],
            vec![]
        )
        .await)
        .await
        .status,
        200
    );
    assert_eq!(
        raw(call(
            &api.app,
            "POST",
            "/v1/link/pairings",
            &[(SESSION_HEADER, doctor.expose())],
            vec![]
        )
        .await)
        .await
        .status,
        403
    );
    assert_eq!(
        raw(call(
            &api.app,
            "POST",
            "/v1/link/pairings",
            &[(SESSION_HEADER, admin.expose())],
            vec![]
        )
        .await)
        .await
        .status,
        200
    );
    assert_eq!(
        raw(call(
            &api.app,
            "DELETE",
            &format!("/v1/link/uploads/{UPLOAD}"),
            &[(SESSION_HEADER, doctor.expose())],
            vec![]
        )
        .await)
        .await
        .status,
        204
    );
    api.link.shutdown().await;
}

#[tokio::test]
async fn link_routes_are_absent_without_service() {
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    for (path, method, _, _) in LINK_TABLE {
        assert_eq!(
            raw(call(
                &app,
                &method.to_ascii_uppercase(),
                &path.replace("{id}", DEVICE),
                &[],
                vec![]
            )
            .await)
            .await
            .status,
            404
        );
    }
}

struct Control {
    status: Result<LicenseState, ManagerError>,
}

impl LicenseControl for Control {
    fn status(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        match &self.status {
            Ok(state) => Ok(state.clone()),
            Err(_) => Err(ManagerError::Storage),
        }
    }

    fn activate(&mut self, _key: LicenseKey, _now: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::Storage)
    }

    fn refresh(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::Storage)
    }

    fn deactivate(&mut self, _now: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::Storage)
    }
}

fn licensed_state(seats: u32) -> LicenseState {
    LicenseState::Valid(LicenseClaims {
        schema_version: 1,
        license_id: "sentetik-lisans".into(),
        install_public_key: "sentetik-kurulum".into(),
        clinic_name: "Sentetik Klinik".into(),
        seats,
        issued_at: 1,
        expires_at: 4_000_000_000,
        offline_until: 3_000_000_000,
    })
}

impl Api {
    fn set_license(&mut self, status: Result<LicenseState, ManagerError>) {
        self.app = router(
            AppState::new(Arc::new(MemoryJobQueue::new()))
                .with_link(self.link.clone())
                .with_token(SessionToken::new(TOKEN).unwrap())
                .with_license(LicenseHandle::new(Control { status })),
        );
    }
}

fn offer(response: &RawResponse) -> Value {
    let body = response.json();
    let encoded = body["uri"]
        .as_str()
        .unwrap()
        .strip_prefix("nasoframe://pair?d=")
        .unwrap();
    let decoded = data_encoding::BASE64URL_NOPAD
        .decode(encoded.as_bytes())
        .unwrap();
    serde_json::from_slice(&decoded).unwrap()
}

#[tokio::test]
async fn pairing_request_preserves_phone_offers_and_supports_seats() {
    let api = Api::new().await;
    let doc = openapi();
    for body in [Value::Null, json!({}), json!({"kind":"phone"})] {
        let response = api.send("POST", "/v1/link/pairings", body).await;
        assert_eq!(response.status, 200);
        assert_response(&doc, "startLinkPairing", &response);
        let offer = offer(&response);
        assert_eq!(offer["v"], 1);
        assert!(offer.get("kind").is_none());
    }
    let response = api
        .send("POST", "/v1/link/pairings", json!({"kind":"seat"}))
        .await;
    assert_eq!(response.status, 200);
    assert_response(&doc, "startLinkPairing", &response);
    let offer = offer(&response);
    assert_eq!(offer["v"], 2);
    assert_eq!(offer["kind"], "seat");
    for body in [
        json!({"kind":"x"}),
        json!({"unexpected":true}),
        json!({"kind":null}),
        json!({"kind":1}),
        json!([]),
        json!("phone"),
        json!(1),
    ] {
        let response = api.send("POST", "/v1/link/pairings", body).await;
        assert_eq!(response.status, 400);
        assert_response(&doc, "startLinkPairing", &response);
    }
    let authorization = format!("Bearer {TOKEN}");
    for (content_type, body, expected) in [
        ("application/json", b"{".as_slice(), 400),
        ("text/plain", b"{}".as_slice(), 415),
    ] {
        let response = raw(call(
            &api.app,
            "POST",
            "/v1/link/pairings",
            &[
                ("authorization", &authorization),
                ("content-type", content_type),
            ],
            body.to_vec(),
        )
        .await)
        .await;
        assert_eq!(response.status, expected);
        assert_response(&doc, "startLinkPairing", &response);
    }
    api.link.shutdown().await;
}

#[tokio::test]
async fn seat_pairing_reserves_the_host_but_phone_pairing_is_unlimited() {
    let mut api = Api::new().await;
    let doc = openapi();
    for (seats, expected) in [(1, 409), (2, 200)] {
        api.set_license(Ok(licensed_state(seats)));
        let response = api
            .send("POST", "/v1/link/pairings", json!({"kind":"seat"}))
            .await;
        assert_eq!(response.status, expected);
        assert_response(&doc, "startLinkPairing", &response);
        if expected == 409 {
            assert_eq!(response.json()["code"], "conflict");
            assert_eq!(response.json()["retryable"], false);
        }
        let response = api.send("POST", "/v1/link/pairings", Value::Null).await;
        assert_eq!(response.status, 200);
    }
    api.link.shutdown().await;
}

#[tokio::test]
async fn seat_approval_obeys_the_current_license_and_preserves_pending_state() {
    let mut api = Api::with_devices(&[pending_seat()]).await;
    api.set_license(Ok(licensed_state(1)));
    let doc = openapi();
    let path = format!("/v1/link/devices/{SEAT}/approve");
    let response = api.send("POST", &path, Value::Null).await;
    assert_eq!(response.status, 409);
    assert_eq!(response.json()["code"], "conflict");
    assert_response(&doc, "approveLinkDevice", &response);
    let response = api.send("GET", "/v1/link/devices", Value::Null).await;
    assert_response(&doc, "listLinkDevices", &response);
    let devices = response.json();
    let seat = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["id"] == SEAT)
        .unwrap();
    assert_eq!(seat["kind"], "seat");
    assert_eq!(seat["platform"], "windows");
    assert_eq!(seat["state"], "pending");
    let phone = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["id"] == DEVICE)
        .unwrap();
    assert_eq!(phone["kind"], "phone");
    let response = api
        .send(
            "POST",
            &format!("/v1/link/devices/{DEVICE}/approve"),
            Value::Null,
        )
        .await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "approveLinkDevice", &response);
    api.set_license(Ok(licensed_state(2)));
    let response = api.send("POST", &path, Value::Null).await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "approveLinkDevice", &response);
    api.link.shutdown().await;
}

#[tokio::test]
async fn license_status_failures_are_internal_for_seat_pairing_and_approval() {
    let mut api = Api::with_devices(&[pending_seat()]).await;
    api.set_license(Err(ManagerError::Storage));
    let doc = openapi();
    for (path, body, id) in [
        (
            "/v1/link/pairings".into(),
            json!({"kind":"seat"}),
            "startLinkPairing",
        ),
        (
            format!("/v1/link/devices/{SEAT}/approve"),
            Value::Null,
            "approveLinkDevice",
        ),
    ] {
        let response = api.send("POST", &path, body).await;
        assert_eq!(response.status, 500);
        assert_eq!(response.json()["code"], "internal");
        assert_response(&doc, id, &response);
    }
    assert_eq!(
        api.send("POST", "/v1/link/pairings", Value::Null)
            .await
            .status,
        200
    );
    let response = api
        .send(
            "POST",
            &format!("/v1/link/devices/{DEVICE}/approve"),
            Value::Null,
        )
        .await;
    assert_eq!(response.status, 204);
    assert_response(&doc, "approveLinkDevice", &response);
    api.link.shutdown().await;
}

#[tokio::test]
async fn pairing_body_limit_returns_documented_json_error() {
    let api = Api::new().await;
    let authorization = format!("Bearer {TOKEN}");
    let response = raw(call(
        &api.app,
        "POST",
        "/v1/link/pairings",
        &[("authorization", &authorization)],
        vec![b' '; naso_api::MAX_BODY_BYTES + 1],
    )
    .await)
    .await;
    assert_eq!(response.status, 413);
    assert_eq!(response.json()["code"], "invalid_input");
    assert_eq!(response.json()["message"], "İstek gövdesi çok büyük.");
    assert_response(&openapi(), "startLinkPairing", &response);
    api.link.shutdown().await;
}
