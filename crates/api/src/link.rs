//! Telefon bağlantısının yalnız loopback üzerinden sunulan yönetim uçları.

use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::PathRejection},
    http::StatusCode,
    routing::{MethodRouter, delete, get, post},
};
use naso_auth::Permission;
use naso_contracts::{AuditAction, AuditObject, AuditOutcome};
use naso_link::{DeviceInfo, LinkService, UploadInfo};
use serde::Serialize;

use crate::{
    AppState,
    access::{Access, Accounts, Actor, gate},
    clinic::audit_event,
    error::ApiError,
};

/// Güvenli servis görünümleri kullanılır; depo kayıtları doğrudan serileştirilmez.
pub(crate) fn routes(accounts: Option<&Accounts>) -> Router<AppState> {
    let protect = |route: MethodRouter<AppState>, permission| match accounts {
        Some(accounts) => gate(route, accounts, Access::AfterSetup(permission)),
        None => route,
    };
    Router::new()
        .route(
            "/v1/link/pairings",
            protect(post(pair), Permission::ManageDevices),
        )
        .route(
            "/v1/link/devices",
            protect(get(devices), Permission::ManageDevices),
        )
        .route(
            "/v1/link/devices/{id}/approve",
            protect(post(approve), Permission::ManageDevices),
        )
        .route(
            "/v1/link/devices/{id}",
            protect(delete(revoke), Permission::ManageDevices),
        )
        .route(
            "/v1/link/uploads",
            protect(get(uploads), Permission::ViewJob),
        )
        .route(
            "/v1/link/uploads/{id}",
            protect(delete(delete_upload), Permission::DeleteUpload),
        )
}

#[derive(Serialize)]
struct PairingResponse {
    uri: String,
    svg: String,
    expires_at: u64,
}

fn service(state: &AppState) -> Result<&LinkService, ApiError> {
    state
        .link
        .as_deref()
        .ok_or_else(|| naso_link::LinkError::NotFound.into())
}

async fn pair(State(state): State<AppState>) -> Result<Json<PairingResponse>, ApiError> {
    let ticket = service(&state)?.start_pairing().await?;
    Ok(Json(PairingResponse {
        uri: ticket.payload_uri,
        svg: ticket.svg,
        expires_at: ticket.expires_at,
    }))
}

async fn devices(State(state): State<AppState>) -> Result<Json<Vec<DeviceInfo>>, ApiError> {
    Ok(Json(service(&state)?.devices().await?))
}

async fn approve(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    service(&state)?.approve(&id).await?;
    audit_event(
        state.clinic.as_ref(),
        actor,
        AuditAction::DevicePaired,
        Some((AuditObject::Device, id)),
        AuditOutcome::Success,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    service(&state)?.revoke(&id).await?;
    audit_event(
        state.clinic.as_ref(),
        actor,
        AuditAction::DeviceRemoved,
        Some((AuditObject::Device, id)),
        AuditOutcome::Success,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn uploads(State(state): State<AppState>) -> Result<Json<Vec<UploadInfo>>, ApiError> {
    Ok(Json(service(&state)?.uploads().await?))
}

async fn delete_upload(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    service(&state)?.delete_upload(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}
