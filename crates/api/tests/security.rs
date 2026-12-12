//! Yerel API'nin Host, Origin, CSRF ve CORS sözleşmelerinin sentetik güvenlik testleri.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, HeaderValue, Method, Request, StatusCode},
    response::Response,
};
use http_body_util::BodyExt;
use naso_api::{
    AppState, DEFAULT_ALLOWED_ORIGINS, SecurityError, SecurityPolicy, is_host_allowed, router,
};
use naso_contracts::{
    ErrorCode, ErrorInfo, JOB_SCHEMA_VERSION, JobRequest, JobState, JobStatusResponse, MediaInput,
    MediaKind, QualityMode,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue};
use tokio::time::timeout;
use tower::ServiceExt;

const WAIT: Duration = Duration::from_secs(5);
const HOST: &str = "127.0.0.1:48080";
const ORIGIN: &str = "http://localhost:5173";

fn app() -> Router {
    router(AppState::new(Arc::new(MemoryJobQueue::new())))
}

fn job_request() -> JobRequest {
    JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: "sentetik-dosya".into(),
            kind: MediaKind::Photo,
            view: None,
        }],
    }
}

fn empty_request(method: Method, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", HOST)
        .body(Body::empty())
        .unwrap()
}

fn json_request() -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/v1/jobs")
        .header("host", HOST)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&job_request()).unwrap()))
        .unwrap()
}

fn with_origin(mut request: Request<Body>, origin: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("origin", origin.parse().unwrap());
    request
}

async fn send(app: &Router, request: Request<Body>) -> Response {
    timeout(WAIT, app.clone().oneshot(request))
        .await
        .expect("HTTP yanıtı zamanında gelmeli.")
        .expect("Yönlendirici isteği işlemeli.")
}

async fn bytes(response: Response) -> Vec<u8> {
    timeout(WAIT, response.into_body().collect())
        .await
        .expect("Yanıt gövdesi zamanında bitmeli.")
        .expect("Yanıt gövdesi okunmalı.")
        .to_bytes()
        .to_vec()
}

fn common_headers(response: &Response) {
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    assert_eq!(response.headers()["cache-control"], "no-store");
}

fn header_tokens(headers: &HeaderMap, name: &str) -> BTreeSet<String> {
    headers
        .get_all(name)
        .iter()
        .flat_map(|value| value.to_str().unwrap().split(','))
        .map(|value| value.trim().to_ascii_lowercase())
        .collect()
}

fn assert_cors(response: &Response, origin: &str) {
    let headers = response.headers();
    assert_eq!(headers["access-control-allow-origin"], origin);
    assert!(header_tokens(headers, "vary").contains("origin"));
    assert!(!headers.contains_key("access-control-allow-credentials"));
    for (name, value) in headers {
        if name.as_str().starts_with("access-control-") {
            assert!(
                value
                    .to_str()
                    .unwrap()
                    .split(',')
                    .all(|part| part.trim() != "*"),
                "CORS başlıklarında joker değer bulunmamalı."
            );
        }
    }
}

async fn assert_error(response: Response, status: StatusCode, code: ErrorCode, message: &str) {
    assert_eq!(response.status(), status);
    common_headers(&response);
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = bytes(response).await;
    let expected = ErrorInfo {
        code,
        message: message.into(),
        stage: None,
        file_id: None,
        view: None,
        retryable: false,
    };
    let info: ErrorInfo = serde_json::from_slice(&body).unwrap();
    assert_eq!(info, expected);
    // Tür çözümlemesinin görmezden gelebileceği ek JSON alanları da reddedilir.
    let actual: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(actual, serde_json::to_value(expected).unwrap());
}

async fn assert_forbidden(response: Response) {
    assert!(
        response
            .headers()
            .keys()
            .all(|name| !name.as_str().starts_with("access-control-"))
    );
    assert_error(
        response,
        StatusCode::FORBIDDEN,
        ErrorCode::InvalidInput,
        "Bu kaynaktan erişime izin verilmiyor.",
    )
    .await;
}

#[tokio::test]
async fn allowed_hosts_reach_health() {
    let app = app();
    for host in [
        "127.0.0.1:48080",
        "localhost:48080",
        "LOCALHOST:5000",
        "[::1]:48080",
        "127.0.0.1",
    ] {
        let mut request = empty_request(Method::GET, "/v1/health");
        request.headers_mut().insert("host", host.parse().unwrap());
        assert_eq!(send(&app, request).await.status(), StatusCode::OK, "{host}");
    }
}

