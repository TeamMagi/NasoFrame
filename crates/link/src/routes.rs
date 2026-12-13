//! Telefon sunucusunun HTTP uçları ve cihaz kimlik doğrulaması.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use naso_store::{DevicePlatform, DeviceState};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::{
    devices::Authenticated, error::HttpError, secret::sha256, service::Shared, transfer,
    uploads::CHUNK_BYTES,
};

const PAIR_PATH: &str = "/link/v1/pair";
const ME_PATH: &str = "/link/v1/me";

pub(crate) fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route(PAIR_PATH, post(pair))
        .route(ME_PATH, get(me))
        .route("/link/v1/uploads", post(transfer::create))
        .route(
            "/link/v1/uploads/{id}",
            get(transfer::status)
                .delete(transfer::cancel)
                .merge(patch(transfer::append).layer(DefaultBodyLimit::max(CHUNK_BYTES))),
        )
        .fallback(unknown)
        .method_not_allowed_fallback(unknown)
        .layer(DefaultBodyLimit::max(shared.config.max_body_bytes))
        // Yeni yollar da kendiliğinden korunur: ayrık olan yalnız eşleştirmedir.
        .layer(middleware::from_fn_with_state(shared.clone(), authorize))
        .with_state(shared)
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
    let Some(token) = bearer(request.headers()) else {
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
        Ok(None) => HttpError::UNAUTHORIZED.into_response(),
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
}

#[derive(Serialize)]
struct PairResponse<'a> {
    device_id: &'a str,
    token: &'a str,
    server_id: &'a str,
    state: DeviceState,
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
    let Some(paired) = shared
        .blocking(move |shared| shared.pair(&body.code, name, body.platform, peer.ip()))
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
}

async fn me(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Authenticated>,
) -> Response {
    Json(Me {
        device_id: &device.id,
        server_id: &shared.identity.stored.server_id,
        state: device.state,
    })
    .into_response()
}

/// Onaylı cihazın bilinmeyen yolu ya da yöntemi.
async fn unknown(_: ActiveDevice) -> HttpError {
    HttpError::NOT_FOUND
}
