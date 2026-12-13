//! Telefon yönetimi: sentetik kayıtlarla güvenlik, roller ve iş bağlantısı.

mod common;

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use axum::Router;
use common::*;
use naso_api::{AppState, SESSION_HEADER, SessionToken, router};
use naso_auth::Role;
use naso_contracts::MediaKind;
use naso_link::{Clock, LinkConfig, LinkService};
use naso_queue::MemoryJobQueue;
use naso_store::{
    DevicePlatform, DeviceState, FileStore, LinkDevice, LinkStore, LinkUpload, UploadState,
};
use serde_json::{Value, json};

const DEVICE: &str = "11111111111111111111111111111111";
const UPLOAD: &str = "22222222222222222222222222222222";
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
    _directory: tempfile::TempDir,
}

impl Api {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[41; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[41; 32]).unwrap());
        let file_id = files.put(&b"sentetik ortam"[..]).unwrap();
        store
            .insert_device(&LinkDevice {
                id: DEVICE.into(),
                name: "Sentetik telefon".into(),
                platform: DevicePlatform::Android,
                token_hash: [99; 32],
                state: DeviceState::Pending,
                created_at: 1000,
                last_seen_at: 1000,
            })
            .unwrap();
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
            _directory: directory,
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
        204
    );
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
