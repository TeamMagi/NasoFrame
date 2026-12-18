//! Cihaz bağlantısının yalnız loopback üzerinden sunulan yönetim uçları.

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{Path, State, rejection::BytesRejection, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    routing::{MethodRouter, delete, get, post},
};
use naso_auth::Permission;
use naso_contracts::{AuditAction, AuditObject, AuditOutcome, ErrorCode};
use naso_license::LicenseState;
use naso_link::{DeviceInfo, DeviceKind, LinkService, UploadInfo};
use serde::{Deserialize, Serialize};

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairingRequest {
    #[serde(default)]
    kind: DeviceKind,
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

fn limit_for(state: Option<LicenseState>) -> Option<usize> {
    match state {
        None | Some(LicenseState::Disabled) => None,
        Some(LicenseState::Valid(claims)) => {
            Some(usize::try_from(claims.seats.saturating_sub(1)).unwrap_or(usize::MAX))
        }
        Some(
            LicenseState::Expired
            | LicenseState::OfflineTooLong
            | LicenseState::ClockRolledBack
            | LicenseState::WrongInstall
            | LicenseState::Invalid
            | LicenseState::Missing,
        ) => Some(0),
    }
}

async fn seat_limit(state: &AppState) -> Result<Option<usize>, ApiError> {
    let status = match &state.license {
        None => None,
        Some(license) => Some(license.status().await.map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorCode::Internal,
                "İç hata.",
                false,
            )
        })?),
    };
    Ok(limit_for(status))
}

async fn pair(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<PairingResponse>, ApiError> {
    let body = body.map_err(|error| {
        let (status, message) = if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            (StatusCode::PAYLOAD_TOO_LARGE, "İstek gövdesi çok büyük.")
        } else {
            (StatusCode::BAD_REQUEST, "Geçersiz istek gövdesi.")
        };
        ApiError::new(status, ErrorCode::InvalidInput, message, false)
    })?;
    let kind = if body.is_empty() {
        DeviceKind::Phone
    } else {
        let is_json = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
        if !is_json {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                ErrorCode::InvalidInput,
                "İçerik türü application/json olmalı.",
                false,
            ));
        }
        let invalid_body = || {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                ErrorCode::InvalidInput,
                "Geçersiz istek gövdesi.",
                false,
            )
        };
        if body
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            != Some(b'{')
        {
            return Err(invalid_body());
        }
        let request: PairingRequest = serde_json::from_slice(&body).map_err(|_| invalid_body())?;
        request.kind
    };
    let limit = match kind {
        DeviceKind::Phone => None,
        DeviceKind::Seat => seat_limit(&state).await?,
    };
    let ticket = service(&state)?.start_pairing(kind, limit).await?;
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
    let service = service(&state)?;
    let is_seat = service
        .devices()
        .await?
        .iter()
        .any(|device| device.id == id && device.kind == DeviceKind::Seat);
    let limit = if is_seat {
        seat_limit(&state).await?
    } else {
        None
    };
    service.approve(&id, limit).await?;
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
    if let Some(accounts) = &state.accounts {
        let device = id.clone();
        accounts
            .call(move |service| {
                service.drop_device_sessions(&device);
                Ok(())
            })
            .await?;
    }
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

#[cfg(test)]
mod tests {
    use naso_license::LicenseClaims;

    use super::*;

    #[test]
    fn seat_limits_reserve_the_host_and_reject_invalid_licenses() {
        assert_eq!(limit_for(None), None);
        assert_eq!(limit_for(Some(LicenseState::Disabled)), None);
        for (seats, expected) in [(5, 4), (1, 0), (0, 0)] {
            let claims = LicenseClaims {
                schema_version: 1,
                license_id: "sentetik-lisans".into(),
                install_public_key: "sentetik-kurulum".into(),
                clinic_name: "Sentetik Klinik".into(),
                seats,
                issued_at: 1,
                expires_at: 4_000_000_000,
                offline_until: 3_000_000_000,
            };
            assert_eq!(limit_for(Some(LicenseState::Valid(claims))), Some(expected));
        }
        for state in [
            LicenseState::Expired,
            LicenseState::Missing,
            LicenseState::Invalid,
            LicenseState::OfflineTooLong,
            LicenseState::ClockRolledBack,
            LicenseState::WrongInstall,
        ] {
            assert_eq!(limit_for(Some(state)), Some(0));
        }
    }
}
