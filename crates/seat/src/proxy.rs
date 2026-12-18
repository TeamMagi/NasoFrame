//! Koltuk isteklerini yeniden kuran, yanıtları süzen ağdan bağımsız vekil.
//!
//! `http::Uri` ayrıştırıcısı ham URI'deki `#` ve devamını siler. Ham hedefin
//! bu denetimi, URI oluşturulmadan önce taşıma katmanında yapılmalıdır.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Uri, Version, header},
    response::IntoResponse,
    routing::any,
};
use http_body_util::Limited;
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use naso_contracts::{ErrorCode, ErrorInfo};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Normal API isteklerinin bayt cinsinden gövde sınırı.
pub(crate) const MAX_API_BODY: u64 = 1024 * 1024;
/// Yükleme parçalarının bayt cinsinden gövde sınırı.
pub(crate) const MAX_UPLOAD_CHUNK: u64 = 4 * 1024 * 1024;

const REQUEST_HEADERS: [&str; 6] = [
    "content-type",
    "content-length",
    "accept",
    "last-event-id",
    "x-nasoframe-session",
    "upload-offset",
];
const RESPONSE_HEADERS: [&str; 8] = [
    "content-type",
    "content-length",
    "content-disposition",
    "retry-after",
    "upload-offset",
    "location",
    "cache-control",
    "etag",
];

/// Ana bilgisayar isteğinin kendine yeterli, gönderilebilir sonucu.
pub type UpstreamFuture =
    Pin<Box<dyn Future<Output = Result<Response<Body>, UpstreamError>> + Send>>;

/// Sabit hedefe erişim; cihaz belirtecini ve Host başlığını uygulayıcı yazar.
pub trait Upstream: Send + Sync + 'static {
    /// Yeniden kurulmuş isteği gönderir; yönlendirmeleri izlemez.
    fn send(&self, request: Request<Body>) -> UpstreamFuture;
}

/// İç bağlantı ayrıntısı taşımayan ana bilgisayar hataları.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpstreamError {
    /// Ana bilgisayara erişilemiyor.
    Unreachable,
    /// Ana bilgisayar zamanında yanıt vermedi.
    Timeout,
    /// Koltuk yönetici onayı bekliyor.
    Pending,
    /// Koltuk yetkisi kaldırıldı.
    Revoked,
    /// Sabitlenen ana bilgisayar kimliği değişti.
    IdentityChanged,
    /// Uygulama sürümleri uyumsuz.
    VersionMismatch,
    /// Ana bilgisayar yanıtı sözleşmeye uymuyor.
    Protocol,
}

/// İstek yeniden kurma, yanıt süzme ve koltuk bütçelerinin ortak durumu.
pub struct Forwarder {
    upstream: Arc<dyn Upstream>,
    requests: Arc<Semaphore>,
    streams: Arc<Semaphore>,
}

impl Forwarder {
    /// On iki toplam istek ve dört olay akışı bütçesiyle vekil oluşturur.
    pub fn new(upstream: Arc<dyn Upstream>) -> Arc<Self> {
        Arc::new(Self {
            upstream,
            requests: Arc::new(Semaphore::new(12)),
            streams: Arc::new(Semaphore::new(4)),
        })
    }

    /// Kabuk korumaları dışarıdan eklenecek durumsuz yönlendiriciyi oluşturur.
    pub fn routes(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/v1/{*rest}", any(forward))
            .route("/link/v1/uploads", any(forward))
            .route("/link/v1/uploads/{*rest}", any(forward))
            .fallback(forward)
            .layer(DefaultBodyLimit::disable())
            .with_state(self.clone())
    }
}

#[derive(Clone, Copy)]
enum LocalError {
    Invalid,
    NotFound,
    Method,
    TooLarge,
    Busy,
    Upstream(UpstreamError),
}

impl IntoResponse for LocalError {
    fn into_response(self) -> Response<Body> {
        let (status, code, retryable, message) = match self {
            Self::Invalid => (
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidInput,
                false,
                "İstek geçersiz.",
            ),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                false,
                "Yol bulunamadı.",
            ),
            Self::Method => (
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::InvalidInput,
                false,
                "Yöntem desteklenmiyor.",
            ),
            Self::TooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::InvalidInput,
                false,
                "İstek gövdesi çok büyük.",
            ),
            Self::Busy => (
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::InvalidInput,
                true,
                "Çok fazla eşzamanlı istek; kısa süre sonra yeniden deneyin.",
            ),
            Self::Upstream(UpstreamError::Unreachable) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Internal,
                true,
                "Ana bilgisayara ulaşılamıyor.",
            ),
            Self::Upstream(UpstreamError::Timeout) => (
                StatusCode::GATEWAY_TIMEOUT,
                ErrorCode::Timeout,
                true,
                "Ana bilgisayar zamanında yanıt vermedi.",
            ),
            Self::Upstream(UpstreamError::Pending) => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                false,
                "Koltuk yönetici onayı bekliyor.",
            ),
            Self::Upstream(UpstreamError::Revoked) => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                false,
                "Koltuk yetkisi kaldırıldı; yeniden eşleştirin.",
            ),
            Self::Upstream(UpstreamError::IdentityChanged) => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                false,
                "Ana bilgisayarın kimliği değişti; yeniden eşleştirin.",
            ),
            Self::Upstream(UpstreamError::VersionMismatch) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Internal,
                false,
                "Ana bilgisayarla uygulama sürümü uyumsuz.",
            ),
            Self::Upstream(UpstreamError::Protocol) => (
                StatusCode::BAD_GATEWAY,
                ErrorCode::Internal,
                false,
                "Ana bilgisayarın yanıtı geçersiz.",
            ),
        };
        let mut response = (
            status,
            Json(ErrorInfo {
                code,
                message: message.into(),
                stage: None,
                file_id: None,
                view: None,
                retryable,
            }),
        )
            .into_response();
        if matches!(self, Self::Busy) {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        }
        response
    }
}

