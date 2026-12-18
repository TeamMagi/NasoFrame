//! Uygulama güncellemelerini ve imzalı model paketlerini yayımlayan salt okunur katalog.

use std::{
    collections::BTreeMap,
    fs, io,
    io::Read,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Request, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use naso_contracts::{
    CrashReport, ModelUpdateNotice, ModelVersions, UPDATE_SCHEMA_VERSION, UpdateChannel,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;
use url::Url;

const MAX_CATALOG: u64 = 64 * 1024;
const MAX_CRASH_BODY: usize = 1024;
const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_SIGNATURE: u64 = 130;
const MAX_MODEL: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    stable: Option<Channel>,
    beta: Option<Channel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Channel {
    app: Option<AppRelease>,
    models: Option<ModelVersions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppRelease {
    version: String,
    notes: Option<String>,
    platforms: BTreeMap<String, Artifact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    url: String,
    signature: String,
}

#[derive(Serialize)]
struct AppUpdate<'a> {
    version: &'a str,
    url: &'a str,
    signature: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<&'a str>,
}

struct AppState {
    catalog: Catalog,
    model_root: PathBuf,
}

/// Doğrulanmış JSON kataloğundan ve yayın dizininden HTTP yollarını kurar.
///
/// Dizin dağıtım operatörüne aittir ve yalnız yayımlanmış model dosyalarını
/// içerir. Ağda dağıtırken bu yönlendirici bir HTTPS vekilinin arkasında çalışır.
pub fn router(
    catalog_file: impl AsRef<FsPath>,
    model_root: impl AsRef<FsPath>,
) -> io::Result<Router> {
    let catalog = Catalog::load(catalog_file.as_ref())?;
    let model_root = fs::canonicalize(model_root)?;
    if !fs::metadata(&model_root)?.is_dir() {
        return Err(invalid("Model yayın kökü bir dizin olmalı."));
    }
    Ok(Router::new()
        .route(
            "/v1/app/{channel}/{target}/{arch}/{current_version}",
            get(app_update),
        )
        .route("/v1/models/{channel}", get(model_update))
        .route("/models/{name}/{version}/{file}", get(model_file))
        .route("/v1/crashes", post(crash_report))
        .layer(DefaultBodyLimit::max(MAX_CRASH_BODY))
        .layer(middleware::from_fn(response_headers))
        .with_state(Arc::new(AppState {
            catalog,
            model_root,
        })))
}

impl Catalog {
    fn load(path: &FsPath) -> io::Result<Self> {
        let file = fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("Güncelleme kataloğu normal bir dosya olmalı."));
        }
        let mut raw = Vec::new();
        file.take(MAX_CATALOG + 1).read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_CATALOG {
            return Err(invalid("Güncelleme kataloğu boyut sınırını aşıyor."));
        }
        let mut catalog: Self = serde_json::from_slice(&raw)
            .map_err(|_| invalid("Güncelleme kataloğunun JSON verisi geçersiz."))?;
        if catalog.schema_version != UPDATE_SCHEMA_VERSION {
            return Err(invalid(
                "Güncelleme kataloğunun şema sürümü desteklenmiyor.",
            ));
        }
        for (channel, name) in [
            (&mut catalog.stable, UpdateChannel::Stable),
            (&mut catalog.beta, UpdateChannel::Beta),
        ] {
            if let Some(channel) = channel {
                channel.validate(name)?;
            }
        }
        Ok(catalog)
    }

    fn channel(&self, channel: UpdateChannel) -> Option<&Channel> {
        match channel {
            UpdateChannel::Stable => self.stable.as_ref(),
            UpdateChannel::Beta => self.beta.as_ref(),
        }
    }
}

impl Channel {
    fn validate(&mut self, channel: UpdateChannel) -> io::Result<()> {
        if let Some(app) = &mut self.app {
            let parsed =
                parse_version(&app.version).ok_or_else(|| invalid("Uygulama sürümü geçersiz."))?;
            if channel == UpdateChannel::Stable && !parsed.pre.is_empty() {
                return Err(invalid("Kararlı kanal deneme sürümü içeriyor."));
            }
            if app.platforms.is_empty() {
                return Err(invalid("Uygulama sürümünün platform paketi eksik."));
            }
            for (platform, asset) in &mut app.platforms {
                if !matches!(platform.as_str(), "windows-x86_64" | "darwin-aarch64") {
                    return Err(invalid("Paket platformu desteklenmiyor."));
                }
                let url = Url::parse(&asset.url).map_err(|_| invalid("Paket adresi geçersiz."))?;
                if url.scheme() != "https"
                    || url.host().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.fragment().is_some()
                {
                    return Err(invalid(
                        "Paket adresi kimlik bilgisi içermeyen bir HTTPS adresi olmalı.",
                    ));
                }
                asset.url = url.into();
                asset.signature = asset.signature.trim().to_owned();
                if asset.signature.is_empty()
                    || asset.signature.len() > 4096
                    || !asset
                        .signature
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
                {
                    return Err(invalid("Paket imzasının metin biçimi geçersiz."));
                }
            }
        }
        if let Some(models) = &self.models {
            for text in [&models.detector, &models.landmarker] {
                let version =
                    parse_version(text).ok_or_else(|| invalid("Model sürümü geçersiz."))?;
                if !version.build.is_empty()
                    || (channel == UpdateChannel::Stable && !version.pre.is_empty())
                {
                    return Err(invalid(
                        "Model sürümü yayın kanalına veya paket yoluna uygun değil.",
                    ));
                }
            }
        }
        Ok(())
    }
}

