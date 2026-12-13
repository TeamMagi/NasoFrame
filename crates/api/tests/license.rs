//! Süreç içi lisans uçları, rol denetimi ve iş kabulü; yalnız sentetik veriler.

mod common;

use std::{collections::VecDeque, sync::Arc};

use axum::Router;
use common::*;
use naso_api::{
    AppState, LicenseControl, LicenseHandle, SESSION_HEADER, fixture_glb, fixture_result, router,
};
use naso_license::{LicenseClaims, LicenseKey, LicenseState, ManagerError};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue};
use serde_json::{Value, json};

const KEY: &str = "NF-01234-56789-ABCDE-FGHJK";

struct Control {
    state: LicenseState,
    errors: VecDeque<ManagerError>,
}

fn valid() -> LicenseState {
    LicenseState::Valid(LicenseClaims {
        schema_version: 1,
        license_id: "sentetik-lisans-kimligi".into(),
        install_public_key: "sentetik-kurulum-anahtari".into(),
        clinic_name: "Sentetik Klinik".into(),
        seats: 2,
        issued_at: 1,
        expires_at: 4_000_000_000,
        offline_until: 3_000_000_000,
    })
}

impl Control {
    fn new(state: LicenseState) -> Self {
        Self {
            state,
            errors: VecDeque::new(),
        }
    }

    fn check(&mut self, now: i64) -> Result<(), ManagerError> {
        // Async iş parçacığında çağrılsaydı bu block_on paniğe yol açardı.
        tokio::runtime::Handle::current().block_on(async {});
        assert!(now > 1_700_000_000);
        match self.errors.pop_front() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl LicenseControl for Control {
    fn status(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        self.check(now)?;
        Ok(self.state.clone())
    }
    fn activate(&mut self, key: LicenseKey, now: i64) -> Result<LicenseState, ManagerError> {
        self.check(now)?;
        assert_eq!(key.expose().as_str(), KEY);
        self.state = valid();
        Ok(self.state.clone())
    }
    fn refresh(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        self.check(now)?;
        self.state = valid();
        Ok(self.state.clone())
    }
    fn deactivate(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        self.check(now)?;
        self.state = LicenseState::Missing;
        Ok(self.state.clone())
    }
}

fn app(control: Control) -> (Router, Arc<MemoryJobQueue>) {
    let queue = Arc::new(MemoryJobQueue::new());
    (
        router(AppState::new(queue.clone()).with_license(LicenseHandle::new(control))),
        queue,
    )
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    session: Option<&str>,
    body: Value,
) -> RawResponse {
    let headers: Vec<_> = session
        .map(|token| (SESSION_HEADER, token))
        .into_iter()
        .collect();
    let body = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).unwrap()
    };
    raw(call(app, method, path, &headers, body).await).await
}

#[tokio::test]
async fn disabled_status_is_always_available_and_management_routes_are_optional() {
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    let response = send(&app, "GET", "/v1/license", None, Value::Null).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({"state":"disabled"}));
    assert_response(&openapi(), "getLicense", &response);
    for action in ["activate", "refresh", "deactivate"] {
        assert_eq!(
            send(
                &app,
                "POST",
                &format!("/v1/license/{action}"),
                None,
                Value::Null
            )
            .await
            .status,
            404
        );
    }
}

#[tokio::test]
async fn status_bodies_and_management_round_trip_match_the_schema() {
    for (state, name) in [
        (LicenseState::Disabled, "disabled"),
        (LicenseState::Missing, "missing"),
        (LicenseState::Expired, "expired"),
        (LicenseState::OfflineTooLong, "offline_too_long"),
        (LicenseState::ClockRolledBack, "clock_rolled_back"),
        (LicenseState::WrongInstall, "wrong_install"),
        (LicenseState::Invalid, "invalid"),
    ] {
        let (app, _) = app(Control::new(state));
        let response = send(&app, "GET", "/v1/license", None, Value::Null).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.json(), json!({"state":name}));
        assert_response(&openapi(), "getLicense", &response);
    }
    let (app, _) = app(Control::new(LicenseState::Missing));
    for (method, path, body, id, expected) in [
        (
            "POST",
            "/v1/license/activate",
            json!({"license_key":KEY}),
            "activateLicense",
            "valid",
        ),
        ("GET", "/v1/license", Value::Null, "getLicense", "valid"),
        (
            "POST",
            "/v1/license/refresh",
            Value::Null,
            "refreshLicense",
            "valid",
        ),
        (
            "POST",
            "/v1/license/deactivate",
            Value::Null,
            "deactivateLicense",
            "missing",
        ),
    ] {
        let response = send(&app, method, path, None, body).await;
        assert_eq!(response.status, 200);
        assert_response(&openapi(), id, &response);
        if expected == "valid" {
            assert_eq!(
                response.json(),
                json!({"state":"valid", "clinic_name":"Sentetik Klinik", "seats":2, "expires_at":4_000_000_000_i64, "offline_until":3_000_000_000_i64})
            );
        } else {
            assert_eq!(response.json(), json!({"state":expected}));
        }
    }
}

