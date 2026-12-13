//! Kurulum modu, kullanıcı oturumu, roller ve 2FA (ADR 0016). Bütün veriler sentetiktir.

mod common;

use std::sync::Arc;

use axum::Router;
use common::*;
use naso_api::{AppState, MAX_AUTH_BODY_BYTES, SESSION_HEADER, SessionToken, router};
use naso_contracts::JobState;
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue};
use serde_json::{Value, json};
use tempfile::TempDir;

const ADMIN_PASSWORD: &str = "sentetik-yonetici-parolasi";
const PASSWORD: &str = "sentetik-kullanici-parolasi";

struct Api {
    app: Router,
    queue: Arc<MemoryJobQueue>,
    _directory: TempDir,
}

/// Durum kodu ve JSON gövde; gövde yoksa `Null`.
struct Reply {
    status: u16,
    body: Value,
    response: RawResponse,
}

impl Reply {
    fn expect(self, status: u16) -> Value {
        assert_eq!(self.status, status, "{}", self.body);
        self.body
    }

    fn error(self, status: u16, code: &str) -> Value {
        let body = self.expect(status);
        assert_eq!(body["code"], code, "{body}");
        assert_eq!(body["retryable"], false);
        body
    }
}

impl Api {
    fn new() -> Self {
        let (directory, service) = auth_service();
        let queue = Arc::new(MemoryJobQueue::new());
        Self {
            app: router(AppState::new(queue.clone()).with_auth(service)),
            queue,
            _directory: directory,
        }
    }

    async fn send_with(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Reply {
        let response = raw(call(&self.app, method, path, headers, body).await).await;
        let body = if response.body.is_empty()
            || response.header("content-type") != Some("application/json")
        {
            Value::Null
        } else {
            response.json()
        };
        Reply {
            status: response.status,
            body,
            response,
        }
    }

    /// `session` verilirse oturum başlığıyla, `body` `Null` değilse JSON gövdeyle gönderir.
    async fn send(&self, method: &str, path: &str, session: Option<&str>, body: Value) -> Reply {
        let headers: Vec<_> = session
            .map(|session| (SESSION_HEADER, session))
            .into_iter()
            .collect();
        let body = if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(&body).unwrap()
        };
        self.send_with(method, path, &headers, body).await
    }

    async fn get(&self, path: &str, session: Option<&str>) -> Reply {
        self.send("GET", path, session, Value::Null).await
    }

    async fn post(&self, path: &str, session: Option<&str>, body: Value) -> Reply {
        self.send("POST", path, session, body).await
    }

    async fn login_reply(&self, username: &str, password: &str, code: Option<&str>) -> Reply {
        self.post(
            "/v1/auth/login",
            None,
            json!({"username": username, "password": password, "code": code}),
        )
        .await
    }

    async fn login(&self, username: &str, password: &str) -> String {
        let body = self.login_reply(username, password, None).await.expect(200);
        assert_eq!(body["user"]["username"], username);
        body["session"].as_str().unwrap().to_owned()
    }

    /// İlk yöneticiyi oluşturur ve oturumunu döndürür.
    async fn setup(&self) -> String {
        self.post(
            "/v1/auth/setup",
            None,
            json!({
                "username": "yonetici",
                "display_name": "Sentetik Yönetici",
                "password": ADMIN_PASSWORD,
            }),
        )
        .await
        .expect(201);
        self.login("yonetici", ADMIN_PASSWORD).await
    }

    /// Kullanıcı oluşturur ve kimliğini döndürür.
    async fn create(&self, admin: &str, username: &str, role: &str) -> String {
        let body = self
            .post(
                "/v1/users",
                Some(admin),
                json!({
                    "username": username,
                    "display_name": "Sentetik Kullanıcı",
                    "role": role,
                    "password": PASSWORD,
                }),
            )
            .await
            .expect(201);
        assert_eq!(body["role"], role);
        body["id"].as_str().unwrap().to_owned()
    }

    async fn alive(&self, session: &str) -> bool {
        match self.get("/v1/auth/me", Some(session)).await.status {
            200 => true,
            401 => false,
            status => panic!("Beklenmeyen oturum yanıtı: {status}"),
        }
    }

    fn job_body() -> Value {
        serde_json::to_value(job_request()).unwrap()
    }
}

