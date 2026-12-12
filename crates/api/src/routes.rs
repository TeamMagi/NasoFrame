use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::PathRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::map_response,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use naso_contracts::{ErrorCode, JOB_SCHEMA_VERSION, JobId, JobRequest, JobStatusResponse};
use naso_queue::JobQueue;
use serde::Serialize;

use crate::{
    error::{ApiError, ApiJson},
    sse,
};

/// HTTP API sürümü (yol önekindeki `/v1`).
pub const API_VERSION: u32 = 1;
/// İstek gövdesi üst sınırı: 1 MiB.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// Yolların paylaştığı durum.
#[derive(Clone)]
pub struct AppState {
    queue: Arc<dyn JobQueue>,
}

impl AppState {
    /// İş kuyruğunun istemci yüzünü saran durum kurar.
    pub fn new(queue: Arc<dyn JobQueue>) -> Self {
        Self { queue }
    }
}

/// Bütün `/v1` yollarını kuran yönlendirici; durum içeride bağlıdır.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/jobs", post(create_job))
        .route("/v1/jobs/{job_id}", get(job_status))
        .route("/v1/jobs/{job_id}/events", get(job_events))
        .route("/v1/jobs/{job_id}/glb", get(job_glb))
        .route("/v1/jobs/{job_id}/cancel", post(cancel_job))
        .fallback(unknown_route)
        .method_not_allowed_fallback(unsupported_method)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(map_response(common_headers))
        .with_state(state)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    api_version: u32,
    schema_version: u32,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        api_version: API_VERSION,
        schema_version: JOB_SCHEMA_VERSION,
    })
}

async fn create_job(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<JobRequest>,
) -> Result<Response, ApiError> {
    let status = state.queue.submit(request)?;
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
    Ok(Json(state.queue.status(&JobId(job_id))?))
}

async fn cancel_job(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<JobStatusResponse>, ApiError> {
    let Path(job_id) = path?;
    Ok(Json(state.queue.request_cancel(&JobId(job_id))?))
}

async fn job_glb(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(job_id) = path?;
    let bytes = state.queue.result_glb(&JobId(job_id))?;
    Ok((
        [(header::CONTENT_TYPE, "model/gltf-binary")],
        bytes.to_vec(),
    )
        .into_response())
}

async fn job_events(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Path(job_id) = path?;
    let job_id = JobId(job_id);
    let subscription = state.queue.subscribe(&job_id)?;
    if headers.contains_key("last-event-id") && sse::terminal(subscription.snapshot.state) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(sse::response(state.queue, job_id, subscription))
}

async fn unknown_route() -> ApiError {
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

async fn common_headers(mut response: Response) -> Response {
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
