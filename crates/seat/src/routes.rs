//! Yalnız loopback kabuğuna açık eşleştirme ve durum rotaları.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use naso_contracts::{ErrorCode, ErrorInfo};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::{Offer, SeatError, SeatPlatform, SeatRecord, SeatStatus, app::Shared, client};

/// Eşleştirme rotalarını ortak durumla tamamlar.
pub(crate) fn local(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/seat/v1/status", get(status))
        .route(
            "/seat/v1/pair",
            post(pair).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/seat/v1/forget", post(forget))
        .with_state(shared)
}

#[derive(Serialize)]
struct StatusBody {
    status: SeatStatus,
    device_name: Option<String>,
    server_id: Option<String>,
}

fn status_body(shared: &Shared) -> StatusBody {
    let record = shared.record_guard();
    StatusBody {
        status: *shared.status.borrow(),
        device_name: record.as_ref().map(|record| record.device_name.clone()),
        server_id: record.as_ref().map(|record| record.server_id.clone()),
    }
}

async fn status(State(shared): State<Arc<Shared>>) -> Json<StatusBody> {
    Json(status_body(&shared))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBody {
    uri: String,
    device_name: String,
}

impl Drop for PairBody {
    fn drop(&mut self) {
        self.uri.zeroize();
        self.device_name.zeroize();
    }
}

async fn pair(
    State(shared): State<Arc<Shared>>,
    body: Result<Json<PairBody>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(body) => body,
        Err(error) => {
            let status = if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return failure(
                status,
                ErrorCode::InvalidInput,
                "İstek gövdesi geçersiz.",
                false,
            );
        }
    };
    let _pair = shared.pair_lock.lock().await;
    if shared.snapshot().is_some() {
        return failure(
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            "Koltuk zaten eşleşmiş; önce eşleşmeyi kaldırın.",
            false,
        );
    }
    let offer = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|now| Offer::parse(&body.uri, now.as_secs()).ok());
    let Some(offer) = offer else {
        return failure(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Eşleştirme bağlantısı geçersiz ya da süresi dolmuş.",
            false,
        );
    };
    let paired = match client::pair(
        &offer,
        &body.device_name,
        SeatPlatform::current(),
        shared.timeouts,
    )
    .await
    {
        Ok(paired) => paired,
        Err(error) => return pair_failure(&error),
    };
    {
        let mut current = shared.record_guard();
        if paired.record.save(&shared.store).is_err() {
            return store_failure();
        }
        *current = Some(paired.record);
        shared.set_status(SeatStatus::Pending);
    }
    shared.wake.notify_one();
    Json(status_body(&shared)).into_response()
}

async fn forget(State(shared): State<Arc<Shared>>) -> Response {
    let _pair = shared.pair_lock.lock().await;
    {
        let mut current = shared.record_guard();
        if SeatRecord::forget(&shared.store).is_err() {
            return store_failure();
        }
        *current = None;
        shared.set_status(SeatStatus::Unpaired);
    }
    shared.wake.notify_one();
    StatusCode::NO_CONTENT.into_response()
}

fn pair_failure(error: &SeatError) -> Response {
    let (status, code, message, retryable) = match error {
        SeatError::InvalidName => (
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Cihaz adı 1–64 karakter olmalı.",
            false,
        ),
        SeatError::CodeRejected => (
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "Eşleştirme kodu kabul edilmedi; ana bilgisayarda yeni bir koltuk eşleştirmesi başlatın.",
            false,
        ),
        SeatError::RateLimited => (
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::InvalidInput,
            "Çok fazla deneme yapıldı; daha sonra yeniden deneyin.",
            true,
        ),
        SeatError::SeatLimit => (
            StatusCode::CONFLICT,
            ErrorCode::Conflict,
            "Koltuk sınırına ulaşıldı.",
            false,
        ),
        SeatError::IdentityChanged => (
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "Ana bilgisayarın kimliği bağlantıdaki parmak iziyle uyuşmuyor.",
            false,
        ),
        SeatError::Unreachable => (
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Internal,
            "Ana bilgisayara ulaşılamıyor.",
            true,
        ),
        _ => (
            StatusCode::BAD_GATEWAY,
            ErrorCode::Internal,
            "Ana bilgisayarın yanıtı geçersiz.",
            false,
        ),
    };
    let mut response = failure(status, code, message, retryable);
    if status == StatusCode::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    response
}

fn store_failure() -> Response {
    failure(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::Internal,
        "Koltuk kaydı güncellenemedi.",
        false,
    )
}

/// Bilinmeyen yerel yollar için ayrıntısız sözleşme hatası döndürür.
pub(crate) async fn not_found() -> Response {
    failure(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "Yol bulunamadı.",
        false,
    )
}

fn failure(status: StatusCode, code: ErrorCode, message: &str, retryable: bool) -> Response {
    (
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
        .into_response()
}