#[tokio::test]
async fn setup_mode_keeps_job_endpoints_open() {
    let api = Api::new();
    assert_eq!(
        api.get("/v1/auth/status", None).await.expect(200),
        json!({"setup_required": true, "user": null})
    );
    api.get("/v1/health", None).await.expect(200);
    let created = api
        .post("/v1/jobs", None, Api::job_body())
        .await
        .expect(202);
    let path = format!("/v1/jobs/{}", created["job_id"].as_str().unwrap());
    api.get(&path, None).await.expect(200);
    // Kurulum modunda oturum başlığı yorumlanmaz.
    api.get(&path, Some("gecersiz-oturum")).await.expect(200);
    // Sonuç henüz hazır değil: bu hata yeniden denenebilir olarak döner.
    for suffix in ["/glb", "/validation"] {
        let body = api.get(&format!("{path}{suffix}"), None).await.expect(409);
        assert_eq!(body["code"], "conflict", "{body}");
    }
    api.post(&format!("{path}/cancel"), None, Value::Null)
        .await
        .expect(200);
    api.get(&format!("{path}/events"), None).await.expect(200);

    // Hesap uçları oturumsuz açılmaz.
    for (method, path) in [
        ("GET", "/v1/auth/me"),
        ("POST", "/v1/auth/logout"),
        ("GET", "/v1/users"),
    ] {
        api.send(method, path, None, Value::Null)
            .await
            .error(401, "unauthorized");
    }
    api.login_reply("yonetici", ADMIN_PASSWORD, None)
        .await
        .error(401, "unauthorized");
}

#[tokio::test]
async fn setup_runs_once_and_validates_input() {
    let api = Api::new();
    for (username, password) in [("yonetici", "kisa"), ("  ", ADMIN_PASSWORD)] {
        api.post(
            "/v1/auth/setup",
            None,
            json!({"username": username, "display_name": "Sentetik", "password": password}),
        )
        .await
        .error(400, "invalid_input");
    }
    assert_eq!(
        api.get("/v1/auth/status", None).await.expect(200)["setup_required"],
        true
    );

    let admin = api.setup().await;
    let second = json!({
        "username": "ikinci",
        "display_name": "Sentetik",
        "password": ADMIN_PASSWORD,
    });
    for session in [None, Some(admin.as_str())] {
        api.post("/v1/auth/setup", session, second.clone())
            .await
            .error(409, "conflict");
    }

    assert_eq!(
        api.get("/v1/auth/status", None).await.expect(200),
        json!({"setup_required": false, "user": null})
    );
    assert_eq!(
        api.get("/v1/auth/status", Some("gecersiz"))
            .await
            .expect(200)["user"],
        Value::Null
    );
    let user = api.get("/v1/auth/status", Some(&admin)).await.expect(200)["user"].clone();
    assert_eq!(user, api.get("/v1/auth/me", Some(&admin)).await.expect(200));
    assert_eq!(
        user.as_object().unwrap().keys().collect::<Vec<_>>(),
        [
            "disabled",
            "display_name",
            "id",
            "role",
            "totp_enabled",
            "username"
        ]
    );
    assert_eq!(user["role"], "admin");
}

#[tokio::test]
async fn job_endpoints_require_a_session_after_setup() {
    let api = Api::new();
    let created = api
        .post("/v1/jobs", None, Api::job_body())
        .await
        .expect(202);
    let id = created["job_id"].as_str().unwrap().to_owned();
    let path = format!("/v1/jobs/{id}");
    let admin = api.setup().await;

    let routes = [
        ("POST", "/v1/jobs".to_owned()),
        ("GET", path.clone()),
        ("GET", format!("{path}/events")),
        ("GET", format!("{path}/glb")),
        ("GET", format!("{path}/validation")),
        ("POST", format!("{path}/cancel")),
    ];
    for (method, route) in &routes {
        for session in [None, Some("gecersiz-oturum")] {
            let body = if route == "/v1/jobs" {
                Api::job_body()
            } else {
                Value::Null
            };
            let reply = api.send(method, route, session, body).await;
            assert_eq!(
                reply.response.header("www-authenticate"),
                Some("NasoFrame-Session")
            );
            assert_eq!(reply.response.header("cache-control"), Some("no-store"));
            reply.error(401, "unauthorized");
        }
    }
    // Denetim gövdeden öncedir ve yinelenen oturum başlığı kabul edilmez.
    api.send_with(
        "POST",
        "/v1/jobs",
        &[("content-type", "text/plain")],
        vec![],
    )
    .await
    .error(401, "unauthorized");
    api.send_with(
        "GET",
        &path,
        &[(SESSION_HEADER, &admin), (SESSION_HEADER, &admin)],
        vec![],
    )
    .await
    .error(401, "unauthorized");
    assert_eq!(api.send("HEAD", &path, None, Value::Null).await.status, 401);
    // Reddedilen istekler iş oluşturmadı ve iptal etmedi.
    let id = naso_contracts::JobId(id);
    assert_eq!(api.queue.status(&id).unwrap().state, JobState::Queued);
    assert_eq!(api.queue.try_claim().unwrap().job_id, id);
    assert!(api.queue.try_claim().is_none());

    api.get("/v1/health", None).await.expect(200);
    api.get("/v1/auth/status", None).await.expect(200);
    api.send("PUT", "/v1/jobs", None, Value::Null)
        .await
        .error(405, "invalid_input");
    api.get(&path, Some(&admin)).await.expect(200);
    api.post("/v1/jobs", Some(&admin), Api::job_body())
        .await
        .expect(202);
}

