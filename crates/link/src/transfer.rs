//! Yükleme uçları: `POST /link/v1/uploads` ve `GET`/`PATCH`/`DELETE /link/v1/uploads/{id}`.

use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{FromRequest, Path, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use data_encoding::HEXLOWER_PERMISSIVE;
use naso_contracts::{MediaKind, ViewLabel};
use naso_store::{LinkUpload, UploadState};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::{
    ActiveDevice,
    error::HttpError,
    secret::is_record_id,
    service::Shared,
    uploads::{CHUNK_BYTES, NewUpload, UploadError},
};

const SCHEMA_VERSION: u32 = 1;

#[derive(Deserialize)]
struct CreateRequest {
    schema_version: u32,
    capture_id: String,
    kind: MediaKind,
    view: Option<ViewLabel>,
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
struct Status<'a> {
    upload_id: &'a str,
    offset: u64,
    chunk_size: usize,
    state: UploadState,
}

fn status_of(upload: &LinkUpload) -> Status<'_> {
    Status {
        upload_id: &upload.id,
        offset: upload.offset,
        chunk_size: CHUNK_BYTES,
        // İşe bağlanma masaüstünün iç bilgisidir; telefon için yükleme tamamdır.
        state: match upload.state {
            UploadState::Bound => UploadState::Complete,
            state => state,
        },
    }
}

impl IntoResponse for UploadError {
    fn into_response(self) -> Response {
        match self {
            Self::Stale(upload) => (StatusCode::CONFLICT, Json(status_of(&upload))).into_response(),
            Self::Http(error) => error.into_response(),
            Self::Internal(error) => HttpError::from(error).into_response(),
        }
    }
}

/// Biçimi bozuk kimlik için kilit açılmadan "bulunamadı" döner.
fn require_id(id: &str) -> Result<(), UploadError> {
    if is_record_id(id) {
        Ok(())
    } else {
        Err(UploadError::refused(
            StatusCode::NOT_FOUND,
            "Yükleme bulunamadı.",
        ))
    }
}

pub(crate) async fn create(
    State(shared): State<Arc<Shared>>,
    device: ActiveDevice,
    request: Request,
) -> Result<Response, UploadError> {
    let Json(body) = timeout(
        shared.config.body_timeout,
        Json::<CreateRequest>::from_request(request, &()),
    )
    .await
    .map_err(|_| UploadError::Http(HttpError::TIMEOUT))?
    .map_err(|rejection| UploadError::refused(rejection.status(), "Geçersiz yükleme isteği."))?;
    if body.schema_version != SCHEMA_VERSION {
        return Err(UploadError::refused(
            StatusCode::BAD_REQUEST,
            "Desteklenmeyen şema sürümü.",
        ));
    }
    let sha256 = HEXLOWER_PERMISSIVE
        .decode(body.sha256.as_bytes())
        .ok()
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            UploadError::refused(
                StatusCode::BAD_REQUEST,
                "sha256 64 onaltılık karakter olmalı.",
            )
        })?;
    let new = NewUpload {
        capture_id: body.capture_id,
        kind: body.kind,
        view: body.view,
        size: body.size,
        sha256,
    };
    let device = device.id().to_owned();
    let upload = shared
        .blocking(move |shared| shared.create_upload(&device, new))
        .await?;
    Ok(Json(status_of(&upload)).into_response())
}

pub(crate) async fn status(
    State(shared): State<Arc<Shared>>,
    device: ActiveDevice,
    Path(id): Path<String>,
) -> Result<Response, UploadError> {
    require_id(&id)?;
    let device = device.id().to_owned();
    let upload = shared
        .blocking(move |shared| shared.own_upload(&device, &id))
        .await?;
    Ok(Json(status_of(&upload)).into_response())
}

/// Tek bir `Upload-Offset` başlığını ayıklar.
fn upload_offset(headers: &HeaderMap) -> Option<u64> {
    let mut values = headers.get_all("upload-offset").iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()?.parse().ok()
}

pub(crate) async fn append(
    State(shared): State<Arc<Shared>>,
    device: ActiveDevice,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, UploadError> {
    let offset = upload_offset(request.headers()).ok_or_else(|| {
        UploadError::refused(StatusCode::BAD_REQUEST, "Upload-Offset başlığı gerekli.")
    })?;
    // Gövde konum denetiminden önce okunur; yoksa telefon 409 yerine kopan bağlantı görebilir.
    let chunk = timeout(
        shared.config.chunk_timeout,
        Bytes::from_request(request, &()),
    )
    .await
    .map_err(|_| UploadError::Http(HttpError::TIMEOUT))?
    .map_err(|rejection| UploadError::refused(rejection.status(), "Parça okunamadı."))?;
    require_id(&id)?;
    let lock = shared.locks.lock(&id).await;
    let device = device.id().to_owned();
    // Bağlantı kopsa da bloklayan görev yarıda kesilmez: parça ya kayda geçer ya silinir.
    let upload = shared
        .blocking(move |shared| {
            let _lock = lock;
            shared.append_chunk(&device, &id, offset, &chunk)
        })
        .await?;
    Ok(Json(status_of(&upload)).into_response())
}

pub(crate) async fn cancel(
    State(shared): State<Arc<Shared>>,
    device: ActiveDevice,
    Path(id): Path<String>,
) -> Result<StatusCode, UploadError> {
    require_id(&id)?;
    let lock = shared.locks.lock(&id).await;
    let device = device.id().to_owned();
    shared
        .blocking(move |shared| {
            let _lock = lock;
            shared.cancel_upload(&device, &id)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
