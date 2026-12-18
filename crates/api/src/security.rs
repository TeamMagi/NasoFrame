//! Yerel API için Host ve Origin doğrulaması, CORS ve güvenli erişim günlüğü.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use naso_contracts::ErrorCode;
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer, ExposeHeaders, MaxAge};

use crate::{access::SESSION_HEADER, error::ApiError};

/// Varsayılan izinli tarayıcı kaynakları; tam eşleşme, küçük harf.
pub const DEFAULT_ALLOWED_ORIGINS: [&str; 7] = [
    "http://localhost:5173",
    "http://127.0.0.1:5173",
    "http://localhost:4173",
    "http://127.0.0.1:4173",
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

/// Kaynak doğrulama hatası.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecurityError {
    /// Metin `şema://sunucu[:port]` biçiminde değil.
    #[error("Geçersiz kaynak: `şema://sunucu[:port]` biçiminde olmalı.")]
    InvalidOrigin,
}

/// Yerel API'nin tarayıcı kaynaklı erişim ilkesi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityPolicy {
    allowed_origins: Vec<String>,
}

impl SecurityPolicy {
    /// Varsayılan kaynak listesiyle ilke kurar.
    pub fn local_default() -> Self {
        Self {
            allowed_origins: DEFAULT_ALLOWED_ORIGINS
                .into_iter()
                .map(String::from)
                .collect(),
        }
    }

    /// Geçerli kaynağı küçük harfle ekler; yinelenen kaynak listeyi değiştirmez.
    /// İsteğe bağlı port, başında sıfır olmayan 1–65535 arası ondalık sayıdır.
    pub fn allow_origin(mut self, origin: &str) -> Result<Self, SecurityError> {
        if !valid_origin(origin) {
            return Err(SecurityError::InvalidOrigin);
        }
        if !self.is_origin_allowed(origin) {
            self.allowed_origins.push(origin.to_ascii_lowercase());
        }
        Ok(self)
    }

    /// İzinli kaynakları küçük harfle, ekleme sırasıyla ve yinelenensiz döndürür.
    pub fn allowed_origins(&self) -> &[String] {
        &self.allowed_origins
    }

    /// Kaynağı ASCII büyük/küçük harf duyarsız tam eşleşmeyle denetler.
    pub fn is_origin_allowed(&self, origin: &str) -> bool {
        self.allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(origin))
    }
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self::local_default()
    }
}

/// Sunucusu tam olarak `localhost`, `127.0.0.1` veya `[::1]` olan Host değerini kabul eder.
/// ASCII büyük/küçük harf duyarsızdır; isteğe bağlı port, başında sıfır olmayan
/// 1–65535 arası ondalık sayıdır.
pub fn is_host_allowed(host: &str) -> bool {
    split_host_port(host).is_some_and(|name| {
        name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]"
    })
}

fn valid_port(port: &str) -> bool {
    !port.is_empty()
        && !port.starts_with('0')
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|port| port != 0)
}

fn split_host_port(authority: &str) -> Option<&str> {
    if authority.starts_with('[') {
        let end = authority.find(']')?;
        let host = &authority[..=end];
        let suffix = &authority[end + 1..];
        if suffix.is_empty() || suffix.strip_prefix(':').is_some_and(valid_port) {
            return Some(host);
        }
        return None;
    }
    match authority.split_once(':') {
        Some((host, port)) if valid_port(port) => Some(host),
        Some(_) => None,
        None => Some(authority),
    }
}

fn valid_origin(origin: &str) -> bool {
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let mut scheme_bytes = scheme.bytes();
    if !scheme_bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic())
        || !scheme_bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
    {
        return false;
    }
    let Some(host) = split_host_port(authority) else {
        return false;
    };
    if let Some(inner) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        !inner.is_empty()
            && inner.contains(':')
            && inner
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
    } else {
        !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
    }
}

fn host_allowed(request: &Request) -> bool {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let host = hosts.next();
    if hosts.next().is_some() {
        return false;
    }
    let authority = request.uri().authority();
    if host.is_none() && authority.is_none() {
        return false;
    }
    host.is_none_or(|value| value.to_str().is_ok_and(is_host_allowed))
        && authority.is_none_or(|value| is_host_allowed(value.as_str()))
}

