use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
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
use naso_license::{
    ActivateRequest, DeactivateRequest, ModelKeysRequest, RefreshRequest, SigningKey,
};
use serde::Serialize;

use crate::{
    Database, Error, ModelVault,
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
    vault: Option<Arc<ModelVault>>,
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
            vault: None,
        }
    }

    /// Model anahtarı ucunu bellek içi kasayla açar.
    pub fn with_model_vault(mut self, vault: ModelVault) -> Self {
        self.vault = Some(Arc::new(vault));
        self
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

/// İmzalı POST yollarını, 8 KiB (model anahtarında 16 KiB) gövde sınırıyla kurar.
/// IP başına bütün uçlarda ortak 60/dakika sınırı uygulanır.
///
/// Ağ sunucusu `into_make_service_with_connect_info::<SocketAddr>()` kullanmalıdır.
/// Başlıklarla bildirilen IP'ler güvenilmez; ters vekil bağlantıları ortak kotayı paylaşır.
/// Bağlantı bilgisi olmayan süreç içi çağrılar ortak loopback kotasını kullanır.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/activate", post(activate))
        .route("/v1/refresh", post(refresh))
        .route("/v1/deactivate", post(deactivate))
        // 16 paketin uzun ad/sürüm alanları 8 KiB'ı aşabilir; yalnız bu uç 16 KiB alır.
        .route(
            "/v1/model-keys",
            post(model_keys).layer(DefaultBodyLimit::max(16 * 1024)),
        )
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
        Ok(mut sources) => admit_source(&mut sources, ip, Instant::now()),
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

fn source_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(address) => match address.to_ipv4_mapped() {
            Some(address) => IpAddr::V4(address),
            None => {
                let segments = address.segments();
                IpAddr::V6(Ipv6Addr::new(
                    segments[0],
                    segments[1],
                    segments[2],
                    segments[3],
                    0,
                    0,
                    0,
                    0,
                ))
            }
        },
    }
}

fn admit_source(sources: &mut HashMap<IpAddr, (Instant, u32)>, ip: IpAddr, now: Instant) -> bool {
    let ip = source_key(ip);
    sources.retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(60));
    // Tablo doluysa yeni adres reddedilmez; en eski pencere çıkarılır.
    if !sources.contains_key(&ip)
        && sources.len() >= MAX_SOURCES
        && let Some(oldest) = sources
            .iter()
            .min_by_key(|(_, (start, _))| *start)
            .map(|(ip, _)| *ip)
    {
        sources.remove(&oldest);
    }
    let (_, count) = sources.entry(ip).or_insert((now, 0));
    *count = count.saturating_add(1);
    *count <= REQUESTS_PER_MINUTE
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

async fn model_keys(
    State(state): State<AppState>,
    request: Result<Json<ModelKeysRequest>, JsonRejection>,
) -> Response {
    let Some(vault) = state.vault.clone() else {
        return Error::NotFound.into_response();
    };
    let request = match json(request) {
        Ok(request) => request,
        Err(status) => return failure(status, ErrorCode::InvalidInput),
    };
    let now = (state.clock)();
    if now < 0 {
        return Error::Storage.into_response();
    }
    match tokio::task::spawn_blocking(move || {
        state
            .inner
            .database
            .issue_model_keys(&vault, &request, &state.inner.signing_key, now)
    })
    .await
    {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(error)) => error.into_response(),
        Err(_) => Error::Storage.into_response(),
    }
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
            // 409 koltuk sınırına ayrılmıştır; istemci ikisini farklı bildirir.
            Self::Replay => (StatusCode::TOO_EARLY, ErrorCode::Conflict),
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

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    fn address(index: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(index))
    }

    #[test]
    fn full_table_evicts_oldest_for_new_source() {
        let now = Instant::now();
        let mut sources = HashMap::new();
        for index in 0..MAX_SOURCES as u32 {
            let start = if index == 0 {
                now - Duration::from_secs(1)
            } else {
                now
            };
            sources.insert(address(index), (start, 1));
        }
        assert!(admit_source(&mut sources, address(MAX_SOURCES as u32), now));
        assert_eq!(sources.len(), MAX_SOURCES);
        assert!(!sources.contains_key(&address(0)));
        assert!(sources.contains_key(&address(MAX_SOURCES as u32)));
    }

    #[test]
    fn expired_entries_are_removed_before_live_entries() {
        let now = Instant::now();
        let mut sources = HashMap::new();
        for index in 0..MAX_SOURCES as u32 {
            let start = if index == 0 {
                now - Duration::from_secs(60)
            } else {
                now
            };
            sources.insert(address(index), (start, 1));
        }
        assert!(admit_source(&mut sources, address(MAX_SOURCES as u32), now));
        assert_eq!(sources.len(), MAX_SOURCES);
        assert!(!sources.contains_key(&address(0)));
        assert!(sources.contains_key(&address(1)));
    }

    #[test]
    fn ipv6_prefix_and_mapped_ipv4_share_quotas() {
        let now = Instant::now();
        let mut sources = HashMap::new();
        let first: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let same_prefix: IpAddr = "2001:db8:1:2:ffff::2".parse().unwrap();
        let other_prefix: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        for _ in 0..REQUESTS_PER_MINUTE {
            assert!(admit_source(&mut sources, first, now));
        }
        assert!(!admit_source(&mut sources, same_prefix, now));
        assert!(admit_source(&mut sources, other_prefix, now));

        let ipv4: IpAddr = "192.0.2.1".parse().unwrap();
        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
        for _ in 0..REQUESTS_PER_MINUTE {
            assert!(admit_source(&mut sources, ipv4, now));
        }
        assert!(!admit_source(&mut sources, mapped, now));
    }
}
