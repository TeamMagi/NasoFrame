use axum::{
    Json,
    extract::{FromRequest, Request, rejection::JsonRejection, rejection::PathRejection},
    http::{
        HeaderValue, StatusCode,
        header::{RETRY_AFTER, WWW_AUTHENTICATE},
    },
    response::{IntoResponse, Response},
};
use naso_auth::AuthError;
use naso_contracts::{ErrorCode, ErrorInfo};
use naso_queue::QueueError;
use serde::de::DeserializeOwned;

/// Kullanıcı oturumu 401'lerinin `WWW-Authenticate` değeri; kabuk belirteci `Bearer` kullanır.
const SESSION_CHALLENGE: &str = "NasoFrame-Session";

/// HTTP durumunu ve güvenli hata gövdesini birlikte taşır.
pub(crate) struct ApiError {
    status: StatusCode,
    info: ErrorInfo,
    retry_after: Option<u32>,
    challenge: Option<&'static str>,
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
            challenge: None,
        }
    }

    /// Kullanıcı oturumu ya da giriş bilgisi için 401.
    pub(crate) fn unauthorized(code: ErrorCode, message: &'static str) -> Self {
        let mut error = Self::new(StatusCode::UNAUTHORIZED, code, message, false);
        error.challenge = Some(SESSION_CHALLENGE);
        error
    }

    pub(crate) fn unavailable(message: &'static str) -> Self {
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
        if let Some(challenge) = self.challenge {
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
        }
        response
    }
}

impl From<naso_license::ManagerError> for ApiError {
    fn from(error: naso_license::ManagerError) -> Self {
        use naso_license::ManagerError;
        let (status, code, message, retryable) = match error {
            ManagerError::Storage
            | ManagerError::InvalidRecord
            | ManagerError::InvalidServerKey
            | ManagerError::RandomUnavailable => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "İç hata.",
                false,
            ),
            ManagerError::Transport | ManagerError::Http(500..=599) => {
                return Self::unavailable(
                    "Lisans sunucusuna erişilemedi, biraz sonra yeniden deneyin.",
                );
            }
            ManagerError::Http(429) => (
                StatusCode::TOO_MANY_REQUESTS,
                ErrorCode::Internal,
                "Çok fazla lisans isteği; biraz sonra yeniden deneyin.",
                true,
            ),
            ManagerError::Http(404) => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "Lisans anahtarı bulunamadı.",
                false,
            ),
            ManagerError::Http(403)
            | ManagerError::ModelKeyDenied
            | ManagerError::ModelKeyUnavailable => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "Lisans reddedildi (iptal edilmiş ya da süresi dolmuş).",
                false,
            ),
            ManagerError::Http(409) => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Koltuk sınırı dolu.",
                false,
            ),
            ManagerError::Http(425) => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Aynı istek az önce işlendi; birkaç saniye sonra yeniden deneyin.",
                true,
            ),
            ManagerError::AlreadyActive => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Etkin lisans var; değiştirmek için önce bırakın.",
                false,
            ),
            ManagerError::Http(_) | ManagerError::InvalidResponse => (
                StatusCode::BAD_GATEWAY,
                ErrorCode::Internal,
                "Lisans sunucusu isteği reddetti; bilgisayar saatini denetleyin.",
                false,
            ),
            ManagerError::TokenRejected(_) => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Lisans belirteci kabul edilmedi; bilgisayar saatini denetleyin.",
                false,
            ),
            ManagerError::Missing => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Etkin lisans yok.",
                false,
            ),
        };
        let mut error = Self::new(status, code, message, retryable);
        if retryable {
            error.retry_after = Some(5);
        }
        error
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        let (status, code, message) = match error {
            AuthError::Unauthorized => {
                return Self::unauthorized(ErrorCode::Unauthorized, "Oturum açmanız gerekiyor.");
            }
            AuthError::SecondFactorRequired => {
                return Self::unauthorized(
                    ErrorCode::SecondFactorRequired,
                    "İkinci doğrulama kodu gerekli.",
                );
            }
            AuthError::Forbidden => (
                StatusCode::FORBIDDEN,
                ErrorCode::Forbidden,
                "Bu işlem için yetkiniz yok.",
            ),
            AuthError::InvalidInput => (
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidInput,
                "Geçersiz kullanıcı bilgisi.",
            ),
            AuthError::Conflict => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "İşlem mevcut kullanıcı durumuyla çelişiyor.",
            ),
            AuthError::LastAdmin => (
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Son etkin yönetici kaldırılamaz.",
            ),
            AuthError::NotFound => (
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "Kullanıcı bulunamadı.",
            ),
            error @ (AuthError::Crypto | AuthError::Store(_)) => {
                // `AuthError` iletileri parola, belirteç, yol ya da kayıt içeriği taşımaz.
                tracing::error!(%error, "kimlik doğrulama işlemi tamamlanamadı");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ErrorCode::Internal,
                    "İç hata.",
                )
            }
        };
        Self::new(status, code, message, false)
    }
}