#[tokio::test]
async fn malformed_or_extra_activation_fields_are_rejected() {
    let (app, _) = app(Control::new(LicenseState::Missing));
    for body in [
        json!({"license_key":"bozuk-anahtar"}),
        json!({"license_key":KEY, "extra":true}),
        json!({}),
        json!({"license_key":7}),
    ] {
        let response = send(&app, "POST", "/v1/license/activate", None, body).await;
        assert_eq!(response.status, 400);
        assert_eq!(response.json()["code"], "invalid_input");
        assert!(!String::from_utf8_lossy(&response.body).contains(KEY));
    }
    assert_eq!(
        send(&app, "GET", "/v1/license", None, Value::Null)
            .await
            .json(),
        json!({"state":"missing"})
    );
}

#[tokio::test]
async fn manager_errors_have_safe_documented_statuses() {
    for (error, status, code, retryable, message) in [
        (ManagerError::Storage, 500, "internal", false, "İç hata."),
        (
            ManagerError::InvalidRecord,
            500,
            "internal",
            false,
            "İç hata.",
        ),
        (
            ManagerError::InvalidServerKey,
            500,
            "internal",
            false,
            "İç hata.",
        ),
        (
            ManagerError::RandomUnavailable,
            500,
            "internal",
            false,
            "İç hata.",
        ),
        (
            ManagerError::Transport,
            503,
            "internal",
            true,
            "Lisans sunucusuna erişilemedi, biraz sonra yeniden deneyin.",
        ),
        (
            ManagerError::Http(503),
            503,
            "internal",
            true,
            "Lisans sunucusuna erişilemedi, biraz sonra yeniden deneyin.",
        ),
        (
            ManagerError::Http(429),
            429,
            "internal",
            true,
            "Çok fazla lisans isteği; biraz sonra yeniden deneyin.",
        ),
        (
            ManagerError::Http(404),
            404,
            "not_found",
            false,
            "Lisans anahtarı bulunamadı.",
        ),
        (
            ManagerError::Http(403),
            403,
            "forbidden",
            false,
            "Lisans reddedildi (iptal edilmiş ya da süresi dolmuş).",
        ),
        (
            ManagerError::Http(409),
            409,
            "conflict",
            false,
            "Koltuk sınırı dolu.",
        ),
        (
            ManagerError::Http(425),
            409,
            "conflict",
            true,
            "Aynı istek az önce işlendi; birkaç saniye sonra yeniden deneyin.",
        ),
        (
            ManagerError::AlreadyActive,
            409,
            "conflict",
            false,
            "Etkin lisans var; değiştirmek için önce bırakın.",
        ),
        (
            ManagerError::Http(400),
            502,
            "internal",
            false,
            "Lisans sunucusu isteği reddetti; bilgisayar saatini denetleyin.",
        ),
        (
            ManagerError::InvalidResponse,
            502,
            "internal",
            false,
            "Lisans sunucusu isteği reddetti; bilgisayar saatini denetleyin.",
        ),
        (
            ManagerError::TokenRejected(LicenseState::Invalid),
            409,
            "conflict",
            false,
            "Lisans belirteci kabul edilmedi; bilgisayar saatini denetleyin.",
        ),
        (
            ManagerError::Missing,
            409,
            "conflict",
            false,
            "Etkin lisans yok.",
        ),
    ] {
        let mut control = Control::new(LicenseState::Missing);
        control.errors.push_back(error);
        let (app, _) = app(control);
        let response = send(&app, "POST", "/v1/license/refresh", None, Value::Null).await;
        assert_eq!(response.status, status);
        let body = response.json();
        assert_eq!(body["code"], code);
        assert_eq!(body["message"], message);
        assert_eq!(body["retryable"], retryable);
        assert_response(&openapi(), "refreshLicense", &response);
    }
}

