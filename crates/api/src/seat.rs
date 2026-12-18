//! Koltuk API izin listesi ve yükleme uçlarının cihaza bağlı oturum denetimi.

use std::{future::Future, pin::Pin, sync::Arc};

use axum::{
    Extension, Router,
    extract::{DefaultBodyLimit, MatchedPath, Request},
    http::HeaderMap,
    middleware::{Next, from_fn, map_response},
    response::{IntoResponse, Response},
};
use naso_auth::{AuthError, Permission};
use naso_link::{SessionGate, SessionVerdict};

use crate::{
    AppState,
    access::{Accounts, Actor, session_token},
    routes::{MAX_BODY_BYTES, app_routes, common_headers, unknown_route},
    security::access_log,
};

/// Koltuk HTTP yüzeyi kurulurken oluşan hata.
#[derive(Debug, thiserror::Error)]
pub enum SeatSurfaceError {
    /// Koltuk yüzeyi kurulum muafiyeti olmayan kullanıcı yönetimi ister.
    #[error("Koltuk yüzeyi için kullanıcı yönetimi gerekir.")]
    AccountsRequired,
}

/// Cihaza bağlı oturumlarla, yalnız izin verilen işlemleri sunan koltuk yönlendiricisi.
/// Cihaz belirteci, Host ve Origin doğrulaması naso-link geçidinin sorumluluğundadır;
/// bu yüzey kabuk belirteci, yerel Host/Origin denetimi veya CORS katmanı eklemez.
pub fn seat_router(state: AppState) -> Result<Router, SeatSurfaceError> {
    let accounts = state
        .accounts
        .as_ref()
        .ok_or(SeatSurfaceError::AccountsRequired)?
        .without_setup();
    Ok(app_routes(&state, Some(&accounts))
        .layer(Extension(Actor::default()))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(from_fn(seat_policy))
        .layer(from_fn(access_log))
        .layer(map_response(common_headers))
        .with_state(state))
}

const SEAT_ALLOWED: &[(&str, &str)] = &[
    ("GET", "/v1/health"),
    ("GET", "/v1/auth/status"),
    ("POST", "/v1/auth/login"),
    ("POST", "/v1/auth/logout"),
    ("GET", "/v1/auth/me"),
    ("POST", "/v1/auth/password"),
    ("POST", "/v1/auth/totp/begin"),
    ("POST", "/v1/auth/totp/confirm"),
    ("POST", "/v1/auth/totp/disable"),
    ("POST", "/v1/jobs"),
    ("GET", "/v1/jobs/{job_id}"),
    ("GET", "/v1/jobs/{job_id}/events"),
    ("GET", "/v1/jobs/{job_id}/glb"),
    ("GET", "/v1/jobs/{job_id}/validation"),
    ("POST", "/v1/jobs/{job_id}/cancel"),
    ("GET", "/v1/patients"),
    ("POST", "/v1/patients"),
    ("GET", "/v1/patients/{id}"),
    ("PUT", "/v1/patients/{id}"),
    ("GET", "/v1/patients/{id}/consent"),
    ("POST", "/v1/patients/{id}/consent"),
    ("DELETE", "/v1/patients/{id}/consent"),
    ("GET", "/v1/patients/{id}/sessions"),
    ("POST", "/v1/patients/{id}/sessions"),
    ("GET", "/v1/sessions/{id}"),
    ("POST", "/v1/sessions/{id}/media"),
    ("POST", "/v1/sessions/{id}/jobs"),
    ("GET", "/v1/audit"),
    ("GET", "/v1/link/uploads"),
    ("GET", "/v1/license"),
];

