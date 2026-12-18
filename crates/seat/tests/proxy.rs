//! Sentetik isteklerle ağdan bağımsız koltuk vekili sözleşmesi.

use std::{
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes},
    http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Uri, Version, header},
};
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_seat::{Forwarder, Upstream, UpstreamError, UpstreamFuture};
use tokio::sync::mpsc;
use tower::ServiceExt;

const API_LIMIT: usize = 1024 * 1024;
const CHUNK_LIMIT: usize = 4 * 1024 * 1024;

struct Recorded {
    method: Method,
    uri: String,
    version: Version,
    headers: HeaderMap,
    body: Bytes,
    body_failed: bool,
    had_extension: bool,
}

#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    records: Arc<Mutex<Vec<Recorded>>>,
    next: Mutex<Option<Result<Response<Body>, UpstreamError>>>,
}

impl Fake {
    fn reply(&self, response: Response<Body>) {
        *self.next.lock().unwrap() = Some(Ok(response));
    }

    fn fail(&self, error: UpstreamError) {
        *self.next.lock().unwrap() = Some(Err(error));
    }
}

impl Upstream for Fake {
    fn send(&self, request: Request<Body>) -> UpstreamFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let records = self.records.clone();
        let response = self.next.lock().unwrap().take();
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let collected = body.collect().await;
            let body_failed = collected.is_err();
            let bytes = collected.map(|body| body.to_bytes()).unwrap_or_default();
            records.lock().unwrap().push(Recorded {
                method: parts.method,
                uri: parts.uri.to_string(),
                version: parts.version,
                headers: parts.headers,
                body: bytes,
                body_failed,
                had_extension: parts.extensions.get::<SyntheticExtension>().is_some(),
            });
            response.unwrap_or_else(|| Ok(Response::new(Body::from("sentetik yanıt"))))
        })
    }
}

#[derive(Clone)]
struct SyntheticExtension;

fn setup() -> (Arc<Fake>, Router) {
    let fake = Arc::new(Fake::default());
    let router = Forwarder::new(fake.clone()).routes();
    (fake, router)
}

fn request(method: Method, uri: &str, body: Body) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(body)
        .unwrap()
}

async fn error_info(response: Response<Body>, status: StatusCode) -> ErrorInfo {
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let info: ErrorInfo = serde_json::from_slice(&bytes).unwrap();
    assert!(info.stage.is_none());
    assert!(info.file_id.is_none());
    assert!(info.view.is_none());
    info
}

async fn rejected(router: Router, fake: &Fake, request: Request<Body>, status: StatusCode) {
    let calls = fake.calls.load(Ordering::SeqCst);
    let info = error_info(router.oneshot(request).await.unwrap(), status).await;
    let (code, message) = match status {
        StatusCode::NOT_FOUND => (ErrorCode::NotFound, "Yol bulunamadı."),
        StatusCode::METHOD_NOT_ALLOWED => (ErrorCode::InvalidInput, "Yöntem desteklenmiyor."),
        StatusCode::PAYLOAD_TOO_LARGE => (ErrorCode::InvalidInput, "İstek gövdesi çok büyük."),
        _ => (ErrorCode::InvalidInput, "İstek geçersiz."),
    };
    assert_eq!(info.code, code);
    assert_eq!(info.message, message);
    assert!(!info.retryable);
    assert_eq!(fake.calls.load(Ordering::SeqCst), calls);
}