fn parse_version(text: &str) -> Option<Version> {
    if text.len() > 128 {
        return None;
    }
    Version::parse(text).ok()
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

async fn response_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn app_update(
    State(state): State<Arc<AppState>>,
    Path((channel, target, arch, current)): Path<(UpdateChannel, String, String, String)>,
) -> Response {
    let Some(current) = parse_version(&current) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let platform = match (target.as_str(), arch.as_str()) {
        ("windows", "x86_64") => "windows-x86_64",
        ("darwin", "aarch64") => "darwin-aarch64",
        _ => return StatusCode::NO_CONTENT.into_response(),
    };
    let Some(release) = state
        .catalog
        .channel(channel)
        .and_then(|entry| entry.app.as_ref())
    else {
        return StatusCode::NO_CONTENT.into_response();
    };
    // Sürüm numarası geri alınmaz. Önceki çalışan içerik yeni sürüm numarasıyla yayımlanır.
    if !parse_version(&release.version)
        .is_some_and(|version| version.cmp_precedence(&current).is_gt())
    {
        return StatusCode::NO_CONTENT.into_response();
    }
    let Some(asset) = release.platforms.get(platform) else {
        return StatusCode::NO_CONTENT.into_response();
    };
    Json(AppUpdate {
        version: &release.version,
        url: &asset.url,
        signature: &asset.signature,
        notes: release.notes.as_deref(),
    })
    .into_response()
}

async fn model_update(
    State(state): State<Arc<AppState>>,
    Path(channel): Path<UpdateChannel>,
) -> Response {
    let Some(versions) = state
        .catalog
        .channel(channel)
        .and_then(|entry| entry.models.as_ref())
    else {
        return StatusCode::NO_CONTENT.into_response();
    };
    Json(ModelUpdateNotice {
        schema_version: UPDATE_SCHEMA_VERSION,
        versions: versions.clone(),
    })
    .into_response()
}

async fn model_file(
    State(state): State<Arc<AppState>>,
    Path((name, version, file)): Path<(String, String, String)>,
) -> Response {
    let (get_version, onnx_name): (fn(&ModelVersions) -> &str, _) = match name.as_str() {
        "face_detector" => (|versions| &versions.detector, "face_detector.onnx"),
        "face_landmarker" => (|versions| &versions.landmarker, "face_landmarker.onnx"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let current = [state.catalog.stable.as_ref(), state.catalog.beta.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|channel| channel.models.as_ref())
        .any(|models| get_version(models) == version);
    if !current {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (maximum, content_type) = match file.as_str() {
        "manifest.json" => (MAX_MANIFEST, "application/json"),
        "manifest.sig" => (MAX_SIGNATURE, "application/octet-stream"),
        other if other == onnx_name => (MAX_MODEL, "application/octet-stream"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some((file, length)) =
        open_asset(&state.model_root, [&name, &version, &file], maximum).await
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024);
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CONTENT_LENGTH, HeaderValue::from(length)),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn open_asset(
    root: &FsPath,
    components: [&str; 3],
    maximum: u64,
) -> Option<(tokio::fs::File, u64)> {
    // Bu bileşenler yayın kataloğu ve sabit dosya adlarıyla eşleşti. Yayın
    // kökü yalnız operatörce yazılır. Bağlantı veya başka türde bir dosya izlenmez.
    let mut path = root.to_path_buf();
    for part in &components[..2] {
        path.push(part);
        if !tokio::fs::symlink_metadata(&path)
            .await
            .ok()?
            .file_type()
            .is_dir()
        {
            return None;
        }
    }
    path.push(components[2]);
    if !tokio::fs::symlink_metadata(&path)
        .await
        .ok()?
        .file_type()
        .is_file()
        || tokio::fs::canonicalize(&path).await.ok()? != path
    {
        return None;
    }
    let file = tokio::fs::File::open(path).await.ok()?;
    let metadata = file.metadata().await.ok()?;
    let length = metadata.len();
    (metadata.is_file() && (1..=maximum).contains(&length)).then_some((file, length))
}

async fn crash_report(report: Result<Json<CrashReport>, JsonRejection>) -> StatusCode {
    let report = match report {
        Ok(Json(report)) => report,
        Err(error) => return error.status(),
    };
    if report.schema_version != UPDATE_SCHEMA_VERSION {
        return StatusCode::BAD_REQUEST;
    }
    let Some(version) = parse_version(&report.app_version) else {
        return StatusCode::BAD_REQUEST;
    };
    let platform = match report.platform.as_str() {
        "windows" => "windows",
        "macos" => "macos",
        _ => return StatusCode::BAD_REQUEST,
    };
    tracing::info!(
        platform,
        major = version.major,
        minor = version.minor,
        patch = version.patch,
        "Onaylı beklenmeyen kapanış bildirimi alındı."
    );
    StatusCode::NO_CONTENT
}