#[tokio::test]
async fn event_stream_is_checked_when_it_opens() {
    let api = Api::new();
    let admin = api.setup().await;
    let created = api
        .post("/v1/jobs", Some(&admin), Api::job_body())
        .await
        .expect(202);
    let id = naso_contracts::JobId(created["job_id"].as_str().unwrap().into());
    let path = format!("/v1/jobs/{}/events", id.0);
    let stream = call(&api.app, "GET", &path, &[(SESSION_HEADER, &admin)], vec![]).await;
    assert_eq!(stream.status(), 200);
    api.post("/v1/auth/logout", Some(&admin), Value::Null)
        .await
        .expect(204);
    api.queue.request_cancel(&id).unwrap();
    // Açık akış kesilmez; yeni bağlantı oturum ister.
    let events = parse_sse(std::str::from_utf8(&raw(stream).await.body).unwrap());
    let last: Value = serde_json::from_str(&events.last().unwrap().data).unwrap();
    assert_eq!(last["state"], "cancelled");
    api.get(&path, Some(&admin))
        .await
        .error(401, "unauthorized");
}

#[tokio::test]
async fn roles_separate_job_access_from_user_management() {
    let api = Api::new();
    let admin = api.setup().await;
    let admin_id = api.get("/v1/auth/me", Some(&admin)).await.expect(200)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let doctor_id = api.create(&admin, "hekim", "doctor").await;
    let assistant_id = api.create(&admin, "asistan", "assistant").await;

    for username in ["hekim", "asistan"] {
        let session = api.login(username, PASSWORD).await;
        let session = Some(session.as_str());
        let created = api
            .post("/v1/jobs", session, Api::job_body())
            .await
            .expect(202);
        let path = format!("/v1/jobs/{}", created["job_id"].as_str().unwrap());
        api.get(&path, session).await.expect(200);
        api.post(&format!("{path}/cancel"), session, Value::Null)
            .await
            .expect(200);
        for (method, path, body) in [
            ("GET", "/v1/users".to_owned(), Value::Null),
            (
                "POST",
                "/v1/users".to_owned(),
                json!({"username": "yeni", "display_name": "Sentetik", "role": "admin", "password": PASSWORD}),
            ),
            (
                "PATCH",
                format!("/v1/users/{admin_id}"),
                json!({"disabled": true}),
            ),
            ("DELETE", format!("/v1/users/{admin_id}"), Value::Null),
            (
                "POST",
                format!("/v1/users/{admin_id}/password"),
                json!({"new_password": PASSWORD}),
            ),
            (
                "POST",
                format!("/v1/users/{admin_id}/totp/reset"),
                Value::Null,
            ),
        ] {
            api.send(method, &path, session, body)
                .await
                .error(403, "forbidden");
        }
    }

    let users = api.get("/v1/users", Some(&admin)).await.expect(200);
    let users = users.as_array().unwrap();
    assert_eq!(users.len(), 3);
    assert!(
        users
            .iter()
            .all(|user| user.as_object().unwrap().len() == 6)
    );

    for (username, role) in [("yeni", "root"), ("yeni", "Admin")] {
        api.post(
            "/v1/users",
            Some(&admin),
            json!({"username": username, "display_name": "Sentetik", "role": role, "password": PASSWORD}),
        )
        .await
        .error(400, "invalid_input");
    }
    api.post(
        "/v1/users",
        Some(&admin),
        json!({"username": "HEKİM", "display_name": "Sentetik", "role": "doctor", "password": PASSWORD}),
    )
    .await
    .error(409, "conflict");

    let assistant = format!("/v1/users/{assistant_id}");
    api.send("PATCH", &assistant, Some(&admin), json!({}))
        .await
        .error(400, "invalid_input");
    let updated = api
        .send("PATCH", &assistant, Some(&admin), json!({"role": "doctor"}))
        .await
        .expect(200);
    assert_eq!(updated["role"], "doctor");
    assert_eq!(updated["disabled"], false);
    let updated = api
        .send("PATCH", &assistant, Some(&admin), json!({"disabled": true}))
        .await
        .expect(200);
    // Gönderilmeyen alan korunur.
    assert_eq!(updated["role"], "doctor");
    assert_eq!(updated["disabled"], true);

    let missing = "/v1/users/00000000000000000000000000000000";
    api.send("PATCH", missing, Some(&admin), json!({"disabled": true}))
        .await
        .error(404, "not_found");
    api.send("DELETE", missing, Some(&admin), Value::Null)
        .await
        .error(404, "not_found");

    let own = format!("/v1/users/{admin_id}");
    for change in [json!({"role": "doctor"}), json!({"disabled": true})] {
        api.send("PATCH", &own, Some(&admin), change)
            .await
            .error(409, "conflict");
    }
    api.send("DELETE", &own, Some(&admin), Value::Null)
        .await
        .error(409, "conflict");
    api.post(
        &format!("{own}/password"),
        Some(&admin),
        json!({"new_password": PASSWORD}),
    )
    .await
    .error(409, "conflict");
    api.post(&format!("{own}/totp/reset"), Some(&admin), Value::Null)
        .await
        .error(403, "forbidden");

    api.send(
        "DELETE",
        &format!("/v1/users/{doctor_id}"),
        Some(&admin),
        Value::Null,
    )
    .await
    .expect(204);
    api.login_reply("hekim", PASSWORD, None)
        .await
        .error(401, "unauthorized");
    assert!(api.alive(&admin).await);
}

