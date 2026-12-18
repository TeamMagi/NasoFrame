//! Telefon sunucusunun HTTP uçları ve cihaz kimlik doğrulaması.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, patch, post},
};
use hyper::service::Service;
use hyper_util::service::TowerToHyperService;
use naso_store::{DeviceKind, DevicePlatform, DeviceState};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::{
    SeatDevice, SessionVerdict,
    devices::Authenticated,
    error::HttpError,
    seat::{CancelBody, host_label},
    secret::sha256,
    service::Shared,
    transfer,
    uploads::CHUNK_BYTES,
};

const PAIR_PATH: &str = "/link/v1/pair";
const ME_PATH: &str = "/link/v1/me";

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    let uploads = Router::new()
        .route("/link/v1/uploads", post(transfer::create))
        .route(
            "/link/v1/uploads/{id}",
            get(transfer::status)
                .delete(transfer::cancel)
                .merge(patch(transfer::append).layer(DefaultBodyLimit::max(CHUNK_BYTES))),
        )
        .layer(middleware::from_fn_with_state(
            shared.clone(),
            upload_session,
        ));
    Router::new()
        .route(PAIR_PATH, post(pair))
        .route(ME_PATH, get(me))
        .merge(uploads)
        .route(
            "/v1/{*rest}",
            any(seat_gateway).layer(DefaultBodyLimit::disable()),
        )
        .fallback(unknown)
        .method_not_allowed_fallback(unknown)
        .layer(DefaultBodyLimit::max(shared.config.max_body_bytes))
        // Yeni yollar da kendiliğinden korunur: ayrık olan yalnız eşleştirmedir.
        .layer(middleware::from_fn_with_state(shared.clone(), authorize))
        .with_state(shared)
}

/// Yüklemelerde yalnız koltuklar için kullanıcı oturumunu ve izni doğrular.
async fn upload_session(
    State(shared): State<Arc<Shared>>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(device) = request.extensions().get::<Authenticated>()
        && device.kind == DeviceKind::Seat
    {
        let verdict = match shared.session_gate.get() {
            Some(gate) => gate.permit(&device.id, request.headers()).await,
            None => SessionVerdict::NoSession,
        };
        match verdict {
            SessionVerdict::Allowed => {}
            SessionVerdict::NoSession => return HttpError::NO_SESSION.into_response(),
            SessionVerdict::Forbidden => {
                return HttpError::new(StatusCode::FORBIDDEN, "Bu işlem için yetkiniz yok.")
                    .into_response();
            }
        }
    }
    next.run(request).await
}

/// Etkin koltuğun isteğini kimlik, kaynak ve ana makine denetiminden sonra iletir.
/// İptalde belirteç hemen geçersizleşir ve açık yanıt akışları kesilir;
/// kısa süren, uçuştaki işlemler tamamlanabilir.
async fn seat_gateway(State(shared): State<Arc<Shared>>, mut request: Request) -> Response {
    let Some(device) = request.extensions().get::<Authenticated>().cloned() else {
        return HttpError::UNAUTHORIZED.into_response();
    };
    if device.kind != DeviceKind::Seat {
        return HttpError::NOT_FOUND.into_response();
    }
    if device.state != DeviceState::Active {
        return HttpError::PENDING.into_response();
    }
    if request.headers().contains_key(header::ORIGIN) {
        return HttpError::new(StatusCode::FORBIDDEN, "İstek kaynağı kabul edilmiyor.")
            .into_response();
    }
    let expected = format!("{}.local", host_label(&shared.identity.stored.server_id));
    if !valid_seat_host(request.headers(), &expected) {
        return HttpError::new(StatusCode::FORBIDDEN, "Host geçersiz.").into_response();
    }
    let stream = request.method() == Method::GET && request.uri().path().ends_with("/events");
    let Some(permit) = shared.acquire_seat_request(&device.id, stream) else {
        return HttpError::BUSY.into_response();
    };
    let Some(cancel) = device.cancel else {
        return HttpError::UNAUTHORIZED.into_response();
    };
    // Kimlik doğrulama ile bu nokta arasında iptal edildiyse istek iç yüzeye hiç geçmemeli.
    if *cancel.borrow() {
        return HttpError::UNAUTHORIZED.into_response();
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    // Üst yönlendiricinin eşleşen yolu iç yönlendiricinin MatchedPath'ine eklenir (izin listesi
    // bozulur) ve `{*rest}` yol parametresi iç parametrelerin önüne konur: iç `Path<String>`
    // iki parametre görüp hasta, seans ve iş yollarını 400 ile reddeder. Parametre türü axum
    // dışından silinemediği için uzantılar sıfırlanır; iç yüzeye yalnız cihaz kimliği verilir.
    request.extensions_mut().clear();
    request.extensions_mut().insert(SeatDevice::new(device.id));
    let Some(router) = shared.seat_router() else {
        return HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Koltuk yüzeyi hazır değil.",
        )
        .into_response();
    };
    match TowerToHyperService::new(router).call(request).await {
        Ok(response) => {
            let (parts, body) = response.into_parts();
            Response::from_parts(parts, Body::new(CancelBody::new(body, cancel, permit)))
        }
        Err(never) => match never {},
    }
}

/// Tek Host başlığı ilan edilen adı ve isteğe bağlı 1–5 rakamlı kapıyı kabul eder.
fn valid_seat_host(headers: &HeaderMap, expected: &str) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host) = hosts.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    if hosts.next().is_some() {
        return false;
    }
    match host.split_once(':') {
        Some((name, port)) => {
            name.eq_ignore_ascii_case(expected)
                && (1..=5).contains(&port.len())
                && port.bytes().all(|byte| byte.is_ascii_digit())
        }
        None => host.eq_ignore_ascii_case(expected),
    }
}

