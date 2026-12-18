use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State, rejection::PathRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{from_fn, from_fn_with_state, map_response},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get, post},
};
use naso_auth::{AuthService, Permission};
use naso_contracts::{
    AuditAction, AuditObject, AuditOutcome, CaptureValidation, ErrorCode, JOB_SCHEMA_VERSION,
    JobId, JobRequest, JobStatusResponse,
};
use naso_link::LinkService;
use naso_queue::{JobQueue, QueueError};
use serde::Serialize;

use crate::{
    access::{Access, Accounts, Actor, gate},
    accounts,
    auth::{SessionToken, require_token},
    clinic,
    error::{ApiError, ApiJson},
    license::{self, LicenseHandle},
    link,
    security::{SecurityPolicy, access_log, cors_layer, guard},
    sse,
};

/// HTTP API sürümü (yol önekindeki `/v1`).
pub const API_VERSION: u32 = 1;
/// Koltuk protokol sürümü; bu sürümde 1.
pub const SEAT_PROTOCOL: u32 = 1;
/// İstek gövdesi üst sınırı: 1 MiB.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// Yolların paylaştığı durum.
#[derive(Clone)]
pub struct AppState {
    pub(crate) queue: Arc<dyn JobQueue>,
    security: Arc<SecurityPolicy>,
    token: Option<SessionToken>,
    pub(crate) accounts: Option<Accounts>,
    pub(crate) clinic: Option<Arc<clinic::Clinic>>,
    pub(crate) link: Option<Arc<LinkService>>,
    pub(crate) license: Option<LicenseHandle>,
}

impl AppState {
    /// Lisans yönetimini ve yeni işlerde lisans denetimini açar.
    pub fn with_license(mut self, handle: LicenseHandle) -> Self {
        self.license = Some(handle);
        self
    }

    /// Telefon yönetim uçlarını ve kabul edilen işlere yükleme bağlamayı açar.
    pub fn with_link(mut self, service: Arc<LinkService>) -> Self {
        self.link = Some(service);
        self
    }

    /// İş kuyruğunu varsayılan yerel güvenlik ilkesiyle, kimlik doğrulaması kapalı sarar.
    pub fn new(queue: Arc<dyn JobQueue>) -> Self {
        Self {
            queue,
            security: Arc::new(SecurityPolicy::local_default()),
            token: None,
            accounts: None,
            link: None,
            license: None,
            clinic: None,
        }
    }

    /// Kullanıcı yönetimini açar (ADR 0016): `/v1/auth/*` ve `/v1/users*` yolları eklenir.
    /// İlk kullanıcı oluşturulana dek iş uçları oturum istemez; sonrasında ister.
    pub fn with_auth(mut self, service: AuthService) -> Self {
        self.accounts = Some(Accounts::new(service));
        self
    }

    /// Oturum belirteciyle kimlik doğrulamasını açar.
    /// Ürün kabuğu (SAM-9) açılışta rastgele belirteç üretip vermek zorundadır.
    pub fn with_token(mut self, token: SessionToken) -> Self {
        self.token = Some(token);
        self
    }

    /// İzin listesi özelleştirilmiş durum döndürür.
    pub fn with_security(mut self, policy: SecurityPolicy) -> Self {
        self.security = Arc::new(policy);
        self
    }
}

/// `/v1` yollarını ortak başlıklar, erişim günlüğü, Host/Origin denetimi ve CORS ile kurar.
/// Güvenlik katmanları bulunamayan yol ve desteklenmeyen yöntem yanıtlarını da sarar.
pub fn router(state: AppState) -> Router {
    let policy = Arc::clone(&state.security);
    let cors = cors_layer(
        &policy,
        state.accounts.is_some(),
        state.link.is_some(),
        state.clinic.is_some(),
    );
    let app = app_routes(&state, state.accounts.as_ref())
        .layer(Extension(Actor::default()))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES));
    // Kimlik denetimi CORS içindedir; ön kontroller belirteç gerektirmez.
    let app = if let Some(token) = state.token.clone() {
        app.layer(from_fn_with_state(token, require_token))
    } else {
        app
    };
    app.layer(cors)
        .layer(from_fn_with_state(policy, guard))
        .layer(from_fn(access_log))
        .layer(map_response(common_headers))
        .with_state(state)
}

/// Ortak yolları verilen kimlik ve kurulum ilkesiyle kurar.
pub(crate) fn app_routes(state: &AppState, accounts: Option<&Accounts>) -> Router<AppState> {
    // Kullanıcı yönetimi yoksa iş uçları olduğu gibi kalır.
    let job = |route: MethodRouter<AppState>, permission: Permission| match accounts {
        Some(accounts) => gate(route, accounts, Access::AfterSetup(permission)),
        None => route,
    };
    let view = Permission::ViewJob;
    let mut app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/jobs", job(post(create_job), Permission::CreateJob))
        .route("/v1/jobs/{job_id}", job(get(job_status), view))
        .route("/v1/jobs/{job_id}/events", job(get(job_events), view))
        .route("/v1/jobs/{job_id}/glb", job(get(job_glb), view))
        .route(
            "/v1/jobs/{job_id}/validation",
            job(get(job_validation), view),
        )
        .route(
            "/v1/jobs/{job_id}/cancel",
            job(post(cancel_job), Permission::CancelJob),
        );
    app = app.merge(license::routes(accounts, state.license.is_some()));
    if state.clinic.is_some() {
        app = app.merge(clinic::routes(accounts));
    }
    if state.link.is_some() {
        app = app.merge(link::routes(accounts));
    }
    if let Some(accounts) = accounts {
        app = app.merge(accounts::routes(accounts).layer(Extension(state.clinic.clone())));
    }
    app.fallback(unknown_route)
        .method_not_allowed_fallback(unsupported_method)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    api_version: u32,
    seat_protocol: u32,
    schema_version: u32,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        api_version: API_VERSION,
        seat_protocol: SEAT_PROTOCOL,
        schema_version: JOB_SCHEMA_VERSION,
    })
}

