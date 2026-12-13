//! Hasta ve rıza uçları ile ortak klinik deposu işlemleri.

mod archive;
mod sessions;

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::StatusCode,
    routing::{MethodRouter, delete, get, post, put},
};
use naso_auth::Permission;
use naso_contracts::{
    AuditAction, AuditEntry, AuditObject, AuditOutcome, Consent, ErrorCode, PATIENT_SCHEMA_VERSION,
    Patient,
};
use naso_queue::QueueError;
use naso_store::{Cleanup, ClinicStore, FileStore, StoreError};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::{
    AppState,
    access::{Access, Accounts, Actor, gate},
    error::{ApiError, ApiJson},
    routes::queue_call,
};

pub(crate) struct Clinic {
    store: Arc<ClinicStore>,
    files: Arc<FileStore>,
    // Rıza, seans, yükleme ve iş deposunu kapsayan işlemleri sıralar.
    operations: Arc<Mutex<()>>,
}

impl AppState {
    /// Hasta ve seans uçlarını, işleme hattının kullandığı medya deposuyla açar.
    pub fn with_clinic(mut self, store: Arc<ClinicStore>, files: Arc<FileStore>) -> Self {
        self.clinic = Some(Arc::new(Clinic {
            store,
            files,
            operations: Arc::new(Mutex::new(())),
        }));
        self
    }

    /// İşçi başlamadan önce kesintiye uğramış iş kabullerini ve imhayı toparlar.
    pub async fn recover_clinic(&self) {
        if let Some(clinic) = &self.clinic {
            let _operation = clinic.operations.lock().await;
            if recover(self, clinic).await.is_err() {
                tracing::warn!("Klinik temizliği bekliyor.");
            }
        }
    }
}

pub(crate) fn routes(accounts: Option<&Accounts>) -> Router<AppState> {
    let protect = |route: MethodRouter<AppState>, permission| match accounts {
        Some(accounts) => gate(route, accounts, Access::Permission(permission)),
        None => route,
    };
    Router::new()
        .route(
            "/v1/patients",
            protect(get(patients), Permission::ViewPatient)
                .merge(protect(post(create), Permission::ManagePatient)),
        )
        .route(
            "/v1/patients/{id}",
            protect(get(patient), Permission::ViewPatient)
                .merge(protect(put(update), Permission::ManagePatient))
                .merge(protect(delete(erase), Permission::DeletePatient)),
        )
        .route(
            "/v1/patients/{id}/consent",
            protect(get(consents), Permission::ViewPatient)
                .merge(protect(post(grant), Permission::ManagePatient))
                .merge(protect(delete(withdraw), Permission::ManagePatient)),
        )
        .route(
            "/v1/patients/{id}/sessions",
            protect(get(sessions::list), Permission::ViewPatient)
                .merge(protect(post(sessions::create), Permission::ManagePatient)),
        )
        .route(
            "/v1/sessions/{id}",
            protect(get(sessions::get), Permission::ViewPatient),
        )
        .route(
            "/v1/sessions/{id}/media",
            protect(post(sessions::attach), Permission::ManagePatient),
        )
        .route(
            "/v1/sessions/{id}/jobs",
            protect(post(sessions::submit), Permission::CreateJob),
        )
        .route(
            "/v1/patients/{id}/export",
            protect(get(archive::export), Permission::ExportPatient),
        )
        .route("/v1/audit", protect(get(audit), Permission::ViewAudit))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatientInput {
    full_name: String,
    file_number: Option<String>,
    birth_year: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentInput {
    text_version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditQuery {
    before: Option<u64>,
    limit: Option<usize>,
}

fn invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidInput,
        "Geçersiz girdi.",
        false,
    )
}
fn internal() -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        ErrorCode::Internal,
        "İç hata.",
        false,
    )
}
fn conflict(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, ErrorCode::Conflict, message, false)
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        store_error(error)
    }
}