#[tokio::test]
async fn forbidden_hosts_return_identical_safe_errors() {
    let app = app();
    for host in [
        "evil.example:48080",
        "127.0.0.1.evil.example:48080",
        "localhost.evil.example",
        "0.0.0.0:48080",
        "192.168.1.5:48080",
        "localhost:abc",
        "localhost:",
        "localhost:0",
        "localhost:99999",
        "[::1",
        "user@localhost",
        "",
    ] {
        let mut request = with_origin(empty_request(Method::GET, "/v1/health"), ORIGIN);
        request.headers_mut().insert("host", host.parse().unwrap());
        assert_forbidden(send(&app, request).await).await;
    }
    let mut request = empty_request(Method::GET, "/v1/health");
    request
        .headers_mut()
        .insert("host", HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap());
    assert_forbidden(send(&app, request).await).await;
}

#[tokio::test]
async fn host_presence_duplicates_and_uri_authority_are_checked() {
    let app = app();
    let mut missing = empty_request(Method::GET, "/v1/health");
    missing.headers_mut().remove("host");
    assert_forbidden(send(&app, missing).await).await;

    let mut duplicate = empty_request(Method::GET, "/v1/health");
    duplicate
        .headers_mut()
        .append("host", HOST.parse().unwrap());
    assert_forbidden(send(&app, duplicate).await).await;

    let hostile_uri = empty_request(Method::GET, "http://evil.example/v1/health");
    assert_forbidden(send(&app, hostile_uri).await).await;

    let mut allowed_uri = empty_request(Method::GET, "http://127.0.0.1:48080/v1/health");
    allowed_uri.headers_mut().remove("host");
    assert_eq!(send(&app, allowed_uri).await.status(), StatusCode::OK);

    let mut hostile_header = empty_request(Method::GET, "http://127.0.0.1:48080/v1/health");
    hostile_header
        .headers_mut()
        .insert("host", "evil.example".parse().unwrap());
    assert_forbidden(send(&app, hostile_header).await).await;
}

#[test]
fn host_validation_requires_exact_loopback_names_and_valid_ports() {
    for host in [
        "127.0.0.1:48080",
        "localhost:48080",
        "LOCALHOST:5000",
        "[::1]:48080",
        "127.0.0.1",
        "LocalHost",
        "127.0.0.1:65535",
        "[::1]",
    ] {
        assert!(is_host_allowed(host), "{host}");
    }
    for host in [
        "evil.example:48080",
        "127.0.0.1.evil.example:48080",
        "localhost.evil.example",
        "0.0.0.0:48080",
        "192.168.1.5:48080",
        "localhost:abc",
        "localhost:",
        "localhost:0",
        "localhost:08080",
        "127.0.0.1:048080",
        "localhost:99999",
        "[::1",
        "user@localhost",
        "",
        "127.0.0.2",
        "[::1]:",
        "localhost.",
    ] {
        assert!(!is_host_allowed(host), "{host}");
    }
}

