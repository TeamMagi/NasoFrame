//! Cihaza bağlı oturumlar, yükleme kapısı ve iptal; bütün veriler sentetiktir.

mod common;

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, HeaderValue, Request},
};
use common::*;
use naso_api::{AppState, SEAT_PROTOCOL, SESSION_HEADER, router};
use naso_link::{LinkConfig, LinkService, SeatDevice, SessionVerdict};
use naso_queue::MemoryJobQueue;
use naso_store::{DeviceKind, DevicePlatform, DeviceState, FileStore, LinkDevice, LinkStore};
use serde_json::{Value, json};
use tower::ServiceExt;

const PASSWORD: &str = "sentetik-yonetici-parolasi";

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    device: Option<&str>,
    session: Option<&str>,
    body: Value,
) -> RawResponse {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:48080")
        .header("content-type", "application/json");
    if let Some(session) = session {
        builder = builder.header(SESSION_HEADER, session);
    }
    let body = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).unwrap()
    };
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(device) = device {
        request.extensions_mut().insert(SeatDevice::new(device));
    }
    let response = tokio::time::timeout(ACCOUNT_WAIT, app.clone().oneshot(request))
        .await
        .expect("İstek zamanında tamamlanmalı.")
        .unwrap();
    raw(response).await
}

async fn login(app: &Router, device: Option<&str>) -> String {
    let response = send(
        app,
        "POST",
        "/v1/auth/login",
        device,
        None,
        json!({"username":"admin", "password":PASSWORD}),
    )
    .await;
    assert_eq!(response.status, 200);
    response.json()["session"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn sessions_are_bound_to_the_login_device_and_status_hides_mismatches() {
    let (_directory, mut auth) = auth_service();
    auth.setup("admin", "Sentetik Yönetici", PASSWORD).unwrap();
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())).with_auth(auth));
    let seat = login(&app, Some("seat-a")).await;
    for (device, expected) in [(Some("seat-a"), 200), (Some("seat-b"), 401), (None, 401)] {
        let response = send(&app, "GET", "/v1/auth/me", device, Some(&seat), Value::Null).await;
        assert_eq!(response.status, expected);
        assert_response(&openapi(), "getCurrentUser", &response);
    }
    let local = login(&app, None).await;
    assert_eq!(
        send(
            &app,
            "GET",
            "/v1/auth/me",
            Some("seat-a"),
            Some(&local),
            Value::Null
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send(&app, "GET", "/v1/auth/me", None, Some(&local), Value::Null)
            .await
            .status,
        200
    );
    for (device, present) in [("seat-a", true), ("seat-b", false)] {
        let response = send(
            &app,
            "GET",
            "/v1/auth/status",
            Some(device),
            Some(&seat),
            Value::Null,
        )
        .await;
        assert_eq!(response.status, 200);
        assert_eq!(!response.json()["user"].is_null(), present);
        assert_response(&openapi(), "getAuthStatus", &response);
    }
}

#[tokio::test]
async fn upload_gate_rejects_missing_mismatched_and_malformed_sessions() {
    let (_directory, mut auth) = auth_service();
    auth.setup("admin", "Sentetik Yönetici", PASSWORD).unwrap();
    let state = AppState::new(Arc::new(MemoryJobQueue::new())).with_auth(auth);
    let gate = state.seat_session_gate().unwrap();
    let app = router(state);
    let token = login(&app, Some("seat-a")).await;
    let mut headers = HeaderMap::new();
    assert_eq!(
        gate.permit("seat-a", &headers).await,
        SessionVerdict::NoSession
    );
    headers.insert(SESSION_HEADER, HeaderValue::from_str(&token).unwrap());
    assert_eq!(
        gate.permit("seat-a", &headers).await,
        SessionVerdict::Allowed
    );
    assert_eq!(
        gate.permit("seat-b", &headers).await,
        SessionVerdict::NoSession
    );
    headers.append(SESSION_HEADER, HeaderValue::from_static("ikinci"));
    assert_eq!(
        gate.permit("seat-a", &headers).await,
        SessionVerdict::NoSession
    );
    headers.insert(SESSION_HEADER, HeaderValue::from_static("bilinmeyen"));
    assert_eq!(
        gate.permit("seat-a", &headers).await,
        SessionVerdict::NoSession
    );
    headers.insert(SESSION_HEADER, HeaderValue::from_bytes(&[0xff]).unwrap());
    assert_eq!(
        gate.permit("seat-a", &headers).await,
        SessionVerdict::NoSession
    );
    assert!(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .seat_session_gate()
            .is_none()
    );
}

#[tokio::test]
async fn revoking_a_device_drops_its_sessions() {
    const DEVICE: &str = "33333333333333333333333333333333";
    let directory = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(directory.path(), &[41; 32]).unwrap();
    // Hizmet gerçek saatle açılır; boşta süresi dolmuş sayılmaması için kayıt şimdiki zamanla yazılır.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    store
        .insert_device(&LinkDevice {
            id: DEVICE.into(),
            name: "Sentetik koltuk".into(),
            platform: DevicePlatform::Windows,
            kind: DeviceKind::Seat,
            token_hash: [88; 32],
            state: DeviceState::Active,
            created_at: now,
            last_seen_at: now,
        })
        .unwrap();
    let files = Arc::new(FileStore::open_with_key(directory.path(), &[41; 32]).unwrap());
    let link = Arc::new(
        LinkService::open(
            store,
            files,
            LinkConfig {
                bind_addr: ([127, 0, 0, 1], 0).into(),
                mdns: false,
                ..Default::default()
            },
        )
        .await
        .unwrap(),
    );
    let (_users_directory, mut auth) = auth_service();
    auth.setup("admin", "Sentetik Yönetici", PASSWORD).unwrap();
    let state = AppState::new(Arc::new(MemoryJobQueue::new()))
        .with_auth(auth)
        .with_link(link.clone());
    let gate = state.seat_session_gate().unwrap();
    let app = router(state);
    let local = login(&app, None).await;
    let seat = login(&app, Some(DEVICE)).await;
    assert_eq!(
        send(
            &app,
            "GET",
            "/v1/auth/me",
            Some(DEVICE),
            Some(&seat),
            Value::Null
        )
        .await
        .status,
        200
    );
    let response = send(
        &app,
        "DELETE",
        &format!("/v1/link/devices/{DEVICE}"),
        None,
        Some(&local),
        Value::Null,
    )
    .await;
    assert_eq!(response.status, 204);
    assert_response(&openapi(), "revokeLinkDevice", &response);
    assert_eq!(
        send(
            &app,
            "GET",
            "/v1/auth/me",
            Some(DEVICE),
            Some(&seat),
            Value::Null
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send(&app, "GET", "/v1/auth/me", None, Some(&local), Value::Null)
            .await
            .status,
        200
    );
    let mut headers = HeaderMap::new();
    headers.insert(SESSION_HEADER, HeaderValue::from_str(&seat).unwrap());
    assert_eq!(
        gate.permit(DEVICE, &headers).await,
        SessionVerdict::NoSession
    );
    link.shutdown().await;
}

#[tokio::test]
async fn health_advertises_seat_protocol_one() {
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    let response = send(&app, "GET", "/v1/health", None, None, Value::Null).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["seat_protocol"], 1);
    assert_eq!(SEAT_PROTOCOL, 1);
    assert_response(&openapi(), "getHealth", &response);
}