fn validate_uri(uri: &Uri) -> Result<(), LocalError> {
    if uri.scheme().is_some() || uri.authority().is_some() {
        return Err(LocalError::Invalid);
    }
    let path = uri.path();
    if path.len() > 256
        || !path.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'/' | b'-')
        })
    {
        return Err(LocalError::Invalid);
    }
    if !(path.starts_with("/v1/")
        || path == "/link/v1/uploads"
        || path.starts_with("/link/v1/uploads/"))
    {
        return Err(LocalError::NotFound);
    }
    if path[1..]
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(LocalError::Invalid);
    }
    if uri.query().is_some_and(|query| {
        query.len() > 2048
            || !query
                .bytes()
                .all(|byte| (0x21..=0x7e).contains(&byte) && !matches!(byte, b'#' | b'\\'))
    }) {
        return Err(LocalError::Invalid);
    }
    Ok(())
}

fn rebuild(request: Request<Body>) -> Result<Request<Body>, LocalError> {
    if !matches!(
        *request.method(),
        Method::GET | Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return Err(LocalError::Method);
    }
    validate_uri(request.uri())?;
    let headers = request.headers();
    if (headers.contains_key(header::CONTENT_LENGTH)
        && headers.contains_key(header::TRANSFER_ENCODING))
        || headers.contains_key(header::UPGRADE)
    {
        return Err(LocalError::Invalid);
    }
    let mut allowed = HeaderMap::new();
    for name in REQUEST_HEADERS {
        let mut values = headers.get_all(name).iter();
        if let Some(value) = values.next() {
            if values.next().is_some()
                || value.as_bytes().len() > 1024
                || value.to_str().is_err()
                || !value
                    .as_bytes()
                    .iter()
                    .all(|byte| (0x20..=0x7e).contains(byte))
            {
                return Err(LocalError::Invalid);
            }
            allowed.insert(name, value.clone());
        }
    }
    let limit = if request.method() == Method::PATCH
        && request.uri().path().starts_with("/link/v1/uploads/")
    {
        MAX_UPLOAD_CHUNK
    } else {
        MAX_API_BODY
    };
    if let Some(length) = allowed.get(header::CONTENT_LENGTH) {
        let text = length.to_str().map_err(|_| LocalError::Invalid)?;
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(LocalError::Invalid);
        }
        let length: u64 = text.parse().map_err(|_| LocalError::Invalid)?;
        if length > limit {
            return Err(LocalError::TooLarge);
        }
    }
    let (parts, body) = request.into_parts();
    // Yeni istek uzantı, sürüm, yetki veya hedef başlığı miras almaz.
    let mut outgoing = Request::new(Body::new(Limited::new(body, limit as usize)));
    *outgoing.method_mut() = parts.method;
    *outgoing.uri_mut() = parts.uri;
    *outgoing.version_mut() = Version::HTTP_11;
    *outgoing.headers_mut() = allowed;
    Ok(outgoing)
}

async fn forward(
    State(forwarder): State<Arc<Forwarder>>,
    request: Request<Body>,
) -> Response<Body> {
    let request = match rebuild(request) {
        Ok(request) => request,
        Err(error) => return error.into_response(),
    };
    let Ok(request_permit) = forwarder.requests.clone().try_acquire_owned() else {
        return LocalError::Busy.into_response();
    };
    let stream_permit =
        if request.method() == Method::GET && request.uri().path().ends_with("/events") {
            match forwarder.streams.clone().try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(_) => return LocalError::Busy.into_response(),
            }
        } else {
            None
        };
    let response = match forwarder.upstream.send(request).await {
        Ok(response) => response,
        Err(error) => return LocalError::Upstream(error).into_response(),
    };
    if response.status().is_informational() {
        return LocalError::Upstream(UpstreamError::Protocol).into_response();
    }
    let mut headers = HeaderMap::new();
    for name in RESPONSE_HEADERS {
        for value in response.headers().get_all(name) {
            if name == "location"
                && !value
                    .to_str()
                    .is_ok_and(|location| location.starts_with('/') && !location.starts_with("//"))
            {
                continue;
            }
            headers.append(name, value.clone());
        }
    }
    let status = response.status();
    let mut filtered = Response::new(Body::new(PermitBody {
        inner: response.into_body(),
        permits: Some((request_permit, stream_permit)),
    }));
    *filtered.status_mut() = status;
    *filtered.headers_mut() = headers;
    filtered
}

// İzinler son karede, gövde hatasında veya sarmalayıcı düştüğünde bırakılır.
struct PermitBody {
    inner: Body,
    permits: Option<(OwnedSemaphorePermit, Option<OwnedSemaphorePermit>)>,
}

impl HttpBody for PermitBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = Pin::new(&mut self.inner).poll_frame(cx);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) || self.inner.is_end_stream() {
            drop(self.permits.take());
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
