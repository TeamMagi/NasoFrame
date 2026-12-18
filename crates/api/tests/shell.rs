//! Kabuk yardımcılarının sentetik yönlendirici ve gerçek loopback bağlantısıyla testleri.

use std::{io::ErrorKind, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
    response::Response,
    routing::get,
};
use naso_api::{SecurityPolicy, SessionToken, guard_local, protect_local, serve_router};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};
use tower::ServiceExt;

const TOKEN: &str = "sentetik-kabuk-belirteci-0123456789abcdef";
const ORIGIN: &str = "http://localhost:5173";
const WAIT: Duration = Duration::from_secs(5);

fn ping() -> Router {
    Router::new().route("/ping", get(|| async { "pong" }))
}

fn protected() -> Router {
    protect_local(
        ping(),
        SecurityPolicy::local_default(),
        SessionToken::new(TOKEN).unwrap(),
    )
}

fn request(method: Method, headers: &[(&str, &str)]) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri("/ping")
        .header("host", "127.0.0.1:48080")
        .body(Body::empty())
        .unwrap();
    for &(name, value) in headers {
        request.headers_mut().insert(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            value.parse().unwrap(),
        );
    }
    request
}

fn assert_common_headers(response: &Response) {
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
}

fn assert_header_contains(response: &Response, name: &str, expected: &str) {
    assert!(
        response.headers().get_all(name).iter().any(|value| {
            value
                .to_str()
                .unwrap()
                .split(',')
                .any(|item| item.trim().eq_ignore_ascii_case(expected))
        }),
        "{name} başlığı {expected} içermeli"
    );
}

#[tokio::test]
async fn protect_local_requires_valid_bearer_token() {
    let app = protected();
    for authorization in [None, Some("Bearer yanlis-belirtec-0123456789abcdef")] {
        let headers: Vec<_> = authorization
            .map(|value| ("authorization", value))
            .into_iter()
            .collect();
        let response = app
            .clone()
            .oneshot(request(Method::GET, &headers))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        assert_common_headers(&response);
    }

    let authorization = format!("Bearer {TOKEN}");
    let response = app
        .oneshot(request(Method::GET, &[("authorization", &authorization)]))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_common_headers(&response);
    assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), "pong");
}

#[tokio::test]
async fn protect_local_rejects_untrusted_host_and_origin() {
    let app = protected();
    let authorization = format!("Bearer {TOKEN}");
    for rejected in [("host", "evil.example"), ("origin", "http://evil.example")] {
        // Belirteçsiz ret de dıştaki Host/Origin denetiminden 403 dönmeli.
        for authenticated in [false, true] {
            let mut headers = vec![rejected];
            if authenticated {
                headers.push(("authorization", authorization.as_str()));
            }
            let response = app
                .clone()
                .oneshot(request(Method::GET, &headers))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_common_headers(&response);
        }
    }
}

#[tokio::test]
async fn protect_local_allows_origin_and_exposes_upload_offset() {
    let authorization = format!("Bearer {TOKEN}");
    let response = protected()
        .oneshot(request(
            Method::GET,
            &[("origin", ORIGIN), ("authorization", &authorization)],
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["access-control-allow-origin"], ORIGIN);
    assert_header_contains(&response, "access-control-expose-headers", "upload-offset");
    assert_common_headers(&response);
}

#[tokio::test]
async fn protect_local_allows_upload_preflight_without_token() {
    let response = protected()
        .oneshot(request(
            Method::OPTIONS,
            &[
                ("origin", ORIGIN),
                ("access-control-request-method", "PATCH"),
                (
                    "access-control-request-headers",
                    "authorization,x-nasoframe-session,upload-offset,content-type",
                ),
            ],
        ))
        .await
        .unwrap();
    assert!(response.status().is_success());
    assert_eq!(response.headers()["access-control-allow-origin"], ORIGIN);
    for name in [
        "authorization",
        "x-nasoframe-session",
        "upload-offset",
        "content-type",
    ] {
        assert_header_contains(&response, "access-control-allow-headers", name);
    }
    assert_header_contains(&response, "access-control-allow-methods", "PATCH");
    assert_common_headers(&response);
}

#[tokio::test]
async fn guard_local_serves_without_token_or_cors() {
    let app = guard_local(ping(), SecurityPolicy::local_default());
    for headers in [vec![], vec![("origin", ORIGIN)]] {
        let response = app
            .clone()
            .oneshot(request(Method::GET, &headers))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_common_headers(&response);
        assert!(
            response
                .headers()
                .keys()
                .all(|name| !name.as_str().starts_with("access-control-"))
        );
        assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), "pong");
    }
}

#[tokio::test]
async fn guard_local_rejects_untrusted_host_and_origin() {
    let app = guard_local(ping(), SecurityPolicy::local_default());
    for rejected in [("host", "evil.example"), ("origin", "http://evil.example")] {
        let response = app
            .clone()
            .oneshot(request(Method::GET, &[rejected]))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_common_headers(&response);
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-origin")
        );
    }
}

#[tokio::test]
async fn serve_router_rejects_non_loopback_listener() {
    timeout(WAIT, async {
        let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let error = serve_router(listener, ping(), std::future::pending::<()>())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    })
    .await
    .expect("Loopback dışı dinleyici hemen reddedilmeli");
}

#[tokio::test]
async fn serve_router_serves_tcp_and_stops_on_shutdown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (shutdown, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(serve_router(
        listener,
        guard_local(ping(), SecurityPolicy::local_default()),
        async move {
            let _ = stopped.await;
        },
    ));

    let response = timeout(WAIT, async {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!("GET /ping HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    })
    .await;
    shutdown.send(()).unwrap();
    timeout(WAIT, server)
        .await
        .expect("Sunucu kapanış bildiriminden sonra bitmeli")
        .unwrap()
        .unwrap();

    let response = response.expect("HTTP yanıtı zaman aşımına uğradı");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(response.ends_with("\r\n\r\npong"));
}
