//! Ayrı test sürecinde erişim ve ret günlüklerinin sentetik sırları sızdırmadığını doğrular.

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use naso_api::{AppState, SessionToken, router};
use naso_contracts::{JOB_SCHEMA_VERSION, JobRequest, MediaInput, MediaKind, QualityMode};
use naso_queue::MemoryJobQueue;
use tokio::time::timeout;
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;

const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
struct MemoryWriter(Arc<Mutex<Vec<u8>>>);

impl Write for MemoryWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for MemoryWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn access_and_rejection_logs_never_include_request_secrets() {
    let writer = MemoryWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .without_time()
        .with_writer(writer.clone())
        .finish();
    // Varsayılan Tokio testi tek iş parçacığındadır; abone await boyunca aynı kalır.
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let app = router(AppState::new(Arc::new(MemoryJobQueue::new())));
    let job = JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: "gizli-dosya-adi".into(),
            kind: MediaKind::Photo,
            view: None,
        }],
    };
    let create = Request::builder()
        .method(Method::POST)
        .uri("/v1/jobs?token=gizli-anahtar")
        .header("host", "127.0.0.1:48080")
        .header("content-type", "application/json")
        .header("authorization", "Bearer gizli-anahtar")
        .header("cookie", "oturum=gizli-cerez")
        .body(Body::from(serde_json::to_vec(&job).unwrap()))
        .unwrap();
    let health = Request::builder()
        .uri("/v1/health")
        .header("host", "127.0.0.1:48080")
        .body(Body::empty())
        .unwrap();
    let forbidden = Request::builder()
        .uri("/v1/health")
        .header("host", "127.0.0.1:48080")
        .header("origin", "http://evil.example")
        .body(Body::empty())
        .unwrap();
    for (request, status) in [
        (create, StatusCode::ACCEPTED),
        (health, StatusCode::OK),
        (forbidden, StatusCode::FORBIDDEN),
    ] {
        let response = timeout(WAIT, app.clone().oneshot(request))
            .await
            .expect("Günlük üreten istek zamanında tamamlanmalı.")
            .expect("Yönlendirici isteği işlemeli.");
        assert_eq!(response.status(), status);
    }

    let correct = "sentetik-dogru-belirtec-0123456789abcdef";
    let incorrect = "sentetik-yanlis-belirtec-0123456789abcdef";
    let protected = router(
        AppState::new(Arc::new(MemoryJobQueue::new()))
            .with_token(SessionToken::new(correct).unwrap()),
    );
    let request = Request::builder()
        .uri("/v1/health")
        .header("host", "127.0.0.1:48080")
        .header("authorization", format!("Bearer {incorrect}"))
        .body(Body::empty())
        .unwrap();
    let response = timeout(WAIT, protected.oneshot(request))
        .await
        .expect("Kimlik denetimi zamanında yanıtlamalı.")
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let logs = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
    for expected in [
        "/v1/jobs",
        "/v1/health",
        "202",
        "403",
        "401",
        "kimlik",
        "istek tamamlandı",
        "istek reddedildi",
    ] {
        assert!(logs.contains(expected), "Günlük alanı eksik: {expected}");
    }
    assert_eq!(logs.matches("istek tamamlandı").count(), 4);
    assert_eq!(logs.matches("istek reddedildi").count(), 2);
    for secret in [
        "gizli-anahtar",
        "gizli-dosya-adi",
        "gizli-cerez",
        "Bearer",
        "authorization",
        "cookie",
        "token",
        "evil.example",
        correct,
        incorrect,
    ] {
        assert!(
            !logs.contains(secret),
            "Günlük hassas alanı sızdırdı: {secret}"
        );
    }
}
