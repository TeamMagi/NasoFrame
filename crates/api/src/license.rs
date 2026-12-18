//! Lisans yöneticisinin bloklayan çağrılarını ve sır içermeyen HTTP görünümünü sunar.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::State,
    routing::{MethodRouter, get, post},
};
use naso_auth::Permission;
use naso_contracts::PackageIdentity;
use naso_license::{
    LicenseKey, LicenseManager, LicenseState, LicenseStorage, LicenseTransport, ManagerError,
    ModelKeyLease,
};
use serde::{Deserialize, Deserializer, Serialize};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use crate::{
    AppState,
    access::{Access, Accounts, gate},
    error::{ApiError, ApiJson},
};

/// Bloklayan lisans yönetimi; çağrılar engelleyici iş parçacığında yapılmalıdır.
pub trait LicenseControl: Send {
    /// Verilen Unix saniyesinde yerel lisans durumunu değerlendirir.
    fn status(&mut self, now: i64) -> Result<LicenseState, ManagerError>;
    /// Anahtarı verilen kurulumda etkinleştirir.
    fn activate(&mut self, key: LicenseKey, now: i64) -> Result<LicenseState, ManagerError>;
    /// Mevcut lisansın çevrimdışı kullanım süresini yeniler.
    fn refresh(&mut self, now: i64) -> Result<LicenseState, ManagerError>;
    /// Kurulumun lisans koltuğunu bırakır.
    fn deactivate(&mut self, now: i64) -> Result<LicenseState, ManagerError>;
    /// Yerel kayıttan süreli model anahtarı kiralar; varsayılan uygulama kapalıdır.
    fn model_key(
        &mut self,
        _id: &PackageIdentity,
        _now: i64,
    ) -> Result<ModelKeyLease, ManagerError> {
        Err(ManagerError::ModelKeyUnavailable)
    }
    /// Verilen paketlerin model anahtarı yetkisini sunucudan yeniler.
    fn refresh_model_keys(
        &mut self,
        _ids: &[PackageIdentity],
        _now: i64,
    ) -> Result<(), ManagerError> {
        Err(ManagerError::ModelKeyUnavailable)
    }
}

impl<S, T> LicenseControl for LicenseManager<S, T>
where
    S: LicenseStorage + Send,
    T: LicenseTransport + Send,
{
    fn status(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        LicenseManager::status(self, now)
    }
    fn activate(&mut self, key: LicenseKey, now: i64) -> Result<LicenseState, ManagerError> {
        LicenseManager::activate(self, key, now)
    }
    fn refresh(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        LicenseManager::refresh(self, now)
    }
    fn deactivate(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        LicenseManager::deactivate(self, now)
    }
    fn model_key(&mut self, id: &PackageIdentity, now: i64) -> Result<ModelKeyLease, ManagerError> {
        LicenseManager::model_key(self, id, now)
    }
    fn refresh_model_keys(
        &mut self,
        ids: &[PackageIdentity],
        now: i64,
    ) -> Result<(), ManagerError> {
        LicenseManager::refresh_model_keys(self, ids, now)
    }
}

/// Lisans yöneticisini sırayla ve engelleyici iş parçacığında çalıştıran ortak tutamaç.
#[derive(Clone)]
pub struct LicenseHandle(Arc<Mutex<Box<dyn LicenseControl>>>);

impl LicenseHandle {
    /// Bloklayan yöneticinin sahipliğini alır.
    pub fn new(control: impl LicenseControl + 'static) -> Self {
        Self(Arc::new(Mutex::new(Box::new(control))))
    }

    /// Sistem saatine göre lisans durumunu döndürür.
    pub async fn status(&self) -> Result<LicenseState, ManagerError> {
        self.call(|control, now| control.status(now)).await
    }

    /// Anahtarı sistem saatine göre etkinleştirir; sır kalıcı olarak tutulmaz.
    pub async fn activate(&self, key: LicenseKey) -> Result<LicenseState, ManagerError> {
        self.call(move |control, now| control.activate(key, now))
            .await
    }

    /// Lisansı sistem saatine göre yeniler.
    pub async fn refresh(&self) -> Result<LicenseState, ManagerError> {
        self.call(|control, now| control.refresh(now)).await
    }

    /// Kurulumun koltuğunu sistem saatine göre bırakır.
    pub async fn deactivate(&self) -> Result<LicenseState, ManagerError> {
        self.call(|control, now| control.deactivate(now)).await
    }

