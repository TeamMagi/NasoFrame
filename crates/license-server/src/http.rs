use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::post,
};
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_license::{ActivateRequest, DeactivateRequest, RefreshRequest, SigningKey};
use serde::Serialize;

use crate::{
    Database, Error,
    database::{Operation, VerifiedRequest},
};

const MAX_BODY: usize = 8192;
const MAX_SOURCES: usize = 4096;
const REQUESTS_PER_MINUTE: u32 = 60;

struct Inner {
    database: Database,
    signing_key: SigningKey,
    sources: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

/// Sunucu anahtarı, depo ve sınırlı kaynak sayacı içeren paylaşılabilir durum.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
    clock: fn() -> i64,
}

impl AppState {
    /// Depoyu ve sunucu imza anahtarını sahiplenir; sırları günlüklemez.
    pub fn new(database: Database, signing_key: SigningKey) -> Self {
        Self {
            inner: Arc::new(Inner {
                database,
                signing_key,
                sources: Mutex::new(HashMap::new()),
            }),
            clock: system_clock,
        }
    }

    /// Sentetik süreç içi testler için UTC Unix saniyesi sağlayıcısını değiştirir.
    pub fn with_clock(mut self, clock: fn() -> i64) -> Self {
        self.clock = clock;
        self
    }
}

fn system_clock() -> i64 {
    // Saat okunamazsa eksi değer döner; `run` bunu depo hatası sayar.
    crate::now().unwrap_or(-1)
}

/// Üç imzalı POST yolunu, 8 KiB gövde ve IP başına 60/dakika sınırıyla kurar.
///
/// Ağ sunucusu `into_make_service_with_connect_info::<SocketAddr>()` kullanmalıdır.
/// Başlıklarla bildirilen IP'ler güvenilmez; ters vekil bağlantıları ortak kotayı paylaşır.
/// Bağlantı bilgisi olmayan süreç içi çağrılar ortak loopback kotasını kullanır.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/activate", post(activate))
        .route("/v1/refresh", post(refresh))
        .route("/v1/deactivate", post(deactivate))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::LOCALHOST), |address| address.0.ip());
    let admitted = match state.inner.sources.lock() {
        Ok(mut sources) => {
            let now = Instant::now();
            sources.retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(60));
            if !sources.contains_key(&ip) && sources.len() >= MAX_SOURCES {
                false
            } else {
                let (_, count) = sources.entry(ip).or_insert((now, 0));
                *count = count.saturating_add(1);
                *count <= REQUESTS_PER_MINUTE
            }
        }
        Err(_) => return Error::Storage.into_response(),
    };
    let mut response = if admitted {
        next.run(request).await
    } else {
        let mut response = failure(StatusCode::TOO_MANY_REQUESTS, ErrorCode::InvalidInput);
        response.headers_mut().insert(
            header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("60"),
        );
        response
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[derive(Serialize)]
struct TokenResponse {
    token: String,
}

fn json<T>(input: Result<Json<T>, JsonRejection>) -> Result<T, StatusCode> {
    input
        .map(|Json(value)| value)
        .map_err(|error| match error.status() {
            StatusCode::PAYLOAD_TOO_LARGE => StatusCode::PAYLOAD_TOO_LARGE,
            StatusCode::UNSUPPORTED_MEDIA_TYPE => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            _ => StatusCode::BAD_REQUEST,
        })
}

async fn activate(
    State(state): State<AppState>,
    request: Result<Json<ActivateRequest>, JsonRejection>,
) -> Response {
    let request = match json(request) {
        Ok(request) => request,
        Err(status) => return failure(status, ErrorCode::InvalidInput),
    };
    run(state, move |inner, now| {
        request.verify(now).map_err(|_| Error::Unauthorized)?;
        inner.database.apply(
            VerifiedRequest {
                operation: Operation::Activate(&request.license_key),
                install: &request.install_public_key,
                signature: &request.signature,
                timestamp: request.timestamp,
                now,
            },
            &inner.signing_key,
        )
    })
    .await
}

async fn refresh(
    State(state): State<AppState>,
    request: Result<Json<RefreshRequest>, JsonRejection>,
) -> Response {
    let request = match json(request) {
        Ok(request) => request,
        Err(status) => return failure(status, ErrorCode::InvalidInput),
    };
    run(state, move |inner, now| {
        request.verify(now).map_err(|_| Error::Unauthorized)?;
        inner.database.apply(
            VerifiedRequest {
                operation: Operation::Refresh(&request.license_id),
                install: &request.install_public_key,
                signature: &request.signature,
                timestamp: request.timestamp,
                now,
            },
            &inner.signing_key,
        )
    })
    .await
}

async fn deactivate(
    State(state): State<AppState>,
    request: Result<Json<DeactivateRequest>, JsonRejection>,
) -> Response {
    let request = match json(request) {
        Ok(request) => request,
        Err(status) => return failure(status, ErrorCode::InvalidInput),
    };
    run(state, move |inner, now| {
        request.verify(now).map_err(|_| Error::Unauthorized)?;
        inner.database.apply(
            VerifiedRequest {
                operation: Operation::Deactivate(&request.license_id),
                install: &request.install_public_key,
                signature: &request.signature,
                timestamp: request.timestamp,
                now,
            },
            &inner.signing_key,
        )
    })
    .await
}

async fn run<F>(state: AppState, operation: F) -> Response
where
    F: FnOnce(&Inner, i64) -> Result<Option<naso_license::LicenseToken>, Error> + Send + 'static,
{
    let now = (state.clock)();
    if now < 0 {
        return Error::Storage.into_response();
    }
    match tokio::task::spawn_blocking(move || operation(&state.inner, now)).await {
        Ok(Ok(Some(token))) => Json(TokenResponse {
            token: token.expose().into(),
        })
        .into_response(),
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(error)) => error.into_response(),
        Err(_) => Error::Storage.into_response(),
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, ErrorCode::InvalidInput),
            Self::NotFound => (StatusCode::NOT_FOUND, ErrorCode::NotFound),
            Self::Forbidden => (StatusCode::FORBIDDEN, ErrorCode::InvalidInput),
            Self::Conflict => (StatusCode::CONFLICT, ErrorCode::Conflict),
            Self::InvalidInput => (StatusCode::BAD_REQUEST, ErrorCode::InvalidInput),
            Self::Storage | Self::Crypto => {
                (StatusCode::INTERNAL_SERVER_ERROR, ErrorCode::Internal)
            }
        };
        failure(status, code)
    }
}

fn failure(status: StatusCode, code: ErrorCode) -> Response {
    (
        status,
        Json(ErrorInfo {
            code,
            message: "Lisans işlemi yapılamadı.".into(),
            stage: None,
            file_id: None,
            view: None,
            retryable: status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS,
        }),
    )
        .into_response()
}
