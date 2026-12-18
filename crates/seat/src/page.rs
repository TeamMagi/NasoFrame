//! Dış kaynak yüklemeyen, CSP özetleriyle korunan koltuk eşleştirme sayfası.

use std::sync::OnceLock;

use axum::{
    Router,
    body::Bytes,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use data_encoding::BASE64;
use sha2::{Digest, Sha256};

const STYLE: &str = include_str!("../assets/pairing.css");
const SCRIPT: &str = include_str!("../assets/pairing.js");
const BODY: &str = include_str!("../assets/pairing.body.html");

struct Page {
    body: Bytes,
    csp: HeaderValue,
}

impl Page {
    fn new() -> Self {
        let style_hash = BASE64.encode(&Sha256::digest(STYLE.as_bytes()));
        let script_hash = BASE64.encode(&Sha256::digest(SCRIPT.as_bytes()));
        let csp = format!(
            "default-src 'none'; script-src 'sha256-{script_hash}'; style-src 'sha256-{style_hash}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        );
        Self {
            body: Bytes::from(format!(
                "<!doctype html><html lang=\"tr\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>NasoFrame — Koltuk eşleştirme</title><style>{STYLE}</style></head><body>{BODY}<script>{SCRIPT}</script></body></html>"
            )),
            csp: HeaderValue::from_str(&csp).expect("CSP yalnız sabit ASCII ve base64 içerir"),
        }
    }

    fn response(&self) -> Response {
        (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/html; charset=utf-8"),
                ),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                (
                    header::REFERRER_POLICY,
                    HeaderValue::from_static("no-referrer"),
                ),
                (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
                (header::CONTENT_SECURITY_POLICY, self.csp.clone()),
            ],
            self.body.clone(),
        )
            .into_response()
    }
}

/// `GET /seat/pairing` için tek rotalı, durumsuz yönlendirici (`Router<()>`).
pub fn page_router() -> Router {
    static PAGE: OnceLock<Page> = OnceLock::new();
    let page = PAGE.get_or_init(Page::new);
    Router::new().route(
        "/seat/pairing",
        // Axum GET için HEAD'i de açar; bu sayfa yalnız GET destekler.
        get(move || async move { page.response() })
            .head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
    )
}