#[tokio::test]
async fn invalid_license_blocks_only_new_jobs_and_never_enqueues_them() {
    for state in [
        LicenseState::Missing,
        LicenseState::Expired,
        LicenseState::OfflineTooLong,
        LicenseState::ClockRolledBack,
        LicenseState::WrongInstall,
        LicenseState::Invalid,
    ] {
        let (app, queue) = app(Control::new(state));
        let response = send(
            &app,
            "POST",
            "/v1/jobs",
            None,
            serde_json::to_value(job_request()).unwrap(),
        )
        .await;
        assert_eq!(response.status, 403);
        assert_eq!(response.json()["code"], "forbidden");
        assert_eq!(response.json()["message"], "Lisans geçerli değil.");
        assert_response(&openapi(), "createJob", &response);
        assert!(queue.try_claim().is_none());
        let existing = queue.submit(job_request()).unwrap();
        assert!(queue.try_claim().is_some());
        queue
            .report_validation(
                &existing.job_id,
                serde_json::from_str(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../docs/contracts/capture_validation/example.json"
                )))
                .unwrap(),
            )
            .unwrap();
        queue
            .complete(
                &existing.job_id,
                fixture_result(&existing.job_id, &job_request()),
                fixture_glb(),
            )
            .unwrap();
        let path = format!("/v1/jobs/{}", existing.job_id.0);
        for suffix in ["", "/glb", "/events", "/validation"] {
            assert_eq!(
                send(&app, "GET", &format!("{path}{suffix}"), None, Value::Null)
                    .await
                    .status,
                200
            );
        }
        let cancellable = queue.submit(job_request()).unwrap();
        assert_eq!(
            send(
                &app,
                "POST",
                &format!("/v1/jobs/{}/cancel", cancellable.job_id.0),
                None,
                Value::Null
            )
            .await
            .status,
            200
        );
    }
}

#[tokio::test]
async fn valid_and_disabled_licenses_accept_jobs_but_manager_failure_is_internal() {
    for state in [valid(), LicenseState::Disabled] {
        let (app, queue) = app(Control::new(state));
        assert_eq!(
            send(
                &app,
                "POST",
                "/v1/jobs",
                None,
                serde_json::to_value(job_request()).unwrap()
            )
            .await
            .status,
            202
        );
        assert!(queue.try_claim().is_some());
    }
    let mut control = Control::new(valid());
    control.errors.push_back(ManagerError::Transport);
    let (app, queue) = app(control);
    let response = send(
        &app,
        "POST",
        "/v1/jobs",
        None,
        serde_json::to_value(job_request()).unwrap(),
    )
    .await;
    assert_eq!(response.status, 500);
    assert_eq!(response.json()["code"], "internal");
    assert_response(&openapi(), "createJob", &response);
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn setup_mode_and_user_permissions_apply_to_license_routes() {
    let (_directory, service) = auth_service();
    let app = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_auth(service)
            .with_license(LicenseHandle::new(Control::new(LicenseState::Missing))),
    );
    assert_eq!(
        send(&app, "POST", "/v1/license/refresh", None, Value::Null)
            .await
            .status,
        200
    );
    let password = "sentetik-kullanici-parolasi";
    assert_eq!(
        send(
            &app,
            "POST",
            "/v1/auth/setup",
            None,
            json!({"username":"admin", "display_name":"Sentetik Admin", "password":password})
        )
        .await
        .status,
        201
    );
    let login = send(
        &app,
        "POST",
        "/v1/auth/login",
        None,
        json!({"username":"admin", "password":password}),
    )
    .await;
    assert_eq!(login.status, 200);
    let admin = login.json()["session"].as_str().unwrap().to_owned();
    for role in ["doctor", "assistant"] {
        assert_eq!(send(&app, "POST", "/v1/users", Some(&admin), json!({"username":role, "display_name":"Sentetik Kullanıcı", "role":role, "password":password})).await.status, 201);
        let login = send(
            &app,
            "POST",
            "/v1/auth/login",
            None,
            json!({"username":role, "password":password}),
        )
        .await;
        assert_eq!(login.status, 200);
        let session = login.json()["session"].as_str().unwrap().to_owned();
        assert_eq!(
            send(&app, "GET", "/v1/license", Some(&session), Value::Null)
                .await
                .status,
            200
        );
        for action in ["activate", "refresh", "deactivate"] {
            let path = format!("/v1/license/{action}");
            let body = if action == "activate" {
                json!({"license_key":KEY})
            } else {
                Value::Null
            };
            let denied = send(&app, "POST", &path, Some(&session), body.clone()).await;
            assert_eq!(denied.status, 403);
            assert_eq!(denied.json()["code"], "forbidden");
            let anonymous = send(&app, "POST", &path, None, body.clone()).await;
            assert_eq!(anonymous.status, 401);
            assert_eq!(anonymous.json()["code"], "unauthorized");
            assert_eq!(
                send(&app, "POST", &path, Some(&admin), body).await.status,
                200
            );
        }
    }
    assert_eq!(
        send(&app, "GET", "/v1/license", None, Value::Null)
            .await
            .status,
        401
    );
}