#[tokio::test]
async fn rebuilds_request_with_only_allowed_headers() {
    let (fake, router) = setup();
    let mut req = request(
        Method::PATCH,
        "/v1/jobs/synthetic?q=a%20b&n=2",
        Body::from("abc"),
    );
    *req.version_mut() = Version::HTTP_2;
    req.extensions_mut().insert(SyntheticExtension);
    let allowed = [
        ("content-type", "application/octet-stream"),
        ("content-length", "3"),
        ("accept", "application/json"),
        ("last-event-id", "7"),
        ("x-nasoframe-session", "synthetic-session"),
        ("upload-offset", "0"),
    ];
    for (name, value) in allowed {
        req.headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    for name in [
        "authorization",
        "cookie",
        "origin",
        "host",
        "referer",
        "accept-encoding",
        "connection",
        "user-agent",
        "te",
        "trailer",
        "expect",
        "forwarded",
        "x-forwarded-for",
        "range",
        "if-match",
        "proxy-authorization",
        "x-unknown",
    ] {
        req.headers_mut()
            .insert(name, HeaderValue::from_static("synthetic"));
    }
    let response = router.oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let records = fake.records.lock().unwrap();
    let record = &records[0];
    assert_eq!(record.method, Method::PATCH);
    assert_eq!(record.uri, "/v1/jobs/synthetic?q=a%20b&n=2");
    assert_eq!(record.version, Version::HTTP_11);
    assert_eq!(record.body.as_ref(), b"abc");
    assert!(!record.body_failed);
    assert!(!record.had_extension);
    assert_eq!(record.headers.len(), allowed.len());
    for (name, value) in allowed {
        assert_eq!(record.headers[name], value);
    }
    assert!(!record.headers.contains_key(header::AUTHORIZATION));
    assert!(!record.headers.contains_key(header::HOST));
}

#[tokio::test]
async fn preserves_allowed_methods_paths_and_validation_boundaries() {
    let (fake, router) = setup();
    let path = format!("/v1/{}", "x".repeat(252));
    let uri = format!("{path}?{}", "q".repeat(2048));
    for (method, uri) in [
        (Method::GET, uri.as_str()),
        (Method::POST, "/link/v1/uploads"),
        (Method::PUT, "/v1/synthetic_~.-/x"),
        (Method::PATCH, "/link/v1/uploads/abc"),
        (Method::DELETE, "/v1/x"),
    ] {
        let mut req = request(method.clone(), uri, Body::empty());
        req.headers_mut().insert(
            "x-nasoframe-session",
            HeaderValue::from_str(&"s".repeat(1024)).unwrap(),
        );
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let records = fake.records.lock().unwrap();
        let record = records.last().unwrap();
        assert_eq!(record.method, method);
        assert_eq!(record.uri, uri);
        assert_eq!(record.headers["x-nasoframe-session"].as_bytes().len(), 1024);
    }
}

#[tokio::test]
async fn rejects_invalid_paths_without_upstream_calls() {
    let (fake, router) = setup();
    for path in [
        "/v1/../v1/x",
        "/v1/./x",
        "/v1//x",
        "/v1/x/",
        "/v1/%2e%2e/x",
        "/v1/x\\y",
        "/link/v1/uploads/",
        "/link/v1/uploads//x",
    ] {
        rejected(
            router.clone(),
            &fake,
            request(Method::GET, path, Body::empty()),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    for path in [
        "/etc/passwd",
        "/v1",
        "/link/v1/me",
        "/link/v1/uploads-other",
    ] {
        rejected(
            router.clone(),
            &fake,
            request(Method::GET, path, Body::empty()),
            StatusCode::NOT_FOUND,
        )
        .await;
    }
    let long_path = format!("/v1/{}", "x".repeat(253));
    rejected(
        router,
        &fake,
        request(Method::GET, &long_path, Body::empty()),
        StatusCode::BAD_REQUEST,
    )
    .await;
    // Kontrol karakterleri geçerli bir http::Uri oluşturulmadan önce reddedilir.
    for path in ["/v1/x\n", "/v1/x\r", "/v1/x\u{7f}"] {
        assert!(path.parse::<Uri>().is_err());
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn rejects_invalid_queries_and_absolute_uris() {
    let (fake, router) = setup();
    for uri in [
        "/v1/x?q=\\",
        "/v1/x?q=ş",
        "http://evil/v1/x",
        "http://evil/v1/x?q=1",
    ] {
        rejected(
            router.clone(),
            &fake,
            request(Method::GET, uri, Body::empty()),
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let long_query = format!("/v1/x?{}", "q".repeat(2049));
    rejected(
        router,
        &fake,
        request(Method::GET, &long_query, Body::empty()),
        StatusCode::BAD_REQUEST,
    )
    .await;
}

#[tokio::test]
async fn rejects_methods_and_ambiguous_headers() {
    let (fake, router) = setup();
    for method in [
        Method::HEAD,
        Method::OPTIONS,
        Method::TRACE,
        Method::CONNECT,
    ] {
        // Axum HEAD yanıtının gövdesini kaldırır; durum ve çağrı sayısı doğrulanır.
        let response = router
            .clone()
            .oneshot(request(method, "/v1/x", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }
    for (name, value) in [
        ("transfer-encoding", "chunked"),
        ("upgrade", "websocket"),
        ("content-length", "0"),
    ] {
        let mut req = request(Method::POST, "/v1/x", Body::empty());
        req.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        req.headers_mut()
            .append(name, HeaderValue::from_static(value));
        rejected(router.clone(), &fake, req, StatusCode::BAD_REQUEST).await;
    }
    let mut req = request(Method::GET, "/v1/x", Body::empty());
    req.headers_mut()
        .append("x-nasoframe-session", HeaderValue::from_static("one"));
    req.headers_mut()
        .append("x-nasoframe-session", HeaderValue::from_static("two"));
    rejected(router, &fake, req, StatusCode::BAD_REQUEST).await;
}

#[tokio::test]
async fn validates_every_allowed_header_value_and_duplicate() {
    let (fake, router) = setup();
    for name in [
        "content-type",
        "content-length",
        "accept",
        "last-event-id",
        "x-nasoframe-session",
        "upload-offset",
    ] {
        for values in [
            vec![HeaderValue::from_static("0"), HeaderValue::from_static("0")],
            vec![HeaderValue::from_bytes(&[0x80]).unwrap()],
            vec![HeaderValue::from_static("a\tb")],
            vec![HeaderValue::from_str(&"x".repeat(1025)).unwrap()],
        ] {
            let mut req = request(Method::GET, "/v1/x", Body::empty());
            for value in values {
                req.headers_mut().append(name, value);
            }
            rejected(router.clone(), &fake, req, StatusCode::BAD_REQUEST).await;
        }
    }
    for length in ["-1", "1,1", "invalid", "18446744073709551616"] {
        let mut req = request(Method::POST, "/v1/x", Body::empty());
        req.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(length).unwrap(),
        );
        rejected(router.clone(), &fake, req, StatusCode::BAD_REQUEST).await;
    }
}

#[tokio::test]
async fn enforces_declared_body_limits_and_upload_exception() {
    let (fake, router) = setup();
    for (method, path, length) in [
        (Method::POST, "/v1/jobs", API_LIMIT + 1),
        (Method::PATCH, "/link/v1/uploads/abc", CHUNK_LIMIT + 1),
        (Method::POST, "/link/v1/uploads/abc", API_LIMIT + 1),
        (Method::PATCH, "/link/v1/uploads", API_LIMIT + 1),
    ] {
        let mut req = request(method, path, Body::empty());
        req.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&length.to_string()).unwrap(),
        );
        rejected(router.clone(), &fake, req, StatusCode::PAYLOAD_TOO_LARGE).await;
    }
    for (method, path, length) in [
        (Method::POST, "/v1/jobs", API_LIMIT),
        (Method::PATCH, "/link/v1/uploads/abc", CHUNK_LIMIT),
    ] {
        let mut req = request(method, path, Body::from(vec![b'x'; length]));
        req.headers_mut().insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&length.to_string()).unwrap(),
        );
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
        let records = fake.records.lock().unwrap();
        let record = records.last().unwrap();
        assert_eq!(record.body.len(), length);
        assert!(!record.body_failed);
    }
}

// Kanal gövdesi kesin boyut bildirmez; sınır gerçekten okuma sırasında sınanır.
struct ChannelBody(mpsc::Receiver<Bytes>);

impl HttpBody for ChannelBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.0
            .poll_recv(cx)
            .map(|chunk| chunk.map(|chunk| Ok(Frame::data(chunk))))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}

#[tokio::test]
async fn streaming_request_over_limit_fails_while_upstream_reads() {
    for (method, path, limit) in [
        (Method::POST, "/v1/jobs", API_LIMIT),
        (Method::PATCH, "/link/v1/uploads/abc", CHUNK_LIMIT),
    ] {
        let (fake, router) = setup();
        let (sender, receiver) = mpsc::channel(2);
        sender.try_send(Bytes::from(vec![b'x'; limit])).unwrap();
        sender.try_send(Bytes::from_static(b"y")).unwrap();
        drop(sender);
        let req = request(method, path, Body::new(ChannelBody(receiver)));
        assert!(!req.headers().contains_key(header::CONTENT_LENGTH));
        let response = router.oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert!(fake.records.lock().unwrap()[0].body_failed);
    }
}

#[tokio::test]
async fn filters_response_headers_and_locations_without_following_redirects() {
    for location in ["https://evil/synthetic", "//evil/synthetic", "/v1/jobs/1"] {
        let (fake, router) = setup();
        let mut upstream = Response::new(Body::from("synthetic-glb"));
        *upstream.status_mut() = StatusCode::TEMPORARY_REDIRECT;
        let allowed = [
            ("content-type", "model/gltf-binary"),
            ("content-length", "13"),
            ("content-disposition", "attachment; filename=synthetic.glb"),
            ("retry-after", "2"),
            ("upload-offset", "42"),
            ("cache-control", "no-store"),
            ("etag", "\"synthetic\""),
        ];
        for (name, value) in allowed {
            upstream
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
        upstream
            .headers_mut()
            .insert(header::LOCATION, HeaderValue::from_static(location));
        for name in [
            "set-cookie",
            "www-authenticate",
            "connection",
            "keep-alive",
            "transfer-encoding",
            "upgrade",
            "server",
            "via",
            "alt-svc",
            "strict-transport-security",
            "x-unknown",
        ] {
            upstream
                .headers_mut()
                .insert(name, HeaderValue::from_static("synthetic"));
        }
        fake.reply(upstream);
        let response = router
            .oneshot(request(Method::GET, "/v1/x", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        let local = location == "/v1/jobs/1";
        assert_eq!(response.headers().len(), allowed.len() + usize::from(local));
        assert_eq!(response.headers().contains_key(header::LOCATION), local);
        if local {
            assert_eq!(response.headers()[header::LOCATION], location);
        }
        for (name, value) in allowed {
            assert_eq!(response.headers()[name], value);
        }
        assert_eq!(
            response
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .as_ref(),
            b"synthetic-glb"
        );
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn rejects_all_informational_responses() {
    for status in 100..200 {
        let (fake, router) = setup();
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::from_u16(status).unwrap();
        fake.reply(response);
        let response = router
            .oneshot(request(Method::GET, "/v1/x", Body::empty()))
            .await
            .unwrap();
        let info = error_info(response, StatusCode::BAD_GATEWAY).await;
        assert_eq!(info.code, ErrorCode::Internal);
        assert_eq!(info.message, "Ana bilgisayarın yanıtı geçersiz.");
        assert!(!info.retryable);
    }
}

#[tokio::test]
async fn maps_every_upstream_error_to_safe_error_info() {
    for (error, status, code, retryable, message) in [
        (
            UpstreamError::Unreachable,
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Internal,
            true,
            "Ana bilgisayara ulaşılamıyor.",
        ),
        (
            UpstreamError::Timeout,
            StatusCode::GATEWAY_TIMEOUT,
            ErrorCode::Timeout,
            true,
            "Ana bilgisayar zamanında yanıt vermedi.",
        ),
        (
            UpstreamError::Pending,
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            false,
            "Koltuk yönetici onayı bekliyor.",
        ),
        (
            UpstreamError::Revoked,
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            false,
            "Koltuk yetkisi kaldırıldı; yeniden eşleştirin.",
        ),
        (
            UpstreamError::IdentityChanged,
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            false,
            "Ana bilgisayarın kimliği değişti; yeniden eşleştirin.",
        ),
        (
            UpstreamError::VersionMismatch,
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Internal,
            false,
            "Ana bilgisayarla uygulama sürümü uyumsuz.",
        ),
        (
            UpstreamError::Protocol,
            StatusCode::BAD_GATEWAY,
            ErrorCode::Internal,
            false,
            "Ana bilgisayarın yanıtı geçersiz.",
        ),
    ] {
        let (fake, router) = setup();
        fake.fail(error);
        let response = router
            .oneshot(request(Method::GET, "/v1/synthetic-secret", Body::empty()))
            .await
            .unwrap();
        let info = error_info(response, status).await;
        assert_eq!(info.code, code);
        assert_eq!(info.retryable, retryable);
        assert_eq!(info.message, message);
        assert!(!info.message.contains("synthetic-secret"));
    }
}

async fn busy(response: Response<Body>) {
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    let info = error_info(response, StatusCode::TOO_MANY_REQUESTS).await;
    assert_eq!(info.code, ErrorCode::InvalidInput);
    assert!(info.retryable);
    assert_eq!(
        info.message,
        "Çok fazla eşzamanlı istek; kısa süre sonra yeniden deneyin."
    );
}

#[tokio::test]
async fn request_budget_is_held_until_response_drop() {
    let (fake, router) = setup();
    let mut open = Vec::new();
    for _ in 0..12 {
        let response = router
            .clone()
            .oneshot(request(Method::GET, "/v1/x", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        open.push(response);
    }
    busy(
        router
            .clone()
            .oneshot(request(Method::GET, "/v1/x", Body::empty()))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(fake.calls.load(Ordering::SeqCst), 12);
    drop(open.pop());
    let response = router
        .oneshot(request(Method::GET, "/v1/x", Body::empty()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 13);
}

#[tokio::test]
async fn stream_budget_preserves_nonstream_capacity_and_recovers() {
    let (fake, router) = setup();
    let mut streams = Vec::new();
    for _ in 0..4 {
        streams.push(
            router
                .clone()
                .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
                .await
                .unwrap(),
        );
    }
    busy(
        router
            .clone()
            .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(fake.calls.load(Ordering::SeqCst), 4);
    // Başarısız akış denemeleri toplam bütçede izin sızdırmamalı.
    let mut regular = Vec::new();
    for _ in 0..8 {
        let response = router
            .clone()
            .oneshot(request(Method::POST, "/v1/jobs/x/events", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        regular.push(response);
    }
    busy(
        router
            .clone()
            .oneshot(request(Method::GET, "/v1/x", Body::empty()))
            .await
            .unwrap(),
    )
    .await;
    drop(streams.pop());
    let response = router
        .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn completed_body_releases_permit_without_being_dropped() {
    let (_fake, router) = setup();
    let mut open = Vec::new();
    for _ in 0..11 {
        open.push(
            router
                .clone()
                .oneshot(request(Method::GET, "/v1/x", Body::empty()))
                .await
                .unwrap(),
        );
    }
    let mut body = router
        .clone()
        .oneshot(request(Method::GET, "/v1/x", Body::empty()))
        .await
        .unwrap()
        .into_body();
    while let Some(frame) = body.frame().await {
        frame.unwrap();
    }
    let response = router
        .oneshot(request(Method::GET, "/v1/x", Body::empty()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // Tamamlanan gövde hâlâ canlıdır.
    assert!(body.is_end_stream());
}

#[tokio::test]
async fn upstream_failures_and_protocol_errors_release_permits() {
    let (fake, router) = setup();
    for _ in 0..16 {
        fake.fail(UpstreamError::Timeout);
        let response = router
            .clone()
            .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        fake.reply(Response::builder().status(101).body(Body::empty()).unwrap());
        let response = router
            .clone()
            .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    }
    assert_eq!(
        router
            .oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty()))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn response_first_chunk_arrives_before_second_is_sent() {
    let (fake, router) = setup();
    let (sender, receiver) = mpsc::channel(2);
    fake.reply(
        Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::new(ChannelBody(receiver)))
            .unwrap(),
    );
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        router.oneshot(request(Method::GET, "/v1/jobs/x/events", Body::empty())),
    )
    .await
    .unwrap()
    .unwrap();
    let mut body = response.into_body();
    sender
        .send(Bytes::from_static(b"data: first\n\n"))
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(1), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert_eq!(first.as_ref(), b"data: first\n\n");
    sender
        .send(Bytes::from_static(b"data: second\n\n"))
        .await
        .unwrap();
    drop(sender);
    let second = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(second.as_ref(), b"data: second\n\n");
    assert!(body.frame().await.is_none());
}
