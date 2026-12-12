//! Oturum kimliği, katman sırası ve yan etkisiz ret davranışının sentetik testleri.

mod common;

use std::sync::Arc;

use axum::{Router, body::Body, http::Request, response::Response};
use common::{WAIT, job_request};
use http_body_util::BodyExt;
use naso_api::{AppState, SessionToken, router};
use naso_contracts::JobState;
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue};
use serde_json::json;
use tokio::time::timeout;
use tower::ServiceExt;

const TOKEN: &str = "sentetik-belirtec-0123456789abcdef";
const ORIGIN: &str = "http://localhost:5173";

fn app(queue: &Arc<MemoryJobQueue>) -> Router {
    router(AppState::new(queue.clone()).with_token(SessionToken::new(TOKEN).unwrap()))
}

fn request(method: &str, path: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:48080")
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Body::from(serde_json::to_vec(&job_request()).unwrap()))
        .unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> Response {
    timeout(WAIT, app.clone().oneshot(request))
        .await
        .expect("İstek zamanında yanıtlanmalı.")
        .unwrap()
}

async fn assert_unauthorized(response: Response) {
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["www-authenticate"], "Bearer");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["content-type"], "application/json");
    let bytes = timeout(WAIT, response.into_body().collect())
        .await
        .unwrap()
        .unwrap()
        .to_bytes();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value,
        json!({
            "code": "invalid_input",
            "message": "Oturum belirteci eksik ya da geçersiz.",
            "stage": null, "file_id": null, "view": null, "retryable": false
        })
    );
}

#[tokio::test]
async fn invalid_credentials_have_the_same_safe_response() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    assert_unauthorized(send(&app, request("GET", "/v1/health", &[])).await).await;
    for value in [
        format!("Bearer {}", "x".repeat(TOKEN.len())),
        format!("Bearer {}", &TOKEN[..TOKEN.len() - 1]),
        format!("Bearer {TOKEN}x"),
        format!("Basic {TOKEN}"),
        format!("Bearer  {TOKEN}"),
        format!("Bearer\t{TOKEN}"),
        format!("Bearer {TOKEN}, Bearer {TOKEN}"),
        "Bearer".into(),
    ] {
        let response = send(
            &app,
            request("GET", "/v1/health", &[("authorization", &value)]),
        )
        .await;
        assert_unauthorized(response).await;
    }
    let value = format!("Bearer {TOKEN}");
    let duplicate = request(
        "GET",
        "/v1/health",
        &[("authorization", &value), ("authorization", &value)],
    );
    assert_unauthorized(send(&app, duplicate).await).await;
}

#[tokio::test]
async fn valid_credentials_allow_health_and_submission() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    for scheme in ["Bearer", "bearer", "bEaReR"] {
        let value = format!("{scheme} {TOKEN}");
        let response = send(
            &app,
            request("GET", "/v1/health", &[("authorization", &value)]),
        )
        .await;
        assert_eq!(response.status(), 200);
    }
    let value = format!("Bearer {TOKEN}");
    let response = send(
        &app,
        request("POST", "/v1/jobs", &[("authorization", &value)]),
    )
    .await;
    assert_eq!(response.status(), 202);
    assert!(queue.try_claim().is_some());
}

#[tokio::test]
async fn missing_credentials_never_submit_or_cancel_work() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    assert_unauthorized(send(&app, request("POST", "/v1/jobs", &[])).await).await;
    assert!(queue.try_claim().is_none());
    let id = queue.submit(job_request()).unwrap().job_id;
    let before = queue.status(&id).unwrap();
    let path = format!("/v1/jobs/{}/cancel", id.0);
    assert_unauthorized(send(&app, request("POST", &path, &[])).await).await;
    assert_eq!(queue.status(&id).unwrap(), before);
    assert_eq!(before.state, JobState::Queued);
}

#[tokio::test]
async fn authentication_wraps_all_routes_and_fallbacks() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    for (method, path) in [
        ("GET", "/v1/jobs/yok"),
        ("GET", "/v1/jobs/yok/events"),
        ("GET", "/v1/jobs/yok/glb"),
        ("GET", "/v1/jobs/yok/validation"),
        ("GET", "/bilinmeyen"),
        ("DELETE", "/v1/jobs"),
        ("HEAD", "/v1/health"),
    ] {
        let response = send(&app, request(method, path, &[])).await;
        if method == "HEAD" {
            // HTTP HEAD gövdesi axum tarafından kaldırılır.
            assert_eq!(response.status(), 401);
            assert_eq!(response.headers()["www-authenticate"], "Bearer");
        } else {
            assert_unauthorized(response).await;
        }
    }
}

#[tokio::test]
async fn cors_and_source_guard_wrap_authentication() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let response = send(&app, request("GET", "/v1/health", &[("origin", ORIGIN)])).await;
    assert_eq!(response.headers()["access-control-allow-origin"], ORIGIN);
    assert_unauthorized(response).await;
    let value = format!("Bearer {TOKEN}");
    let response = send(
        &app,
        request(
            "GET",
            "/v1/health",
            &[("origin", "http://evil.example"), ("authorization", &value)],
        ),
    )
    .await;
    assert_eq!(response.status(), 403);
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
    let mut hostile = request("GET", "/v1/health", &[("authorization", &value)]);
    hostile
        .headers_mut()
        .insert("host", "evil.example".parse().unwrap());
    assert_eq!(send(&app, hostile).await.status(), 403);
    for path in ["/v1/jobs", "/bilinmeyen"] {
        let response = send(
            &app,
            request(
                "OPTIONS",
                path,
                &[
                    ("origin", ORIGIN),
                    ("access-control-request-method", "POST"),
                    (
                        "access-control-request-headers",
                        "authorization,content-type",
                    ),
                ],
            ),
        )
        .await;
        assert!(response.status().is_success());
        assert_eq!(response.headers()["access-control-allow-origin"], ORIGIN);
        assert!(
            response.headers()["access-control-allow-headers"]
                .to_str()
                .unwrap()
                .split(',')
                .any(|part| part.trim() == "authorization")
        );
    }
}

#[test]
fn token_validation_and_debug_never_disclose_the_value() {
    for (length, valid) in [(31, false), (32, true), (256, true), (257, false)] {
        assert_eq!(SessionToken::new(&"a".repeat(length)).is_ok(), valid);
    }
    for suffix in [" ", "\"", "=a", "é", ":", "\n"] {
        let value = format!("{TOKEN}{suffix}");
        let error = SessionToken::new(&value).unwrap_err();
        assert!(!error.to_string().contains(&value));
        assert!(!format!("{error:?}").contains(&value));
    }
    for suffix in ["=", "==", "AZaz09-._~+/"] {
        assert!(SessionToken::new(&format!("{TOKEN}{suffix}")).is_ok());
    }
    let token = SessionToken::new(TOKEN).unwrap();
    assert_eq!(format!("{token:?}"), "SessionToken(..)");
    assert!(!format!("{:?}", token.clone()).contains(TOKEN));
}

#[tokio::test]
async fn unconfigured_authentication_ignores_authorization() {
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    let response = send(
        &app,
        request(
            "GET",
            "/v1/health",
            &[
                ("authorization", "Basic gecersiz"),
                ("authorization", "Bearer yanlis"),
            ],
        ),
    )
    .await;
    assert_eq!(response.status(), 200);
}
