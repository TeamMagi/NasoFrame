//! Eşleştirme sayfasının yönlendirme ve içerik güvenliği sözleşmesi.

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use data_encoding::BASE64;
use naso_seat::page_router;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

async fn request(method: Method, path: &str) -> Response {
    page_router()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

fn between<'a>(body: &'a str, opening: &str, closing: &str) -> &'a str {
    body.split_once(opening)
        .unwrap()
        .1
        .split_once(closing)
        .unwrap()
        .0
}

#[tokio::test]
async fn serves_html_with_security_headers() {
    let response = request(Method::GET, "/seat/pairing").await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
}

#[tokio::test]
async fn csp_hashes_match_exact_inline_bytes() {
    let response = request(Method::GET, "/seat/pairing").await;
    let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .to_owned();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let body = std::str::from_utf8(&body).unwrap();
    let script = between(body, "<script>", "</script>");
    let style = between(body, "<style>", "</style>");
    let script_hash = BASE64.encode(&Sha256::digest(script.as_bytes()));
    let style_hash = BASE64.encode(&Sha256::digest(style.as_bytes()));
    assert_eq!(
        csp,
        format!(
            "default-src 'none'; script-src 'sha256-{script_hash}'; style-src 'sha256-{style_hash}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        )
    );
    assert_eq!(script, include_str!("../assets/pairing.js"));
    assert_eq!(style, include_str!("../assets/pairing.css"));
    assert!(body.starts_with("<!doctype html><html lang=\"tr\">"));
}

#[tokio::test]
async fn contains_no_external_resources_or_unsafe_script_sinks() {
    let response = request(Method::GET, "/seat/pairing").await;
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let body = std::str::from_utf8(&body).unwrap();
    let lowercase = body.to_ascii_lowercase();
    for forbidden in [
        "<script src",
        "<link",
        "<img",
        "http://",
        "https://",
        "style=\"",
        "style='",
    ] {
        assert!(!lowercase.contains(forbidden), "{forbidden}");
    }
    // Etiketlerdeki tüm on* özniteliklerini, yalnız iki örneği değil, reddeder.
    for tag in body.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap();
        for attribute in tag.split_ascii_whitespace().skip(1) {
            let attribute = attribute.to_ascii_lowercase();
            assert!(
                !(attribute.starts_with("on") && attribute.contains('=')),
                "{attribute}"
            );
        }
    }
    let script = between(body, "<script>", "</script>");
    for forbidden in ["innerHTML", "eval(", "document.write", "console."] {
        assert!(!script.contains(forbidden), "{forbidden}");
    }
}

#[tokio::test]
async fn rejects_post_and_other_methods() {
    for method in [
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::PATCH,
        Method::OPTIONS,
        Method::HEAD,
    ] {
        assert_eq!(
            request(method, "/seat/pairing").await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }
}

#[tokio::test]
async fn unknown_path_returns_not_found() {
    assert_eq!(
        request(Method::GET, "/seat/baska").await.status(),
        StatusCode::NOT_FOUND
    );
}