#[tokio::test]
async fn logout_and_account_changes_drop_sessions() {
    let api = Api::new();
    let admin = api.setup().await;
    let other = api.login("yonetici", ADMIN_PASSWORD).await;
    api.post("/v1/auth/logout", Some(&other), Value::Null)
        .await
        .expect(204);
    assert!(!api.alive(&other).await);
    assert!(api.alive(&admin).await);
    api.post("/v1/auth/logout", Some(&other), Value::Null)
        .await
        .error(401, "unauthorized");

    let id = api.create(&admin, "asistan", "assistant").await;
    let first = api.login("asistan", PASSWORD).await;
    let second = api.login("asistan", PASSWORD).await;
    let changed = "sentetik-degisen-parola";
    let body = api
        .post(
            "/v1/auth/password",
            Some(&first),
            json!({"current_password": "sentetik-yanlis-parola", "new_password": changed}),
        )
        .await
        .error(401, "unauthorized");
    assert_eq!(body["message"], "Parola ya da doğrulama kodu hatalı.");
    api.post(
        "/v1/auth/password",
        Some(&first),
        json!({"current_password": PASSWORD, "new_password": "kisa"}),
    )
    .await
    .error(400, "invalid_input");
    assert!(api.alive(&first).await);
    api.post(
        "/v1/auth/password",
        Some(&first),
        json!({"current_password": PASSWORD, "new_password": changed}),
    )
    .await
    .expect(204);
    assert!(!api.alive(&first).await);
    assert!(!api.alive(&second).await);
    api.login_reply("asistan", PASSWORD, None)
        .await
        .error(401, "unauthorized");

    let session = api.login("asistan", changed).await;
    let reset = "sentetik-sifirlanan-parola";
    api.post(
        &format!("/v1/users/{id}/password"),
        Some(&admin),
        json!({"new_password": reset}),
    )
    .await
    .expect(204);
    assert!(!api.alive(&session).await);

    let session = api.login("asistan", reset).await;
    let user = format!("/v1/users/{id}");
    api.send("PATCH", &user, Some(&admin), json!({"role": "doctor"}))
        .await
        .expect(200);
    assert!(!api.alive(&session).await);

    let session = api.login("asistan", reset).await;
    api.send("PATCH", &user, Some(&admin), json!({"disabled": true}))
        .await
        .expect(200);
    assert!(!api.alive(&session).await);
    api.get("/v1/jobs/yok", Some(&session))
        .await
        .error(401, "unauthorized");
    api.login_reply("asistan", reset, None)
        .await
        .error(401, "unauthorized");

    api.send("PATCH", &user, Some(&admin), json!({"disabled": false}))
        .await
        .expect(200);
    let session = api.login("asistan", reset).await;
    api.send("DELETE", &user, Some(&admin), Value::Null)
        .await
        .expect(204);
    assert!(!api.alive(&session).await);
}