impl From<naso_link::LinkError> for ApiError {
    fn from(error: naso_link::LinkError) -> Self {
        use naso_link::LinkError;
        match error {
            LinkError::SeatLimit => Self::new(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "Koltuk sınırına ulaşıldı.",
                false,
            ),
            LinkError::Conflict => Self::new(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "İşe bağlı yükleme silinemez ya da yükleme artık kullanılamıyor.",
                false,
            ),
            LinkError::NotFound => Self::new(
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "Cihaz kaydı bulunamadı.",
                false,
            ),
            LinkError::Closed | LinkError::Io(_) | LinkError::Store(_) => {
                Self::unavailable("Cihaz servisine erişilemedi, biraz sonra yeniden deneyin.")
            }
            LinkError::Crypto | LinkError::InvalidConfig => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "İç hata.",
                false,
            ),
        }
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

#[cfg(test)]
mod tests {
    use naso_store::StoreError;

    use super::*;

    #[test]
    fn link_errors_use_safe_statuses_without_underlying_details() {
        use naso_link::LinkError;
        for (error, status, retryable) in [
            (LinkError::Conflict, StatusCode::CONFLICT, false),
            (LinkError::SeatLimit, StatusCode::CONFLICT, false),
            (LinkError::NotFound, StatusCode::NOT_FOUND, false),
            (LinkError::Closed, StatusCode::SERVICE_UNAVAILABLE, true),
            (
                LinkError::Io(std::io::Error::other("gizli-yol")),
                StatusCode::SERVICE_UNAVAILABLE,
                true,
            ),
            (
                LinkError::Store(StoreError::Authentication),
                StatusCode::SERVICE_UNAVAILABLE,
                true,
            ),
            (LinkError::Crypto, StatusCode::INTERNAL_SERVER_ERROR, false),
            (
                LinkError::InvalidConfig,
                StatusCode::INTERNAL_SERVER_ERROR,
                false,
            ),
        ] {
            let error = ApiError::from(error);
            assert_eq!(error.status, status);
            assert_eq!(error.info.retryable, retryable);
            assert!(!error.info.message.contains("gizli-yol"));
            assert_eq!(error.retry_after, retryable.then_some(5));
        }
    }

    #[test]
    fn auth_store_failures_are_internal_and_reveal_nothing() {
        for error in [
            AuthError::Crypto,
            AuthError::Store(StoreError::Authentication),
            AuthError::Store(StoreError::Io(std::io::ErrorKind::PermissionDenied)),
        ] {
            let error = ApiError::from(error);
            assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(error.info.code, ErrorCode::Internal);
            assert_eq!(error.info.message, "İç hata.");
            assert!(!error.info.retryable);
            assert!(error.challenge.is_none());
        }
    }
}
