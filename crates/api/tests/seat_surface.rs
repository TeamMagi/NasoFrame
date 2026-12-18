//! Koltuk yüzeyinin varsayılan ret politikası; bütün kayıtlar sentetiktir.

mod common;

use std::sync::Arc;

use axum::{Router, body::Body, http::Request};
use common::{ACCOUNT_WAIT, RawResponse, auth_service, job_request, openapi, operations, raw};
use naso_api::{
    AppState, LicenseControl, LicenseHandle, SESSION_HEADER, SeatSurfaceError, SessionToken,
    router, seat_router,
};
use naso_license::{LicenseKey, LicenseState, ManagerError};
use naso_link::{LinkConfig, LinkService, SeatDevice};
use naso_queue::MemoryJobQueue;
use naso_store::{ClinicStore, FileStore, LinkStore};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const PASSWORD: &str = "sentetik-koltuk-parolasi";
const ID: &str = "11111111111111111111111111111111";
const HOST_ONLY: &[(&str, &str)] = &[
    ("POST", "/v1/auth/setup"),
    ("GET", "/v1/users"),
    ("POST", "/v1/users"),
    ("PATCH", "/v1/users/{id}"),
    ("DELETE", "/v1/users/{id}"),
    ("POST", "/v1/users/{id}/password"),
    ("POST", "/v1/users/{id}/totp/reset"),
    ("DELETE", "/v1/patients/{id}"),
    ("GET", "/v1/patients/{id}/export"),
    ("POST", "/v1/link/pairings"),
    ("GET", "/v1/link/devices"),
    ("POST", "/v1/link/devices/{id}/approve"),
    ("DELETE", "/v1/link/devices/{id}"),
    ("DELETE", "/v1/link/uploads/{id}"),
    ("POST", "/v1/license/activate"),
    ("POST", "/v1/license/refresh"),
    ("POST", "/v1/license/deactivate"),
];

struct DisabledLicense;

impl LicenseControl for DisabledLicense {
    fn status(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        Ok(LicenseState::Disabled)
    }

    fn activate(&mut self, _: LicenseKey, _: i64) -> Result<LicenseState, ManagerError> {
        panic!("Koltuk lisans etkinleştirmeye ulaşmamalı.");
    }

    fn refresh(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        panic!("Koltuk lisans yenilemeye ulaşmamalı.");
    }

    fn deactivate(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        panic!("Koltuk lisans bırakmaya ulaşmamalı.");
    }
}

struct Api {
    seat: Router,
    link: Arc<LinkService>,
    _clinic: TempDir,
    _auth: TempDir,
}

impl Api {
    async fn new() -> Self {
        let clinic = tempfile::tempdir().unwrap();
        let store = Arc::new(ClinicStore::open_with_key(clinic.path(), &[73; 32]).unwrap());
        let files = Arc::new(FileStore::open_with_key(clinic.path(), &[73; 32]).unwrap());
        let link = Arc::new(
            LinkService::open(
                LinkStore::open_with_key(clinic.path(), &[73; 32]).unwrap(),
                files.clone(),
                LinkConfig {
                    bind_addr: ([127, 0, 0, 1], 0).into(),
                    mdns: false,
                    ..Default::default()
                },
            )
            .await
            .unwrap(),
        );
        let (auth, mut service) = auth_service();
        service
            .setup("admin", "Sentetik Yönetici", PASSWORD)
            .unwrap();
        let state = AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_auth(service)
            .with_clinic(store, files)
            .with_link(link.clone())
            .with_license(LicenseHandle::new(DisabledLicense))
            .with_token(SessionToken::new("sentetik-kabuk-belirteci-0000000000").unwrap());
        Self {
            seat: seat_router(state.clone()).unwrap(),
            link,
            _clinic: clinic,
            _auth: auth,
        }
    }

    async fn login(&self) -> String {
        let response = send(
            &self.seat,
            "POST",
            "/v1/auth/login",
            Some("seat-a"),
            None,
            json!({"username": "admin", "password": PASSWORD}),
        )
        .await;
        assert_eq!(response.status, 200);
        assert_eq!(response.json()["user"]["role"], "admin");
        response.json()["session"].as_str().unwrap().to_owned()
    }
}

