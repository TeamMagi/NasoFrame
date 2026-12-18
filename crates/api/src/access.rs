//! Yerel kullanıcı oturumu (ADR 0016): paylaşılan kimlik servisi ve yol başına yetki denetimi.
//! Oturum belirteci günlüğe ve hata metnine yazılmaz.

use std::sync::Arc;

use axum::{
    extract::{FromRequestParts, Request, State},
    http::{HeaderMap, request::Parts},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use naso_auth::{AuthError, AuthService, Permission};
use tokio::sync::Mutex;

use crate::{error::ApiError, security::log_path};

/// Kullanıcı oturum belirtecinin istek başlığı; kabuk belirteci `Authorization` olarak kalır.
pub const SESSION_HEADER: &str = "x-nasoframe-session";

/// Kimlik servisinin API'deki sahibi.
#[derive(Clone)]
pub(crate) struct Accounts {
    service: Arc<Mutex<AuthService>>,
    allow_setup: bool,
}

impl Accounts {
    /// Kimlik servisini loopback kurulum moduna izin vererek paylaşır.
    pub(crate) fn new(service: AuthService) -> Self {
        Self {
            service: Arc::new(Mutex::new(service)),
            allow_setup: true,
        }
    }

    /// Aynı servisi kurulum izni olmadan paylaşır; koltuk yüzeyinde kurulum modu yoktur.
    pub(crate) fn without_setup(&self) -> Self {
        Self {
            service: Arc::clone(&self.service),
            allow_setup: false,
        }
    }

    /// İşlemi servisin tek sahibi olarak, engelleyici iş parçacığında çalıştırır: parola
    /// özeti CPU yoğundur ve depo dosya işlemi yapar. Sıra eşzamansız beklenir.
    pub(crate) async fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut AuthService) -> Result<T, AuthError> + Send + 'static,
    ) -> Result<T, AuthError> {
        let mut service = Arc::clone(&self.service).lock_owned().await;
        tokio::task::spawn_blocking(move || operation(&mut service))
            .await
            .unwrap_or(Err(AuthError::Crypto))
    }
}

/// Bir yolun kullanıcıdan istediği.
#[derive(Clone, Copy)]
pub(crate) enum Access {
    /// İş uçları: hiç kullanıcı yokken (kurulum modu) açık, sonrasında oturum ve izin ister.
    AfterSetup(Permission),
    /// Geçerli oturum ister.
    Session,
    /// Geçerli oturum ve izin ister.
    Permission(Permission),
}

/// Denetlenen isteğin kullanıcı kimliği; kullanıcı yönetimi yoksa veya kurulumda boştur.
#[derive(Clone, Default)]
pub(crate) struct Actor(pub(crate) Option<String>);

impl Access {
    fn check(
        self,
        service: &mut AuthService,
        session: Option<&str>,
        device: Option<&str>,
        allow_setup: bool,
    ) -> Result<Actor, AuthError> {
        if matches!(self, Self::AfterSetup(_)) && allow_setup && service.is_setup_mode()? {
            return Ok(Actor(None));
        }
        let session = session.ok_or(AuthError::Unauthorized)?;
        service.session_matches_device(session, device)?;
        match self {
            Self::Session => service.resolve(session),
            Self::AfterSetup(permission) | Self::Permission(permission) => {
                service.authorize(session, permission)
            }
        }
        .map(|user| Actor(Some(user.id)))
    }
}

/// Yolun işleyicilerini erişim kuralıyla sarar; denetim gövde okunmadan yapılır.
/// Desteklenmeyen yöntem yanıtı (405) sarılmaz.
pub(crate) fn gate<S: Clone + Send + Sync + 'static>(
    route: MethodRouter<S>,
    accounts: &Accounts,
    access: Access,
) -> MethodRouter<S> {
    route.route_layer(from_fn_with_state(
        (accounts.clone(), access),
        require_access,
    ))
}

/// Tek ve ASCII oturum başlığının değeri; yoksa, yinelenmişse ya da okunamıyorsa boş.
pub(crate) fn session_token(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(SESSION_HEADER).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok().map(str::to_owned)
}

/// Oturum belirtecini işleyiciye taşır; geçerliliği servis denetler.
pub(crate) struct Session(pub(crate) String);

/// İsteği gönderen koltuk cihazı; loopback isteklerinde boştur.
pub(crate) struct DeviceContext(pub(crate) Option<String>);

impl<S: Sync> FromRequestParts<S> for DeviceContext {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<naso_link::SeatDevice>()
                .map(|device| device.id().to_owned()),
        ))
    }
}

impl<S: Sync> FromRequestParts<S> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        session_token(&parts.headers)
            .map(Self)
            .ok_or_else(|| AuthError::Unauthorized.into())
    }
}

async fn require_access(
    State((accounts, access)): State<(Accounts, Access)>,
    mut request: Request,
    next: Next,
) -> Response {
    let session = session_token(request.headers());
    let device = request
        .extensions()
        .get::<naso_link::SeatDevice>()
        .map(|device| device.id().to_owned());
    let allow_setup = accounts.allow_setup;
    let checked = accounts
        .call(move |service| {
            access.check(service, session.as_deref(), device.as_deref(), allow_setup)
        })
        .await;
    let error = match checked {
        Ok(actor) => {
            request.extensions_mut().insert(actor);
            return next.run(request).await;
        }
        Err(error) => error,
    };
    let reason = match error {
        AuthError::Unauthorized => "oturum",
        AuthError::Forbidden => "yetki",
        _ => "kimlik deposu",
    };
    let path = log_path(&request);
    tracing::warn!(reason, method = %request.method(), path = %path, "istek reddedildi");
    ApiError::from(error).into_response()
}

#[cfg(test)]
mod tests {
    use naso_store::UserStore;

    use super::*;

    #[tokio::test]
    async fn disabling_setup_shares_service_and_requires_a_session() {
        let directory = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(directory.path(), &[41; 32]).unwrap();
        let accounts = Accounts::new(AuthService::new(store).unwrap());
        let seat = accounts.without_setup();
        assert!(Arc::ptr_eq(&accounts.service, &seat.service));
        let allow_setup = accounts.allow_setup;
        let local = accounts
            .call(move |service| {
                Access::AfterSetup(Permission::ManagePatient)
                    .check(service, None, None, allow_setup)
                    .map(|actor| actor.0)
            })
            .await
            .unwrap();
        assert!(local.is_none());
        let allow_setup = seat.allow_setup;
        let checked = seat
            .call(move |service| {
                Access::AfterSetup(Permission::ManagePatient)
                    .check(service, None, Some("seat-a"), allow_setup)
                    .map(|actor| actor.0)
            })
            .await;
        assert!(matches!(checked, Err(AuthError::Unauthorized)));
    }
}
