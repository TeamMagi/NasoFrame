use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use naso_contracts::{ErrorCode, ErrorInfo};

/// Telefon hizmetinin gizli değer içermeyen hata türü.
#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    /// Depoya erişilemedi.
    #[error("Telefon deposuna erişilemedi.")]
    Store(#[from] naso_store::StoreError),
    /// Ağ işlemi başarısız oldu.
    #[error("Telefon ağına erişilemedi.")]
    Io(#[from] std::io::Error),
    /// Anahtar veya sertifika işlemi başarısız oldu.
    #[error("Kriptografik işlem başarısız.")]
    Crypto,
    /// Yapılandırma geçersiz.
    #[error("Telefon yapılandırması geçersiz.")]
    InvalidConfig,
    /// Hizmet kapatılmış.
    #[error("Telefon hizmeti kapalı.")]
    Closed,
    /// Kayıt bulunamadı.
    #[error("Kayıt bulunamadı.")]
    NotFound,
    /// Yüklemenin durumu bu işleme izin vermiyor.
    #[error("Yükleme durumu işlemle çelişiyor.")]
    Conflict,
    /// Lisansın izin verdiği koltuk sayısına ulaşıldı.
    #[error("Koltuk sınırına ulaşıldı.")]
    SeatLimit,
}

/// Kullanıcı oturumu 401'lerinin `WWW-Authenticate` değeri (`naso-api` ile aynı sözleşme).
/// Cihaz belirteci 401'leri `Bearer` taşır; koltuk yalnız onu cihazın iptali sayar.
const SESSION_CHALLENGE: &str = "NasoFrame-Session";

/// Telefona dönen HTTP durumu ve sabit, gizli değer içermeyen mesaj.
pub(crate) struct HttpError {
    status: StatusCode,
    message: &'static str,
    retry_after: Option<&'static str>,
    /// 401'de `WWW-Authenticate` değeri; boşsa cihaz belirteci (`Bearer`) varsayılır.
    challenge: Option<&'static str>,
}

impl HttpError {
    pub(crate) const UNAUTHORIZED: Self =
        Self::new(StatusCode::UNAUTHORIZED, "Cihaz kimliği geçersiz.");
    /// Cihaz belirteci geçerli, kullanıcı oturumu yok ya da başka cihaza ait. Koltuğun
    /// yetkisini kaldıran bir durum değildir; `Bearer` ile karıştırılmamalıdır.
    pub(crate) const NO_SESSION: Self = Self {
        status: StatusCode::UNAUTHORIZED,
        message: "Kullanıcı oturumu gerekiyor.",
        retry_after: None,
        challenge: Some(SESSION_CHALLENGE),
    };
    pub(crate) const PENDING: Self = Self::new(StatusCode::FORBIDDEN, "Cihaz onayı gerekiyor.");
    pub(crate) const NOT_FOUND: Self = Self::new(StatusCode::NOT_FOUND, "Yol bulunamadı.");
    pub(crate) const TIMEOUT: Self =
        Self::new(StatusCode::REQUEST_TIMEOUT, "İstek zaman aşımına uğradı.");
    pub(crate) const RATE_LIMITED: Self = Self {
        status: StatusCode::TOO_MANY_REQUESTS,
        message: "Çok fazla deneme; biraz sonra yeniden deneyin.",
        retry_after: Some("60"),
        challenge: None,
    };
    /// Koltuğun eşzamanlı istek veya olay akışı bütçesi dolmuştur.
    pub(crate) const BUSY: Self = Self {
        status: StatusCode::TOO_MANY_REQUESTS,
        message: "Çok fazla eşzamanlı istek; kısa süre sonra yeniden deneyin.",
        retry_after: Some("1"),
        challenge: None,
    };

    pub(crate) const fn new(status: StatusCode, message: &'static str) -> Self {
        Self {
            status,
            message,
            retry_after: match status {
                StatusCode::TOO_MANY_REQUESTS => Some("60"),
                _ => None,
            },
            challenge: None,
        }
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let code = match self.status {
            StatusCode::NOT_FOUND => ErrorCode::NotFound,
            StatusCode::REQUEST_TIMEOUT => ErrorCode::Timeout,
            StatusCode::INTERNAL_SERVER_ERROR => ErrorCode::Internal,
            StatusCode::CONFLICT => ErrorCode::Conflict,
            _ => ErrorCode::InvalidInput,
        };
        let info = ErrorInfo {
            code,
            message: self.message.into(),
            stage: None,
            file_id: None,
            view: None,
            retryable: matches!(
                self.status,
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            ),
        };
        let mut response = (self.status, Json(info)).into_response();
        let extra = match self.status {
            StatusCode::UNAUTHORIZED => {
                Some((header::WWW_AUTHENTICATE, self.challenge.unwrap_or("Bearer")))
            }
            StatusCode::TOO_MANY_REQUESTS => {
                self.retry_after.map(|value| (header::RETRY_AFTER, value))
            }
            _ => None,
        };
        if let Some((name, value)) = extra {
            response
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
        response
    }
}

impl From<LinkError> for HttpError {
    fn from(error: LinkError) -> Self {
        if matches!(error, LinkError::SeatLimit) {
            return Self::new(StatusCode::CONFLICT, "Koltuk sınırına ulaşıldı.");
        }
        tracing::error!(%error, "telefon isteği işlenemedi");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Telefon işlemi başarısız.",
        )
    }
}