fn concrete(path: &str) -> String {
    path.replace("{id}", ID).replace("{job_id}", ID)
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    device: Option<&str>,
    session: Option<&str>,
    body: Value,
) -> RawResponse {
    // Authorization gönderilmez; koltuk yüzeyi kabuk belirteci istememelidir.
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:48080")
        .header("content-type", "application/json");
    if let Some(session) = session {
        builder = builder.header(SESSION_HEADER, session);
    }
    let bytes = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).unwrap()
    };
    let mut request = builder.body(Body::from(bytes)).unwrap();
    if let Some(device) = device {
        request.extensions_mut().insert(SeatDevice::new(device));
    }
    let response = tokio::time::timeout(ACCOUNT_WAIT, app.clone().oneshot(request))
        .await
        .expect("Koltuk isteği zamanında tamamlanmalı.")
        .unwrap();
    let response = raw(response).await;
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    response
}

#[tokio::test]
async fn device_extension_is_required_for_every_documented_operation() {
    let api = Api::new().await;
    let session = api.login().await;
    for (path, method, _) in operations(&openapi()) {
        let response = send(
            &api.seat,
            &method.to_ascii_uppercase(),
            &concrete(path),
            None,
            Some(&session),
            Value::Null,
        )
        .await;
        assert_eq!(response.status, 404, "{method} {path}");
        assert_eq!(response.json()["code"], "not_found");
    }
    api.link.shutdown().await;
}

#[tokio::test]
async fn host_operations_are_hidden_even_from_a_device_bound_admin() {
    let api = Api::new().await;
    let session = api.login().await;
    for &(method, path) in HOST_ONLY {
        let response = send(
            &api.seat,
            method,
            &concrete(path),
            Some("seat-a"),
            Some(&session),
            Value::Null,
        )
        .await;
        assert_eq!(response.status, 404, "{method} {path}");
    }
    api.link.shutdown().await;
}

#[tokio::test]
async fn allowed_operations_reach_authentication_without_a_session() {
    let api = Api::new().await;
    for (path, method, _) in operations(&openapi()) {
        let method = method.to_ascii_uppercase();
        if HOST_ONLY.contains(&(method.as_str(), path)) {
            continue;
        }
        // Giriş gövdesi biçimsel olarak geçerli, parola bilerek yanlıştır.
        let response = send(
            &api.seat,
            &method,
            &concrete(path),
            Some("seat-a"),
            None,
            json!({"username": "admin", "password": "sentetik-yanlis-parola"}),
        )
        .await;
        let expected = if matches!(path, "/v1/health" | "/v1/auth/status") {
            200
        } else {
            401
        };
        assert_eq!(response.status, expected, "{method} {path}");
    }
    api.link.shutdown().await;
}

#[tokio::test]
async fn session_is_device_bound_and_unlisted_methods_are_hidden() {
    let api = Api::new().await;
    let session = api.login().await;
    for (device, expected) in [("seat-a", 200), ("seat-b", 401)] {
        let response = send(
            &api.seat,
            "GET",
            "/v1/patients",
            Some(device),
            Some(&session),
            Value::Null,
        )
        .await;
        assert_eq!(response.status, expected);
    }
    for (method, path) in [
        ("GET", "/v1/bilinmeyen"),
        ("HEAD", "/v1/health"),
        ("OPTIONS", "/v1/jobs"),
        ("GET", "/v1/jobs"),
    ] {
        let response = send(
            &api.seat,
            method,
            path,
            Some("seat-a"),
            Some(&session),
            Value::Null,
        )
        .await;
        assert_eq!(response.status, 404, "{method} {path}");
    }
    // State kabuk belirteci taşıdığı halde Authorization olmadan sağlık ucu açıktır.
    assert_eq!(
        send(
            &api.seat,
            "GET",
            "/v1/health",
            Some("seat-a"),
            None,
            Value::Null,
        )
        .await
        .status,
        200
    );
    api.link.shutdown().await;
}

#[tokio::test]
async fn seat_requires_accounts_and_never_allows_setup_mode() {
    let queue = Arc::new(MemoryJobQueue::new());
    assert!(matches!(
        seat_router(AppState::new(queue.clone())),
        Err(SeatSurfaceError::AccountsRequired)
    ));
    let (_directory, service) = auth_service();
    let state = AppState::new(queue).with_auth(service);
    let seat = seat_router(state.clone()).unwrap();
    let local = router(state);
    let body = serde_json::to_value(job_request()).unwrap();
    assert_eq!(
        send(
            &seat,
            "POST",
            "/v1/jobs",
            Some("seat-a"),
            None,
            body.clone(),
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send(&local, "POST", "/v1/jobs", None, None, body)
            .await
            .status,
        202
    );
    assert_eq!(
        send(
            &seat,
            "POST",
            "/v1/auth/setup",
            Some("seat-a"),
            None,
            Value::Null,
        )
        .await
        .status,
        404
    );
}
