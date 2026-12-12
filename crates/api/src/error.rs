use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection, rejection::PathRejection},
    http::{HeaderValue, StatusCode, header::RETRY_AFTER},
    response::{IntoResponse, Response},
};
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_queue::QueueError;
use serde::de::DeserializeOwned;

/// HTTP durumunu ve güvenli hata gövdesini birlikte taşır.
pub(crate) struct ApiError {
    status: StatusCode,
    info: ErrorInfo,
    retry_after: Option<u32>,
}

impl ApiError {
    pub(crate) fn new(
        status: StatusCode,
        code: ErrorCode,
        message: &'static str,
        retryable: bool,
    ) -> Self {
        Self {
            status,
            info: ErrorInfo {
                code,
                message: message.into(),
                stage: None,
                file_id: None,
                view: None,
                retryable,
            },
            retry_after: None,
        }
    }

    fn unavailable(message: &'static str) -> Self {
        let mut error = Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::Internal,
            message,
            true,
        );
        error.retry_after = Some(5);
        error
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(self.info)).into_response();
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

impl From<QueueError> for ApiError {
    fn from(error: QueueError) -> Self {
        match error {
            QueueError::NotFound => Self::new(
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "İş bulunamadı.",
                false,
            ),
            QueueError::InvalidRequest(_) => Self::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidInput,
                "Geçersiz iş isteği.",
                false,
            ),
            QueueError::InvalidState { .. } => Self::new(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "İşin durumu bu işleme izin vermiyor.",
                false,
            ),
            QueueError::ResultNotReady => Self::new(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "İş sonucu henüz hazır değil.",
                true,
            ),
            QueueError::Full => Self::unavailable("Kuyruk dolu, biraz sonra yeniden deneyin."),
            QueueError::Storage => {
                Self::unavailable("İş deposuna erişilemedi, biraz sonra yeniden deneyin.")
            }
        }
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        let (status, message) = match rejection.status() {
            StatusCode::PAYLOAD_TOO_LARGE => {
                (StatusCode::PAYLOAD_TOO_LARGE, "İstek gövdesi çok büyük.")
            }
            StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "İçerik türü application/json olmalı.",
            ),
            _ => (StatusCode::BAD_REQUEST, "Geçersiz istek gövdesi."),
        };
        Self::new(status, ErrorCode::InvalidInput, message, false)
    }
}

impl From<PathRejection> for ApiError {
    fn from(_: PathRejection) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Geçersiz yol parametresi.",
            false,
        )
    }
}

/// JSON çıkarma hatalarını ortak hata sözleşmesine dönüştürür.
pub(crate) struct ApiJson<T>(pub(crate) T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(request, state).await?;
        Ok(Self(value))
    }
}