/// Kimliği doğrulanmış ve masaüstünde onaylanmış cihaz; yükleme uçlarının ortak ayıklayıcısı.
///
/// Değer isteğin geldiği andaki yetkiyi gösterir. Diske yazmadan önce yetki, iptalle ortak
/// çekirdek kilidi altında yeniden denetlenmelidir.
pub struct ActiveDevice {
    id: String,
}

impl ActiveDevice {
    /// Cihazın kalıcı kimliği.
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ActiveDevice {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        match parts.extensions.get::<Authenticated>() {
            Some(device) if device.state == DeviceState::Active => Ok(Self {
                id: device.id.clone(),
            }),
            Some(_) => Err(HttpError::PENDING.into_response()),
            None => Err(HttpError::UNAUTHORIZED.into_response()),
        }
    }
}

/// `POST /link/v1/pair` dışındaki her istek geçerli bir cihaz belirteci ister; onay
/// bekleyen cihaz yalnız `GET /link/v1/me` yoluna erişebilir.
async fn authorize(
    State(shared): State<Arc<Shared>>,
    Extension(peer): Extension<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if request.method() == Method::POST && path == PAIR_PATH {
        return next.run(request).await;
    }
    let pending_allowed = request.method() == Method::GET && path == ME_PATH;
    // Bu kilit hiçbir await boyunca tutulmaz; engellenen kaynak depoya erişmez.
    if shared.auth_failures().blocked(
        peer.ip(),
        shared.config.clock.now(),
        shared.config.auth_failures_per_minute,
    ) {
        return HttpError::RATE_LIMITED.into_response();
    }
    let Some(token) = bearer(request.headers()) else {
        shared
            .auth_failures()
            .record(peer.ip(), shared.config.clock.now());
        return HttpError::UNAUTHORIZED.into_response();
    };
    let hash = sha256(token.as_bytes());
    let device = shared
        .blocking(move |shared| shared.authenticate(hash, peer.ip()))
        .await;
    match device {
        Ok(Some(device)) if device.state == DeviceState::Active || pending_allowed => {
            request.extensions_mut().insert(device);
            next.run(request).await
        }
        Ok(Some(_)) => HttpError::PENDING.into_response(),
        Ok(None) => {
            shared
                .auth_failures()
                .record(peer.ip(), shared.config.clock.now());
            HttpError::UNAUTHORIZED.into_response()
        }
        Err(error) => HttpError::from(error).into_response(),
    }
}

/// Tek bir `Authorization: Bearer <belirteç>` başlığını ayıklar.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

#[derive(Deserialize)]
struct PairRequest {
    code: String,
    device_name: String,
    platform: DevicePlatform,
    #[serde(default)]
    kind: DeviceKind,
}

#[derive(Serialize)]
struct PairResponse<'a> {
    device_id: &'a str,
    token: &'a str,
    server_id: &'a str,
    state: DeviceState,
    kind: DeviceKind,
}

async fn pair(
    State(shared): State<Arc<Shared>>,
    Extension(peer): Extension<SocketAddr>,
    request: Request,
) -> Result<Response, HttpError> {
    if !shared.allow_pairing_attempt(peer.ip()).await {
        return Err(HttpError::RATE_LIMITED);
    }
    let Json(body) = timeout(
        shared.config.body_timeout,
        Json::<PairRequest>::from_request(request, &()),
    )
    .await
    .map_err(|_| HttpError::TIMEOUT)?
    .map_err(|rejection| HttpError::new(rejection.status(), "Geçersiz eşleştirme isteği."))?;
    let name = body.device_name;
    if name.trim().is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(HttpError::new(
            StatusCode::BAD_REQUEST,
            "Cihaz adı 1–64 karakter olmalı.",
        ));
    }
    if !matches!(
        (body.kind, body.platform),
        (
            DeviceKind::Phone,
            DevicePlatform::Ios | DevicePlatform::Android
        ) | (
            DeviceKind::Seat,
            DevicePlatform::Windows | DevicePlatform::Macos
        )
    ) {
        return Err(HttpError::new(
            StatusCode::BAD_REQUEST,
            "Geçersiz eşleştirme isteği.",
        ));
    }
    let kind = body.kind;
    let Some(paired) = shared
        .blocking(move |shared| shared.pair(&body.code, name, body.platform, kind, peer.ip()))
        .await?
    else {
        tracing::warn!("geçersiz ya da süresi dolmuş eşleştirme kodu reddedildi");
        return Err(HttpError::new(
            StatusCode::UNAUTHORIZED,
            "Eşleştirme kodu geçersiz ya da süresi dolmuş.",
        ));
    };
    let mut response = Json(PairResponse {
        device_id: &paired.device_id,
        token: &paired.token,
        server_id: &shared.identity.stored.server_id,
        state: DeviceState::Pending,
        kind,
    })
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[derive(Serialize)]
struct Me<'a> {
    device_id: &'a str,
    server_id: &'a str,
    state: DeviceState,
    kind: DeviceKind,
}

async fn me(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Authenticated>,
) -> Response {
    Json(Me {
        device_id: &device.id,
        server_id: &shared.identity.stored.server_id,
        state: device.state,
        kind: device.kind,
    })
    .into_response()
}

/// Onaylı cihazın bilinmeyen yolu ya da yöntemi.
async fn unknown(_: ActiveDevice) -> HttpError {
    HttpError::NOT_FOUND
}