// Kullanıcı yönetimi, kalıcı imha, arşiv dışa aktarma ve cihaz/lisans yönetimi,
// çalınmış yönetici oturumunu kalıcı hesaba, toplu veri kaybına veya koltuğun
// diskine hasta arşivi yazmaya çevirebilir; bu işlemler yalnız ana bilgisayardadır.
#[cfg(test)]
const HOST_ONLY: &[(&str, &str)] = &[
    ("POST", "/v1/auth/setup"),
    ("GET", "/v1/users"),
    ("POST", "/v1/users"),
    ("PATCH", "/v1/users/{id}"),
    ("DELETE", "/v1/users/{id}"),
    ("POST", "/v1/users/{id}/password"),
    ("POST", "/v1/users/{id}/totp/reset"),
    ("DELETE", "/v1/patients/{id}"),
    ("GET", "/v1/patients/{id}/export"),
    ("POST", "/v1/link/pairings"),
    ("GET", "/v1/link/devices"),
    ("POST", "/v1/link/devices/{id}/approve"),
    ("DELETE", "/v1/link/devices/{id}"),
    ("DELETE", "/v1/link/uploads/{id}"),
    ("POST", "/v1/license/activate"),
    ("POST", "/v1/license/refresh"),
    ("POST", "/v1/license/deactivate"),
];

async fn seat_policy(request: Request, next: Next) -> Response {
    // Router::layer yönlendirmeden sonra çalışır; ham yol yerine eşleşen şablon kullanılır.
    let allowed = request
        .extensions()
        .get::<naso_link::SeatDevice>()
        .is_some()
        && request
            .extensions()
            .get::<MatchedPath>()
            .is_some_and(|path| SEAT_ALLOWED.contains(&(request.method().as_str(), path.as_str())));
    if !allowed {
        return unknown_route().await.into_response();
    }
    next.run(request).await
}

struct SeatGate {
    accounts: Accounts,
}

impl AppState {
    /// Koltuk yükleme uçları için cihaza bağlı oturum kapısını verir.
    /// Kimlik servisi kurulmamışsa kapı üretmez.
    pub fn seat_session_gate(&self) -> Option<Arc<dyn SessionGate>> {
        self.accounts.as_ref().map(|accounts| {
            Arc::new(SeatGate {
                accounts: accounts.without_setup(),
            }) as Arc<dyn SessionGate>
        })
    }
}

impl SessionGate for SeatGate {
    fn permit<'a>(
        &'a self,
        device_id: &'a str,
        headers: &'a HeaderMap,
    ) -> Pin<Box<dyn Future<Output = SessionVerdict> + Send + 'a>> {
        Box::pin(async move {
            let Some(token) = session_token(headers) else {
                return SessionVerdict::NoSession;
            };
            let device = device_id.to_owned();
            match self
                .accounts
                .call(move |service| {
                    service.session_matches_device(&token, Some(&device))?;
                    service
                        .authorize(&token, Permission::ManagePatient)
                        .map(|_| ())
                })
                .await
            {
                Ok(()) => SessionVerdict::Allowed,
                Err(AuthError::Forbidden) => SessionVerdict::Forbidden,
                Err(_) => SessionVerdict::NoSession,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{HOST_ONLY, SEAT_ALLOWED};

    #[test]
    fn every_openapi_operation_has_exactly_one_surface_classification() {
        let document: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/api/openapi.json"
        )))
        .expect("OpenAPI belgesi geçerli JSON olmalı.");
        let mut documented = BTreeSet::new();
        for (path, item) in document["paths"].as_object().unwrap() {
            for method in item.as_object().unwrap().keys() {
                if matches!(
                    method.as_str(),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "trace"
                ) {
                    documented.insert((method.to_ascii_uppercase(), path.clone()));
                }
            }
        }
        let mut classified = BTreeSet::new();
        for &(method, path) in SEAT_ALLOWED.iter().chain(HOST_ONLY) {
            assert!(
                classified.insert((method.to_owned(), path.to_owned())),
                "İşlem listelerde yalnız bir kez bulunmalı: {method} {path}"
            );
        }
        assert_eq!(classified, documented, "Her işlem tam bir yüzeye atanmalı.");
    }
}
