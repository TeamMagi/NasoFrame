//! Oturum belirteci doğrulaması ve değeri sızdırmayan kimlik denetimi.

use std::fmt;

use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use naso_contracts::ErrorCode;

use crate::{error::ApiError, security::log_path};

/// Değeri hata ve hata ayıklama çıktılarında gösterilmeyen oturum belirteci.
#[derive(Clone)]
pub struct SessionToken(String);

/// Oturum belirtecinin biçim doğrulama hatası; belirteç değerini taşımaz.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    /// Belirteç uzunluğu izin verilen bayt aralığının dışındadır.
    #[error("Oturum belirteci 32 ile 256 bayt arasında olmalı.")]
    InvalidLength,
    /// Belirteç izin verilmeyen karakter veya sonda olmayan eşittir içerir.
    #[error("Oturum belirteci geçersiz karakter içeriyor; eşittir yalnız sonda olabilir.")]
    InvalidCharacters,
}

impl SessionToken {
    /// 32–256 baytlık ASCII belirteci doğrular; eşittir yalnız sonda bulunabilir.
    pub fn new(value: &str) -> Result<Self, TokenError> {
        if !(32..=256).contains(&value.len()) {
            return Err(TokenError::InvalidLength);
        }
        let mut padding = false;
        for byte in value.bytes() {
            if byte == b'=' {
                padding = true;
            } else if padding
                || !(byte.is_ascii_alphanumeric()
                    || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/'))
            {
                return Err(TokenError::InvalidCharacters);
            }
        }
        Ok(Self(value.to_owned()))
    }

    fn matches(&self, candidate: &[u8]) -> bool {
        if self.0.len() != candidate.len() {
            return false;
        }
        let mut difference = 0_u8;
        for (expected, actual) in self.0.bytes().zip(candidate) {
            difference |= expected ^ actual;
        }
        std::hint::black_box(difference) == 0
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionToken(..)")
    }
}

/// Tek bir Bearer başlığını doğrular; ret günlüklerinde yalnız yöntem ve yol bulunur.
pub(crate) async fn require_token(
    State(token): State<SessionToken>,
    request: Request,
    next: Next,
) -> Response {
    let valid = {
        let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
        let value = values.next();
        values.next().is_none()
            && value.is_some_and(|value| {
                let bytes = value.as_bytes();
                bytes.len() >= 7
                    && bytes[..6].eq_ignore_ascii_case(b"Bearer")
                    && bytes[6] == b' '
                    && token.matches(&bytes[7..])
            })
    };
    if valid {
        return next.run(request).await;
    }
    let path = log_path(&request);
    tracing::warn!(reason = "kimlik", method = %request.method(), path = %path, "istek reddedildi");
    let mut response = ApiError::new(
        StatusCode::UNAUTHORIZED,
        ErrorCode::InvalidInput,
        "Oturum belirteci eksik ya da geçersiz.",
        false,
    )
    .into_response();
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}