async fn create_job(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    ApiJson(request): ApiJson<JobRequest>,
) -> Result<Response, ApiError> {
    require_job_license(&state).await?;
    // Dosya deposu kimlikleri 32 onaltılık karakterdir; diğer kaynaklar (ör. fake:)
    // telefon yüklemesi olamaz.
    let files: Vec<_> = request
        .media
        .iter()
        .map(|media| media.file_id.clone())
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .collect();
    // İstemci bağlantısı kesilse de bağlama, kabul ve gerekirse geri alma tamamlanır.
    let status = tokio::spawn(async move {
        let binding = match &state.link {
            Some(link) => Some(link.bind_for_job(&files).await?),
            None => None,
        };
        let result = match queue_call(state.queue.clone(), move |queue| queue.submit(request)).await
        {
            Ok(status) => {
                match clinic::audit_event(
                    state.clinic.as_ref(),
                    actor,
                    AuditAction::JobCreated,
                    Some((AuditObject::Job, status.job_id.0.clone())),
                    AuditOutcome::Success,
                )
                .await
                {
                    Ok(()) => Ok(status),
                    Err(error) => {
                        let id = status.job_id;
                        queue_call(state.queue, move |queue| queue.cancel_and_delete(&id)).await?;
                        Err(error)
                    }
                }
            }
            Err(error) => Err(error),
        };
        if result.is_err()
            && let (Some(link), Some(binding)) = (&state.link, binding)
        {
            link.unmark_bound(binding).await?;
        }
        result
    })
    .await
    .map_err(|_| QueueError::Storage)??;
    accepted_job(status)
}

pub(crate) async fn require_job_license(state: &AppState) -> Result<(), ApiError> {
    if let Some(license) = &state.license {
        let status = license.status().await.map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "İç hata.",
                false,
            )
        })?;
        if !matches!(
            status,
            naso_license::LicenseState::Disabled | naso_license::LicenseState::Valid(_)
        ) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "Lisans geçerli değil.",
                false,
            ));
        }
    }
    Ok(())
}

pub(crate) fn accepted_job(status: JobStatusResponse) -> Result<Response, ApiError> {
    let location =
        HeaderValue::from_str(&format!("/v1/jobs/{}", status.job_id.0)).map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "İç hata.",
                false,
            )
        })?;
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(status),
    )
        .into_response())
}

async fn job_status(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<JobStatusResponse>, ApiError> {
    let Path(job_id) = path?;
    Ok(Json(
        queue_call(state.queue, move |queue| queue.status(&JobId(job_id))).await?,
    ))
}

async fn cancel_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<JobStatusResponse>, ApiError> {
    let Path(job_id) = path?;
    Ok(Json(
        queue_call(state.queue, move |queue| {
            queue.request_cancel(&JobId(job_id))
        })
        .await?,
    ))
}

async fn job_glb(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(job_id) = path?;
    let bytes = queue_call(state.queue, move |queue| queue.result_glb(&JobId(job_id))).await?;
    Ok((
        [(header::CONTENT_TYPE, "model/gltf-binary")],
        Bytes::from_owner(bytes),
    )
        .into_response())
}

/// İşin kaydedilmiş girdi doğrulama raporunu döndürür.
async fn job_validation(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<CaptureValidation>, ApiError> {
    let Path(job_id) = path?;
    Ok(Json(
        queue_call(state.queue, move |queue| queue.validation(&JobId(job_id))).await?,
    ))
}

async fn job_events(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Path(job_id) = path?;
    let job_id = JobId(job_id);
    let id = job_id.clone();
    let subscription =
        queue_call(Arc::clone(&state.queue), move |queue| queue.subscribe(&id)).await?;
    if headers.contains_key("last-event-id") && sse::terminal(subscription.snapshot.state) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(sse::response(state.queue, job_id, subscription))
}

pub(crate) async fn queue_call<T: Send + 'static>(
    queue: Arc<dyn JobQueue>,
    call: impl FnOnce(&dyn JobQueue) -> Result<T, QueueError> + Send + 'static,
) -> Result<T, ApiError> {
    Ok(tokio::task::spawn_blocking(move || call(queue.as_ref()))
        .await
        .map_err(|_| QueueError::Storage)??)
}

/// Bulunamayan veya koltuğa kapalı işlem için ortak JSON yanıtı.
pub(crate) async fn unknown_route() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "Yol bulunamadı.",
        false,
    )
}

async fn unsupported_method() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        ErrorCode::InvalidInput,
        "Bu yol bu yöntemi desteklemiyor.",
        false,
    )
}

/// Bütün API yanıtlarına ortak güvenlik başlıklarını ekler.
pub(crate) async fn common_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}