fn reject(request: &Request, reason: &'static str) -> Response {
    let path = log_path(request);
    tracing::warn!(reason, method = %request.method(), path = %path, "istek reddedildi");
    ApiError::new(
        StatusCode::FORBIDDEN,
        ErrorCode::InvalidInput,
        "Bu kaynaktan erişime izin verilmiyor.",
        false,
    )
    .into_response()
}

/// Host ve varsa Origin başlıklarını CORS veya yollara ulaşmadan doğrular.
pub(crate) async fn guard(
    State(policy): State<Arc<SecurityPolicy>>,
    mut request: Request,
    next: Next,
) -> Response {
    if !host_allowed(&request) {
        return reject(&request, "host");
    }
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let origin = origins.next().cloned();
    if origins.next().is_some() {
        return reject(&request, "origin");
    }
    if let Some(original) = origin {
        let Ok(value) = original.to_str() else {
            return reject(&request, "origin");
        };
        if !policy.is_origin_allowed(value) {
            return reject(&request, "origin");
        }
        // AllowOrigin::list duyarlıdır; doğrulanan kaynak ona küçük harfle iletilir.
        let Ok(normalized) = HeaderValue::from_str(&value.to_ascii_lowercase()) else {
            return reject(&request, "origin");
        };
        request.headers_mut().insert(header::ORIGIN, normalized);
        let mut response = next.run(request).await;
        if response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        {
            response
                .headers_mut()
                .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, original);
        }
        response
    } else {
        next.run(request).await
    }
}

/// Doğrulanmış ilkeyi kimlik bilgisi veya joker değer içermeyen CORS katmanına çevirir.
/// `accounts` açıkken oturum başlığına ve kullanıcı uçlarının yöntemlerine de izin verilir.
pub(crate) fn cors_layer(
    policy: &SecurityPolicy,
    accounts: bool,
    link: bool,
    clinic: bool,
) -> CorsLayer {
    cors_layer_with(policy, accounts, link, clinic, false)
}

/// CORS katmanını isteğe bağlı yükleme başlıkları ve PATCH desteğiyle kurar.
pub(crate) fn cors_layer_with(
    policy: &SecurityPolicy,
    accounts: bool,
    link: bool,
    clinic: bool,
    uploads: bool,
) -> CorsLayer {
    // İlke yalnız ASCII kaynak biçimini saklar; dönüşemeyen değer güvenli biçimde dışlanır.
    let origins = policy
        .allowed_origins()
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok());
    let mut methods = vec![Method::GET, Method::POST, Method::OPTIONS];
    let mut exposed = vec![header::LOCATION, header::RETRY_AFTER];
    let mut headers = vec![
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
        header::HeaderName::from_static("last-event-id"),
    ];
    if accounts {
        methods.push(Method::PATCH);
        headers.push(header::HeaderName::from_static(SESSION_HEADER));
    }
    if uploads {
        let offset = header::HeaderName::from_static("upload-offset");
        headers.push(offset.clone());
        exposed.push(offset);
        if !accounts {
            methods.push(Method::PATCH);
        }
    }
    if clinic {
        methods.push(Method::PUT);
        exposed.push(header::CONTENT_DISPOSITION);
    }
    if accounts || link || clinic {
        methods.push(Method::DELETE);
    }
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods(AllowMethods::list(methods))
        .allow_headers(AllowHeaders::list(headers))
        .expose_headers(ExposeHeaders::list(exposed))
        .max_age(MaxAge::exact(Duration::from_secs(600)))
}

/// Günlük için sorgu dizgisini dışlayan, uzunluğu sınırlı yol döndürür.
pub(crate) fn log_path(request: &Request) -> String {
    let path = request.uri().path();
    for (prefix, template) in [
        ("/v1/patients/", "/v1/patients/{id}"),
        ("/v1/sessions/", "/v1/sessions/{id}"),
    ] {
        if path.starts_with(prefix) {
            return request
                .extensions()
                .get::<axum::extract::MatchedPath>()
                .map_or(template, axum::extract::MatchedPath::as_str)
                .to_owned();
        }
    }
    path.chars().take(96).collect()
}

/// Tamamlanan istekleri başlık, gövde veya sorgu dizgisi olmadan günlüğe yazar.
pub(crate) async fn access_log(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = log_path(&request);
    let start = Instant::now();
    let response = next.run(request).await;
    let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(
        method = %method,
        path = %path,
        status = response.status().as_u16(),
        elapsed_ms,
        "istek tamamlandı"
    );
    response
}