fn store_error(error: StoreError) -> ApiError {
    match error {
        StoreError::NotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "Kayıt bulunamadı.",
            false,
        ),
        _ => internal(),
    }
}
fn id(path: Result<Path<String>, PathRejection>) -> Result<String, ApiError> {
    let Path(id) = path?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(id)
}
fn random_id() -> Result<String, ApiError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| internal())?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    Ok(bytes
        .into_iter()
        .flat_map(|b| {
            [
                char::from(HEX[usize::from(b >> 4)]),
                char::from(HEX[usize::from(b & 15)]),
            ]
        })
        .collect())
}
fn now() -> Result<i64, ApiError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| internal())?
        .as_secs();
    i64::try_from(seconds).map_err(|_| internal())
}
fn clinic(state: &AppState) -> Result<Arc<Clinic>, ApiError> {
    state.clinic.clone().ok_or_else(internal)
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| internal())?
}

async fn call<T: Send + 'static>(
    state: AppState,
    operation: impl FnOnce(&ClinicStore) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let clinic = clinic(&state)?;
    let guard = clinic.operations.clone().lock_owned().await;
    blocking(move || {
        let _guard = guard;
        operation(&clinic.store)
    })
    .await
}
fn find(store: &ClinicStore, id: &str) -> Result<Patient, ApiError> {
    store
        .patient(id)
        .map_err(store_error)?
        .ok_or_else(|| store_error(StoreError::NotFound))
}
fn record(
    store: &ClinicStore,
    actor: &Actor,
    action: AuditAction,
    object: Option<(AuditObject, &str)>,
) -> Result<(), ApiError> {
    store
        .append_audit(
            now()?,
            actor.0.as_deref(),
            action,
            object,
            AuditOutcome::Success,
        )
        .map_err(store_error)?;
    Ok(())
}