#[tokio::test]
async fn two_factor_enrolment_login_and_removal() {
    let api = Api::new();
    let admin = api.setup().await;
    let id = api.create(&admin, "asistan", "assistant").await;
    let session = api.login("asistan", PASSWORD).await;

    api.post(
        "/v1/auth/totp/begin",
        Some(&session),
        json!({"password": "sentetik-yanlis-parola"}),
    )
    .await
    .error(401, "unauthorized");
    api.post(
        "/v1/auth/totp/confirm",
        Some(&session),
        json!({"code": "000000"}),
    )
    .await
    .error(409, "conflict");
    let reply = api
        .post(
            "/v1/auth/totp/begin",
            Some(&session),
            json!({"password": PASSWORD}),
        )
        .await;
    assert_eq!(reply.response.header("cache-control"), Some("no-store"));
    let setup = reply.expect(200);
    let secret = setup["secret"].as_str().unwrap().to_owned();
    assert!(
        setup["uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );

    api.post(
        "/v1/auth/totp/confirm",
        Some(&session),
        json!({"code": "abcdef"}),
    )
    .await
    .error(401, "unauthorized");
    let reply = api
        .post(
            "/v1/auth/totp/confirm",
            Some(&session),
            json!({"code": totp_code(&secret, totp_step())}),
        )
        .await;
    assert_eq!(reply.response.header("cache-control"), Some("no-store"));
    let codes: Vec<String> =
        serde_json::from_value(reply.expect(200)["recovery_codes"].clone()).unwrap();
    assert_eq!(codes.len(), 8);
    assert!(!api.alive(&session).await);

    for code in [None, Some("")] {
        let reply = api.login_reply("asistan", PASSWORD, code).await;
        assert_eq!(
            reply.response.header("www-authenticate"),
            Some("NasoFrame-Session")
        );
        reply.error(401, "second_factor_required");
    }
    // Parola yanlışsa ikinci etkenin varlığı açığa çıkmaz.
    api.login_reply("asistan", "sentetik-yanlis-parola", None)
        .await
        .error(401, "unauthorized");
    api.login_reply("asistan", PASSWORD, Some("abcdef"))
        .await
        .error(401, "unauthorized");
    let next = totp_code(&secret, totp_step() + 1);
    let reply = api.login_reply("asistan", PASSWORD, Some(&next)).await;
    assert_eq!(reply.response.header("cache-control"), Some("no-store"));
    let body = reply.expect(200);
    assert_eq!(body["user"]["totp_enabled"], true);
    let session = body["session"].as_str().unwrap().to_owned();
    api.post(
        "/v1/auth/totp/begin",
        Some(&session),
        json!({"password": PASSWORD}),
    )
    .await
    .error(409, "conflict");

    api.login_reply("asistan", PASSWORD, Some(&codes[0]))
        .await
        .expect(200);
    api.login_reply("asistan", PASSWORD, Some(&codes[0]))
        .await
        .error(401, "unauthorized");

    api.post(
        "/v1/auth/totp/disable",
        Some(&session),
        json!({"password": PASSWORD, "code": ""}),
    )
    .await
    .error(401, "second_factor_required");
    api.post(
        "/v1/auth/totp/disable",
        Some(&session),
        json!({"password": PASSWORD, "code": "abcdef"}),
    )
    .await
    .error(401, "unauthorized");
    api.post(
        "/v1/auth/totp/disable",
        Some(&session),
        json!({"password": PASSWORD, "code": codes[1]}),
    )
    .await
    .expect(204);
    assert!(!api.alive(&session).await);
    let session = api.login("asistan", PASSWORD).await;
    api.post(
        "/v1/auth/totp/disable",
        Some(&session),
        json!({"password": PASSWORD, "code": codes[2]}),
    )
    .await
    .error(409, "conflict");

    // Yönetici sıfırlaması ikinci etkeni kapatır ve hedefin oturumlarını düşürür.
    let setup = api
        .post(
            "/v1/auth/totp/begin",
            Some(&session),
            json!({"password": PASSWORD}),
        )
        .await
        .expect(200);
    let secret = setup["secret"].as_str().unwrap();
    api.post(
        "/v1/auth/totp/confirm",
        Some(&session),
        json!({"code": totp_code(secret, totp_step())}),
    )
    .await
    .expect(200);
    api.login_reply("asistan", PASSWORD, None)
        .await
        .error(401, "second_factor_required");
    api.post(
        &format!("/v1/users/{id}/totp/reset"),
        Some(&admin),
        Value::Null,
    )
    .await
    .expect(204);
    api.login("asistan", PASSWORD).await;
}

#[tokio::test]
async fn account_bodies_have_a_smaller_limit() {
    let api = Api::new();
    let mut body = serde_json::to_vec(&json!({
        "username": "yonetici",
        "display_name": "Sentetik",
        "password": ADMIN_PASSWORD,
    }))
    .unwrap();
    body.resize(MAX_AUTH_BODY_BYTES + 1, b' ');
    api.send_with("POST", "/v1/auth/setup", &[], body.clone())
        .await
        .error(413, "invalid_input");
    body.truncate(MAX_AUTH_BODY_BYTES);
    api.send_with("POST", "/v1/auth/setup", &[], body)
        .await
        .expect(201);

    // İş isteğinin 1 MiB sınırı değişmez.
    let admin = api.login("yonetici", ADMIN_PASSWORD).await;
    let mut job = serde_json::to_vec(&job_request()).unwrap();
    job.resize(MAX_AUTH_BODY_BYTES * 2, b' ');
    api.send_with("POST", "/v1/jobs", &[(SESSION_HEADER, &admin)], job)
        .await
        .expect(202);
}

#[tokio::test]
async fn cors_allows_the_session_header_and_user_methods() {
    let api = Api::new();
    let origin = "http://localhost:5173";
    let reply = api
        .send_with(
            "OPTIONS",
            "/v1/users/sentetik",
            &[
                ("origin", origin),
                ("access-control-request-method", "DELETE"),
                ("access-control-request-headers", "x-nasoframe-session"),
            ],
            vec![],
        )
        .await;
    assert_eq!(reply.status, 200);
    let tokens = |name: &str| -> Vec<String> {
        let mut values: Vec<_> = reply
            .response
            .header(name)
            .unwrap()
            .split(',')
            .map(|value| value.trim().to_ascii_lowercase())
            .collect();
        values.sort();
        values
    };
    assert_eq!(
        tokens("access-control-allow-methods"),
        ["delete", "get", "options", "patch", "post"]
    );
    assert_eq!(
        tokens("access-control-allow-headers"),
        [
            "authorization",
            "content-type",
            "last-event-id",
            SESSION_HEADER
        ]
    );
    // 401 yanıtı izinli kaynağa CORS başlığıyla döner; yasak kaynak hesap uçlarına ulaşamaz.
    let reply = api
        .send_with("GET", "/v1/auth/me", &[("origin", origin)], vec![])
        .await;
    assert_eq!(
        reply.response.header("access-control-allow-origin"),
        Some(origin)
    );
    reply.error(401, "unauthorized");
    api.send_with(
        "POST",
        "/v1/auth/setup",
        &[("origin", "http://evil.example")],
        vec![],
    )
    .await
    .error(403, "invalid_input");
}

#[tokio::test]
async fn shell_token_is_still_required_with_accounts() {
    let (_directory, service) = auth_service();
    let token = "sentetik-belirtec-0123456789abcdef";
    let app = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_token(SessionToken::new(token).unwrap())
            .with_auth(service),
    );
    let bearer = format!("Bearer {token}");
    for path in ["/v1/auth/status", "/v1/auth/me", "/v1/users"] {
        let response = raw(call(&app, "GET", path, &[], vec![]).await).await;
        assert_eq!(response.status, 401);
        assert_eq!(response.header("www-authenticate"), Some("Bearer"));
        assert_eq!(response.json()["code"], "invalid_input");
    }
    let response = raw(call(
        &app,
        "GET",
        "/v1/auth/status",
        &[("authorization", &bearer)],
        vec![],
    )
    .await)
    .await;
    assert_eq!(response.status, 200);
    let response = raw(call(
        &app,
        "GET",
        "/v1/auth/me",
        &[("authorization", &bearer)],
        vec![],
    )
    .await)
    .await;
    assert_eq!(response.status, 401);
    assert_eq!(response.json()["code"], "unauthorized");
}

#[tokio::test]
async fn account_routes_do_not_exist_without_an_auth_service() {
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    for path in ["/v1/auth/status", "/v1/users"] {
        let response = raw(call(&app, "GET", path, &[], vec![]).await).await;
        assert_eq!(response.status, 404);
    }
}