#[tokio::test]
async fn requests_without_origin_have_no_allow_origin_header() {
    let response = send(&app(), empty_request(Method::GET, "/v1/health")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
}

#[tokio::test]
async fn every_default_origin_is_allowed_without_credentials_or_wildcards() {
    let app = app();
    for origin in DEFAULT_ALLOWED_ORIGINS {
        let response = send(
            &app,
            with_origin(empty_request(Method::GET, "/v1/health"), origin),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_cors(&response, origin);
    }
}

#[tokio::test]
async fn uppercase_origin_is_guarded_case_insensitively_and_echoed_exactly() {
    let app = app();
    let origin = "HTTP://LOCALHOST:5173";
    let response = send(
        &app,
        with_origin(empty_request(Method::GET, "/v1/health"), origin),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["access-control-allow-origin"], origin);
    assert!(header_tokens(response.headers(), "vary").contains("origin"));
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-credentials")
    );

    let request = with_origin(
        empty_request(Method::GET, "/v1/health"),
        "HTTP://EVIL.EXAMPLE",
    );
    assert_forbidden(send(&app, request).await).await;
}

#[tokio::test]
async fn forbidden_and_non_utf8_origins_return_safe_errors() {
    let app = app();
    for origin in [
        "http://evil.example",
        "null",
        "http://localhost:5173.evil.example",
        "http://localhost:9999",
        "https://localhost:5173",
        "http://localhost:5173/",
        "",
    ] {
        let request = with_origin(empty_request(Method::GET, "/v1/health"), origin);
        assert_forbidden(send(&app, request).await).await;
    }
    let mut request = empty_request(Method::GET, "/v1/health");
    request
        .headers_mut()
        .insert("origin", HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap());
    assert_forbidden(send(&app, request).await).await;
}

#[tokio::test]
async fn forbidden_origin_is_rejected_before_routes_and_method_fallbacks() {
    let app = app();
    for request in [
        empty_request(Method::GET, "/v1/health"),
        json_request(),
        empty_request(Method::POST, "/v1/jobs/yok/cancel"),
        empty_request(Method::OPTIONS, "/v1/jobs"),
        empty_request(Method::GET, "/nope"),
        empty_request(Method::DELETE, "/v1/jobs"),
    ] {
        assert_forbidden(send(&app, with_origin(request, "http://evil.example")).await).await;
    }
    for (method, path) in [(Method::GET, "/nope"), (Method::DELETE, "/v1/jobs")] {
        let mut request = empty_request(method, path);
        request
            .headers_mut()
            .insert("host", "evil.example".parse().unwrap());
        assert_forbidden(send(&app, request).await).await;
    }
}

#[tokio::test]
async fn csrf_cancel_cannot_change_queued_job_but_originless_cancel_can() {
    let queue = Arc::new(MemoryJobQueue::new());
    let id = queue.submit(job_request()).unwrap().job_id;
    let app = router(AppState::new(queue.clone()));
    let path = format!("/v1/jobs/{}/cancel", id.0);
    let request = with_origin(empty_request(Method::POST, &path), "http://evil.example");
    assert_forbidden(send(&app, request).await).await;
    assert_eq!(queue.status(&id).unwrap().state, JobState::Queued);

    let response = send(&app, empty_request(Method::POST, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let status: JobStatusResponse = serde_json::from_slice(&bytes(response).await).unwrap();
    status.validate().unwrap();
    assert_eq!(status.job_id, id);
    assert_eq!(status.state, JobState::Cancelled);
    assert_eq!(queue.status(&id).unwrap().state, JobState::Cancelled);
}

#[tokio::test]
async fn duplicate_origins_are_rejected_even_when_both_are_allowed() {
    let mut request = with_origin(empty_request(Method::GET, "/v1/health"), ORIGIN);
    request
        .headers_mut()
        .append("origin", ORIGIN.parse().unwrap());
    assert_forbidden(send(&app(), request).await).await;
}

#[tokio::test]
async fn forbidden_origin_cannot_submit_work_or_obtain_location() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = router(AppState::new(queue.clone()));
    let response = send(&app, with_origin(json_request(), "http://evil.example")).await;
    assert!(!response.headers().contains_key("location"));
    assert_forbidden(response).await;
    assert!(queue.try_claim().is_none());
}

#[tokio::test]
async fn preflight_exposes_only_the_declared_methods_and_headers() {
    let mut request = with_origin(empty_request(Method::OPTIONS, "/v1/jobs"), ORIGIN);
    request
        .headers_mut()
        .insert("access-control-request-method", "POST".parse().unwrap());
    request.headers_mut().insert(
        "access-control-request-headers",
        "content-type".parse().unwrap(),
    );
    let response = send(&app(), request).await;
    assert!(response.status().is_success());
    common_headers(&response);
    assert_cors(&response, ORIGIN);
    assert_eq!(
        header_tokens(response.headers(), "access-control-allow-methods"),
        BTreeSet::from(["get".into(), "post".into(), "options".into()])
    );
    assert_eq!(
        header_tokens(response.headers(), "access-control-allow-headers"),
        BTreeSet::from([
            "authorization".into(),
            "content-type".into(),
            "last-event-id".into()
        ])
    );
    assert_eq!(response.headers()["access-control-max-age"], "600");
}

#[tokio::test]
async fn allowed_origin_can_create_jobs_and_read_location() {
    let response = send(&app(), with_origin(json_request(), ORIGIN)).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_cors(&response, ORIGIN);
    assert_eq!(
        header_tokens(response.headers(), "access-control-expose-headers"),
        BTreeSet::from(["location".into(), "retry-after".into()])
    );
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let status: JobStatusResponse = serde_json::from_slice(&bytes(response).await).unwrap();
    status.validate().unwrap();
    assert_eq!(location, format!("/v1/jobs/{}", status.job_id.0));
}

#[tokio::test]
async fn allowed_origin_can_read_not_found_errors() {
    let request = with_origin(empty_request(Method::GET, "/v1/jobs/yok"), ORIGIN);
    let response = send(&app(), request).await;
    assert_cors(&response, ORIGIN);
    assert_error(
        response,
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "İş bulunamadı.",
    )
    .await;
}

#[tokio::test]
async fn allowed_origin_can_open_events_for_a_running_job() {
    let queue = Arc::new(MemoryJobQueue::new());
    let id = queue.submit(job_request()).unwrap().job_id;
    assert_eq!(queue.try_claim().unwrap().job_id, id);
    assert_eq!(queue.status(&id).unwrap().state, JobState::Running);
    let app = router(AppState::new(queue.clone()));
    let path = format!("/v1/jobs/{}/events", id.0);
    let response = send(&app, with_origin(empty_request(Method::GET, &path), ORIGIN)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_cors(&response, ORIGIN);
    // Açık SSE gövdesi tüketilmez; çalışan durum zamanlamadan bağımsız kurulmuştur.
    drop(response);
    queue.mark_cancelled(&id).unwrap();
}

#[test]
fn default_policy_keeps_the_exact_ordered_seven_origin_allowlist() {
    let expected = [
        "http://localhost:5173",
        "http://127.0.0.1:5173",
        "http://localhost:4173",
        "http://127.0.0.1:4173",
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ];
    assert_eq!(DEFAULT_ALLOWED_ORIGINS, expected);
    assert_eq!(SecurityPolicy::default().allowed_origins(), expected);
    assert_eq!(SecurityPolicy::local_default(), SecurityPolicy::default());
}

#[test]
fn custom_origins_are_normalized_deduplicated_and_matched_exactly() {
    let mut policy = SecurityPolicy::default();
    for (raw, normalized) in [
        ("http://localhost:3000", "http://localhost:3000"),
        ("HTTPS://App.Example:8443", "https://app.example:8443"),
        ("http://[::1]:5173", "http://[::1]:5173"),
        ("a+b-c.d://example:65535", "a+b-c.d://example:65535"),
    ] {
        let before = policy.allowed_origins().len();
        policy = policy.allow_origin(raw).unwrap();
        assert_eq!(policy.allowed_origins().len(), before + 1);
        assert_eq!(policy.allowed_origins().last().unwrap(), normalized);
        assert!(policy.is_origin_allowed(raw));
        assert!(policy.is_origin_allowed(normalized));
        assert!(!policy.is_origin_allowed(&format!("{normalized}/")));
        policy = policy
            .allow_origin(&normalized.to_ascii_uppercase())
            .unwrap();
        assert_eq!(policy.allowed_origins().len(), before + 1);
    }
    let before = policy.allowed_origins().len();
    policy = policy.allow_origin("tauri://localhost").unwrap();
    assert_eq!(policy.allowed_origins().len(), before);
    assert!(!policy.is_origin_allowed("http://localhost:3000.evil.example"));
    assert!(!policy.is_origin_allowed("https://localhost:3000"));
}

#[test]
fn malformed_origins_are_rejected_without_widening_the_policy() {
    for origin in [
        "*",
        "null",
        "",
        "http://",
        "http://a b",
        "http://user@host",
        "http://x/",
        "http://x/a",
        "http://x?token=x",
        "http://x#fragment",
        "http://x\\a",
        "localhost:3000",
        "http://localhost:0",
        "http://localhost:08080",
        "http://localhost:00080",
        "http://localhost:65536",
        "http://localhost:",
        "://x",
        "1http://x",
        "http://x\t",
        "http://x\n",
        "http://x\r",
        "http://x\0",
        "http://x\u{7f}",
        "http://*.example",
        "http://x:abc",
        "http://x:-1",
        "http://x:+1",
        "http://[::g]:5173",
        "http://[::1",
        "http://::1",
        "http://[]",
        "http://x_y",
        "http://örnek",
        "ht_tp://x",
        "http://:80",
    ] {
        assert_eq!(
            SecurityPolicy::default().allow_origin(origin),
            Err(SecurityError::InvalidOrigin),
            "{origin:?}"
        );
    }
}

#[tokio::test]
async fn custom_policy_updates_both_guard_and_cors() {
    let origin = "http://localhost:3000";
    let policy = SecurityPolicy::default().allow_origin(origin).unwrap();
    let custom = router(AppState::new(Arc::new(MemoryJobQueue::new())).with_security(policy));
    let response = send(
        &custom,
        with_origin(empty_request(Method::GET, "/v1/health"), origin),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_cors(&response, origin);
    assert_forbidden(
        send(
            &app(),
            with_origin(empty_request(Method::GET, "/v1/health"), origin),
        )
        .await,
    )
    .await;
}