pub(crate) async fn audit_event(
    clinic: Option<&Arc<Clinic>>,
    actor: Actor,
    action: AuditAction,
    object: Option<(AuditObject, String)>,
    outcome: AuditOutcome,
) -> Result<(), ApiError> {
    if let Some(clinic) = clinic {
        let store = clinic.store.clone();
        blocking(move || {
            store.append_audit(
                now()?,
                actor.0.as_deref(),
                action,
                object.as_ref().map(|(kind, id)| (*kind, id.as_str())),
                outcome,
            )?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}
impl PatientInput {
    fn patient(self, id: String, created_at: i64) -> Result<Patient, ApiError> {
        let patient = Patient {
            schema_version: PATIENT_SCHEMA_VERSION,
            id,
            full_name: self.full_name,
            file_number: self.file_number,
            birth_year: self.birth_year,
            created_at,
        };
        patient.validate().map_err(|_| invalid())?;
        Ok(patient)
    }
}
async fn patients(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Vec<Patient>>, ApiError> {
    call(state, move |store| {
        let mut patients = store.patients().map_err(store_error)?;
        patients.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        record(store, &actor, AuditAction::PatientViewed, None)?;
        Ok(Json(patients))
    })
    .await
}
async fn create(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    ApiJson(input): ApiJson<PatientInput>,
) -> Result<(StatusCode, Json<Patient>), ApiError> {
    call(state, move |store| {
        let at = now()?;
        let patient = input.patient(random_id()?, at)?;
        store.insert_patient(&patient).map_err(store_error)?;
        record(
            store,
            &actor,
            AuditAction::PatientCreated,
            Some((AuditObject::Patient, &patient.id)),
        )?;
        Ok((StatusCode::CREATED, Json(patient)))
    })
    .await
}
async fn patient(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Patient>, ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        let patient = find(store, &id)?;
        record(
            store,
            &actor,
            AuditAction::PatientViewed,
            Some((AuditObject::Patient, &id)),
        )?;
        Ok(Json(patient))
    })
    .await
}
async fn update(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    ApiJson(input): ApiJson<PatientInput>,
) -> Result<Json<Patient>, ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        let old = find(store, &id)?;
        let patient = input.patient(id, old.created_at)?;
        store.update_patient(&patient).map_err(store_error)?;
        record(
            store,
            &actor,
            AuditAction::PatientUpdated,
            Some((AuditObject::Patient, &patient.id)),
        )?;
        Ok(Json(patient))
    })
    .await
}
async fn consents(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Vec<Consent>>, ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        find(store, &id)?;
        Ok(Json(store.consents(&id).map_err(store_error)?))
    })
    .await
}
async fn grant(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    ApiJson(input): ApiJson<ConsentInput>,
) -> Result<(StatusCode, Json<Consent>), ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        let consent = Consent {
            schema_version: PATIENT_SCHEMA_VERSION,
            id: random_id()?,
            patient_id: id.clone(),
            text_version: input.text_version,
            granted_at: now()?,
            recorded_by: actor.0.clone(),
            withdrawn_at: None,
        };
        consent.validate().map_err(|_| invalid())?;
        store.add_consent(&consent).map_err(store_error)?;
        record(
            store,
            &actor,
            AuditAction::ConsentGranted,
            Some((AuditObject::Patient, &id)),
        )?;
        Ok((StatusCode::CREATED, Json(consent)))
    })
    .await
}
async fn withdraw(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        find(store, &id)?;
        let at = now()?;
        if store.withdraw_consent(&id, at).map_err(store_error)? {
            record(
                store,
                &actor,
                AuditAction::ConsentWithdrawn,
                Some((AuditObject::Patient, &id)),
            )?;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn erase(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let id = id(path)?;
    // Bağlantı koparsa da imhayı tamamla; sonraki çağrı kalıcı kayıttan sürdürebilir.
    tokio::spawn(async move {
        let clinic = clinic(&state)?;
        let _operation = clinic.operations.lock().await;
        let store = clinic.store.clone();
        let cleanup = blocking(move || {
            store.delete_patient_audited(&id, now()?, actor.0.as_deref())?;
            store
                .pending_cleanups()?
                .into_iter()
                .find(|entry| entry.id == id)
                .ok_or_else(|| store_error(StoreError::NotFound))
        })
        .await?;
        purge(&state, &clinic, cleanup).await.map_err(|_| {
            ApiError::unavailable("Hasta imhası tamamlanamadı, biraz sonra yeniden deneyin.")
        })?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
    .map_err(|_| internal())?
}

async fn purge(state: &AppState, clinic: &Clinic, cleanup: Cleanup) -> Result<(), ApiError> {
    let Cleanup { id, files, jobs } = cleanup;
    queue_call(state.queue.clone(), move |queue| {
        jobs.iter().try_for_each(|job| queue.cancel_and_delete(job))
    })
    .await?;
    if let Some(link) = &state.link {
        for file in files {
            link.erase_file(&file).await?;
        }
    } else {
        let store = clinic.files.clone();
        blocking(move || {
            for file in files {
                store.delete(&file)?;
            }
            Ok(())
        })
        .await?;
    }
    let store = clinic.store.clone();
    blocking(move || {
        store.finish_cleanup(&id)?;
        Ok(())
    })
    .await
}

async fn recover(state: &AppState, clinic: &Clinic) -> Result<(), ApiError> {
    let store = clinic.store.clone();
    let pending = blocking(move || Ok(store.pending_cleanups()?)).await?;
    for cleanup in pending {
        if purge(state, clinic, cleanup).await.is_err() {
            tracing::warn!("Hasta imhası bekliyor.");
        }
    }
    let store = clinic.store.clone();
    let queue = state.queue.clone();
    blocking(move || {
        store.reconcile_jobs(|id| match queue.status(id) {
            Ok(_) => Ok(true),
            Err(QueueError::NotFound) => Ok(false),
            Err(error) => Err(ApiError::from(error)),
        })
    })
    .await
}
async fn audit(
    State(state): State<AppState>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<Vec<AuditEntry>>, ApiError> {
    let Query(query) = query.map_err(|_| invalid())?;
    call(state, move |store| {
        Ok(Json(
            store
                .audit(query.before, query.limit.unwrap_or(100).min(500))
                .map_err(store_error)?,
        ))
    })
    .await
}