    /// Önce yerel yetkiyi kullanır; anahtar yoksa yalnız bir kez yenilemeyi dener.
    /// Lisans retleri aynen korunur; diğer yenileme hataları sır içermeyen yokluk olur.
    pub async fn model_key(&self, id: PackageIdentity) -> Result<ModelKeyLease, ManagerError> {
        self.call_with(move |control, now| match control.model_key(&id, now) {
            Err(ManagerError::ModelKeyUnavailable) => {
                match control.refresh_model_keys(std::slice::from_ref(&id), now) {
                    Ok(()) => control.model_key(&id, now),
                    Err(
                        error @ (ManagerError::ModelKeyDenied
                        | ManagerError::Missing
                        | ManagerError::TokenRejected(_)),
                    ) => Err(error),
                    Err(_) => Err(ManagerError::ModelKeyUnavailable),
                }
            }
            result => result,
        })
        .await
    }

    async fn call(
        &self,
        operation: impl FnOnce(&mut dyn LicenseControl, i64) -> Result<LicenseState, ManagerError>
        + Send
        + 'static,
    ) -> Result<LicenseState, ManagerError> {
        self.call_with(operation).await
    }

    async fn call_with<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut dyn LicenseControl, i64) -> Result<T, ManagerError> + Send + 'static,
    ) -> Result<T, ManagerError> {
        let mut control = Arc::clone(&self.0).lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| ManagerError::InvalidRecord)?
                .as_secs();
            let now = i64::try_from(seconds).map_err(|_| ManagerError::InvalidRecord)?;
            operation(control.as_mut(), now)
        })
        .await
        .map_err(|_| ManagerError::Storage)?
    }
}

pub(crate) fn routes(accounts: Option<&Accounts>, enabled: bool) -> Router<AppState> {
    let protect = |route: MethodRouter<AppState>, permission| match accounts {
        Some(accounts) => gate(route, accounts, Access::AfterSetup(permission)),
        None => route,
    };
    let mut app = Router::new().route("/v1/license", protect(get(status), Permission::ViewJob));
    if enabled {
        app = app
            .route(
                "/v1/license/activate",
                protect(post(activate), Permission::ManageLicense),
            )
            .route(
                "/v1/license/refresh",
                protect(post(refresh), Permission::ManageLicense),
            )
            .route(
                "/v1/license/deactivate",
                protect(post(deactivate), Permission::ManageLicense),
            );
    }
    app
}

// Yalnız Valid varyantı klinik alanlarını taşır; belirteç doğrudan serileştirilmez.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum LicenseResponse {
    Disabled,
    Missing,
    Valid {
        clinic_name: String,
        seats: u32,
        expires_at: i64,
        offline_until: i64,
    },
    Expired,
    OfflineTooLong,
    ClockRolledBack,
    WrongInstall,
    Invalid,
}

impl From<LicenseState> for LicenseResponse {
    fn from(state: LicenseState) -> Self {
        match state {
            LicenseState::Disabled => Self::Disabled,
            LicenseState::Missing => Self::Missing,
            LicenseState::Valid(claims) => Self::Valid {
                clinic_name: claims.clinic_name,
                seats: claims.seats,
                expires_at: claims.expires_at,
                offline_until: claims.offline_until,
            },
            LicenseState::Expired => Self::Expired,
            LicenseState::OfflineTooLong => Self::OfflineTooLong,
            LicenseState::ClockRolledBack => Self::ClockRolledBack,
            LicenseState::WrongInstall => Self::WrongInstall,
            LicenseState::Invalid => Self::Invalid,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivateRequest {
    #[serde(deserialize_with = "deserialize_key")]
    license_key: LicenseKey,
}

fn deserialize_key<'de, D: Deserializer<'de>>(deserializer: D) -> Result<LicenseKey, D::Error> {
    let text = Zeroizing::new(String::deserialize(deserializer)?);
    text.parse().map_err(serde::de::Error::custom)
}

fn handle(state: &AppState) -> Result<&LicenseHandle, ApiError> {
    state
        .license
        .as_ref()
        .ok_or_else(|| ManagerError::Missing.into())
}

async fn status(State(state): State<AppState>) -> Result<Json<LicenseResponse>, ApiError> {
    let state = match &state.license {
        Some(handle) => handle.status().await?,
        None => LicenseState::Disabled,
    };
    Ok(Json(state.into()))
}

async fn activate(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<ActivateRequest>,
) -> Result<Json<LicenseResponse>, ApiError> {
    Ok(Json(
        handle(&state)?.activate(request.license_key).await?.into(),
    ))
}

async fn refresh(State(state): State<AppState>) -> Result<Json<LicenseResponse>, ApiError> {
    Ok(Json(handle(&state)?.refresh().await?.into()))
}

async fn deactivate(State(state): State<AppState>) -> Result<Json<LicenseResponse>, ApiError> {
    Ok(Json(handle(&state)?.deactivate().await?.into()))
}
