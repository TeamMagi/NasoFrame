use axum::{
    Extension, Json,
    extract::{Path, State, rejection::PathRejection},
    http::StatusCode,
    response::Response,
};
use naso_contracts::{
    AuditAction, AuditObject, AuditOutcome, ErrorCode, JOB_SCHEMA_VERSION, JobId, JobRequest,
    MediaInput, MediaKind, PATIENT_SCHEMA_VERSION, QualityMode, Session, ViewLabel,
};
use naso_store::{ClinicStore, StoreError};
use serde::Deserialize;

use super::{
    audit_event, blocking, call, clinic, conflict, find, id, internal, invalid, now, random_id,
    record,
};
use crate::{
    AppState,
    access::Actor,
    error::{ApiError, ApiJson},
    routes::{accepted_job, require_job_license},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SessionInput {
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct JobInput {
    quality: QualityMode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MediaRequest {
    file_id: String,
    kind: MediaKind,
    view: Option<ViewLabel>,
}

fn find_session(store: &ClinicStore, id: &str) -> Result<Session, ApiError> {
    Ok(store.session(id)?.ok_or(StoreError::NotFound)?)
}

pub(super) async fn list(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Vec<Session>>, ApiError> {
    let id = id(path)?;
    call(state, move |store| {
        find(store, &id)?;
        let mut sessions = store.sessions(&id)?;
        sessions.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(Json(sessions))
    })
    .await
}

pub(super) async fn create(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    ApiJson(input): ApiJson<SessionInput>,
) -> Result<(StatusCode, Json<Session>), ApiError> {
    let patient_id = id(path)?;
    call(state, move |store| {
        let session = Session {
            schema_version: PATIENT_SCHEMA_VERSION,
            id: random_id()?,
            patient_id,
            created_at: now()?,
            label: input.label,
            media: Vec::new(),
            jobs: Vec::new(),
        };
        session.validate().map_err(|_| invalid())?;
        store.insert_session(&session)?;
        record(
            store,
            &actor,
            AuditAction::SessionCreated,
            Some((AuditObject::Session, &session.id)),
        )?;
        Ok((StatusCode::CREATED, Json(session)))
    })
    .await
}

pub(super) async fn get(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Session>, ApiError> {
    let id = id(path)?;
    call(state, move |store| Ok(Json(find_session(store, &id)?))).await
}

pub(super) async fn attach(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    ApiJson(MediaRequest {
        file_id,
        kind,
        view,
    }): ApiJson<MediaRequest>,
) -> Result<Json<Session>, ApiError> {
    let id = id(path)?;
    if file_id.len() != 32
        || !file_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    let media = MediaInput {
        file_id,
        kind,
        view,
    };
    tokio::spawn(async move {
        let clinic = clinic(&state)?;
        let _operation = clinic.operations.lock().await;
        let binding = match &state.link {
            Some(link) => Some(
                link.bind_for_job(std::slice::from_ref(&media.file_id))
                    .await
                    .map_err(|error| match error {
                        naso_link::LinkError::Store(StoreError::NotFound) => {
                            StoreError::NotFound.into()
                        }
                        error => ApiError::from(error),
                    })?,
            ),
            None => None,
        };
        let store = clinic.store.clone();
        let files = clinic.files.clone();
        let session_id = id.clone();
        let result = blocking(move || {
            files.size(&media.file_id)?;
            if store
                .pending_cleanups()?
                .iter()
                .any(|cleanup| cleanup.files.contains(&media.file_id))
            {
                return Err(conflict("Dosya imha için ayrılmış."));
            }
            store.modify_session(&session_id, |session| {
                if let Some(existing) = session
                    .media
                    .iter()
                    .find(|item| item.file_id == media.file_id)
                {
                    return if *existing == media {
                        Ok((session.clone(), false))
                    } else {
                        Err(conflict("Dosya bu seansta farklı bilgilerle kayıtlı."))
                    };
                }
                if session.media.len() >= 64 {
                    return Err(conflict("Seans medya sınırına ulaştı."));
                }
                session.media.push(media);
                Ok((session.clone(), true))
            })
        })
        .await;
        if result.is_err()
            && let (Some(link), Some(binding)) = (&state.link, binding)
        {
            link.unmark_bound(binding).await?;
        }
        let (session, changed) = result?;
        if changed {
            audit_event(
                state.clinic.as_ref(),
                actor,
                AuditAction::MediaAdded,
                Some((AuditObject::Session, id)),
                AuditOutcome::Success,
            )
            .await?;
        }
        Ok(Json(session))
    })
    .await
    .map_err(|_| internal())?
}

pub(super) async fn submit(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
    ApiJson(input): ApiJson<JobInput>,
) -> Result<Response, ApiError> {
    let id = id(path)?;
    require_job_license(&state).await?;
    let status = tokio::spawn(async move {
        let clinic = clinic(&state)?;
        let _operation = clinic.operations.lock().await;
        let store = clinic.store.clone();
        let files = clinic.files.clone();
        blocking(move || {
            let session = find_session(&store, &id)?;
            if !store.has_active_consent(&session.patient_id)? {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    ErrorCode::Forbidden,
                    "Bu hasta için etkin rıza gerekiyor.",
                    false,
                ));
            }
            if session.jobs.len() >= 256 {
                return Err(conflict("Seans iş sınırına ulaştı."));
            }
            let request = JobRequest {
                schema_version: JOB_SCHEMA_VERSION,
                quality: input.quality,
                media: session.media,
            };
            request.validate().map_err(|_| invalid())?;
            for media in &request.media {
                files.size(&media.file_id)?;
            }

            // İşçi işi almadan önce bağı kalıcı yaz. Başlangıç toparlaması, kuyruk
            // kaydından önce süreç kesildiyse bu bağlantıyı kaldırır.
            let job = JobId(random_id()?);
            store.modify_session(&id, |session| {
                session.jobs.push(job.clone());
                Ok::<_, ApiError>(())
            })?;
            let result = state.queue.submit_with_id(job.clone(), request);
            let outcome = match result {
                Ok(status) => match record(
                    &store,
                    &actor,
                    AuditAction::JobCreated,
                    Some((AuditObject::Job, &job.0)),
                ) {
                    Ok(()) => Ok(status),
                    Err(error) => {
                        state.queue.cancel_and_delete(&job)?;
                        Err(error)
                    }
                },
                Err(error) => Err(error.into()),
            };
            if outcome.is_err() {
                store.modify_session(&id, |session| {
                    session.jobs.retain(|id| id != &job);
                    Ok::<_, ApiError>(())
                })?;
            }
            outcome
        })
        .await
    })
    .await
    .map_err(|_| internal())??;
    accepted_job(status)
}
