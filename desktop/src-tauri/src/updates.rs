//! Masaüstü uygulama ve model güncellemeleri ile onaylı çökme bildirimi.

use std::{
    error::Error,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use naso_contracts::{ModelManifest, ModelUpdateNotice, UPDATE_SCHEMA_VERSION, UpdateChannel};
use naso_host::{UpdateEvent, UpdateJournal};
use naso_license::{TrustedKeys, verify_manifest};
use naso_perceive::{DownloadedModel, ModelUpdateCache};
use tauri::{
    App, AppHandle, Manager, Url,
    menu::{Menu, MenuItem, Submenu},
};
use tauri_plugin_updater::UpdaterExt;

const STABLE: &str = "naso-update-stable";
const BETA: &str = "naso-update-beta";
const INSTALL: &str = "naso-update-install";
const MODELS: &str = "naso-update-models";
const ROLLBACK: &str = "naso-update-model-rollback";
const CRASH: &str = "naso-update-crash";
const MAX_MODEL_BYTES: usize = 512 * 1024 * 1024;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone)]
pub(crate) struct Settings {
    base: Url,
    pub(crate) app_key: Option<String>,
    model_key: Option<String>,
}

impl Settings {
    pub(crate) fn configured() -> Option<Self> {
        let mut base = Url::parse(option_env!("NASO_UPDATE_BASE_URL")?).ok()?;
        if base.scheme() != "https"
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return None;
        }
        if !base.path().ends_with('/') {
            base.path_segments_mut().ok()?.push("");
        }
        Some(Self {
            base,
            app_key: present(option_env!("NASO_UPDATE_PUBLIC_KEY")),
            model_key: present(option_env!("NASO_MODEL_PUBLIC_KEY")),
        })
    }
}

fn present(value: Option<&str>) -> Option<String> {
    value
        .filter(|part| !part.trim().is_empty())
        .map(str::to_owned)
}

struct UpdateState {
    settings: Settings,
    channel: Mutex<UpdateChannel>,
    busy: AtomicBool,
    journal: Arc<UpdateJournal>,
    models: ModelUpdateCache,
    keys: Arc<naso_host::HostModelKeys>,
    http: reqwest::Client,
    install: MenuItem<tauri::Wry>,
    status: MenuItem<tauri::Wry>,
    crash: MenuItem<tauri::Wry>,
}

pub(crate) fn setup(
    app: &App,
    data_dir: &Path,
    settings: Option<Settings>,
    license: Option<naso_host::LicenseHandle>,
) {
    let version = app.package_info().version.to_string();
    let Ok(journal) = UpdateJournal::start(data_dir, &version).map(Arc::new) else {
        return;
    };
    app.manage(journal.clone());
    if let Some(settings) = settings
        && configure_menu(app, data_dir, settings, journal.clone(), license).is_err()
    {
        let _ = journal.record(UpdateEvent::UpdateFailed);
    }
}

fn configure_menu(
    app: &App,
    data_dir: &Path,
    settings: Settings,
    journal: Arc<UpdateJournal>,
    license: Option<naso_host::LicenseHandle>,
) -> Result<()> {
    let app_enabled = settings.app_key.is_some();
    let model_enabled = settings.model_key.is_some();
    let stable = MenuItem::with_id(
        app,
        STABLE,
        "Kararlı kanalı denetle",
        app_enabled || model_enabled,
        None::<&str>,
    )?;
    let beta = MenuItem::with_id(
        app,
        BETA,
        "Beta kanalını denetle",
        app_enabled || model_enabled,
        None::<&str>,
    )?;
    let install = MenuItem::with_id(
        app,
        INSTALL,
        "Uygulama güncellemesini yükle",
        false,
        None::<&str>,
    )?;
    let models = MenuItem::with_id(
        app,
        MODELS,
        "Modelleri güncelle",
        model_enabled,
        None::<&str>,
    )?;
    let rollback = MenuItem::with_id(
        app,
        ROLLBACK,
        "Önceki modellere dön",
        model_enabled,
        None::<&str>,
    )?;
    let crash = MenuItem::with_id(
        app,
        CRASH,
        "Çökme raporunu gönder (sürüm ve işletim sistemi)",
        journal.pending()?.is_some(),
        None::<&str>,
    )?;
    let status = MenuItem::with_id(
        app,
        "naso-update-status",
        "Güncelleme durumu",
        false,
        None::<&str>,
    )?;
    let menu = Menu::default(app.handle())?;
    menu.append(&Submenu::with_items(
        app,
        "Güncellemeler",
        true,
        &[
            &stable, &beta, &install, &models, &rollback, &crash, &status,
        ],
    )?)?;
    app.set_menu(menu)?;

    let channel = if app.package_info().version.pre.is_empty() {
        UpdateChannel::Stable
    } else {
        UpdateChannel::Beta
    };
    let http = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()?;
    app.manage(Arc::new(UpdateState {
        settings,
        channel: Mutex::new(channel),
        journal,
        busy: AtomicBool::new(false),
        models: ModelUpdateCache::new(data_dir.join("model-updates")),
        // Tauri 2.13 RuntimeHandle::inner() gerçek Tokio Handle'ını verir.
        // Anahtar adaptörü aşağıdaki install/rollback spawn_blocking çağrılarında kullanılır.
        keys: Arc::new(naso_host::HostModelKeys::new(
            license,
            tauri::async_runtime::handle().inner().clone(),
        )),
        http,
        install,
        status,
        crash,
    }));
    if app_enabled {
        run(app.handle(), Action::Check(channel));
    }
    Ok(())
}

pub(crate) fn finish(app: &AppHandle) {
    if let Some(journal) = app.try_state::<Arc<UpdateJournal>>() {
        let _ = journal.finish();
    }
}

enum Action {
    Check(UpdateChannel),
    Install,
    Models,
    Rollback,
    Crash,
}

pub(crate) fn menu_event(app: &AppHandle, id: &str) {
    let action = match id {
        STABLE => Action::Check(UpdateChannel::Stable),
        BETA => Action::Check(UpdateChannel::Beta),
        INSTALL => Action::Install,
        MODELS => Action::Models,
        ROLLBACK => Action::Rollback,
        CRASH => Action::Crash,
        _ => return,
    };
    run(app, action);
}

struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn run(app: &AppHandle, action: Action) {
    let Some(state) = app.try_state::<Arc<UpdateState>>() else {
        return;
    };
    let state = Arc::clone(state.inner());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if state.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let _busy = Busy(&state.busy);
        let _ = state.status.set_text("İşlem sürüyor");
        let message = match perform(&app, &state, action).await {
            Ok(message) => message,
            Err(error) => {
                let _ = state.journal.record(UpdateEvent::UpdateFailed);
                update_error_message(error.as_ref())
            }
        };
        let _ = state.status.set_text(message);
    });
}

fn update_error_message(error: &(dyn Error + 'static)) -> &'static str {
    match error.downcast_ref::<naso_perceive::Error>() {
        Some(naso_perceive::Error::KeyUnavailable | naso_perceive::Error::LicenseDenied) => {
            "Lisans etkin değil veya model anahtarı alınamadı."
        }
        Some(naso_perceive::Error::PlaintextForbidden) => {
            "Şifresiz model güncellemesi bu sürümde kabul edilmez."
        }
        _ => "Güncelleme işlemi tamamlanamadı",
    }
}

async fn perform(
    app: &AppHandle,
    state: &Arc<UpdateState>,
    action: Action,
) -> Result<&'static str> {
    match action {
        Action::Check(channel) => {
            *state.channel.lock().map_err(|_| "Kanal okunamadı.")? = channel;
            state.install.set_enabled(false)?;
            if state.settings.app_key.is_some()
                && let Some(update) = app_update(app, state, channel).await?
            {
                state.install.set_text(format!(
                    "{} sürümünü yükle ve yeniden başlat",
                    update.version
                ))?;
                state.install.set_enabled(true)?;
                state.journal.record(UpdateEvent::UpdateAvailable)?;
                return Ok("Uygulama güncellemesi hazır");
            }
            Ok(match channel {
                UpdateChannel::Stable => "Kararlı kanal seçili",
                UpdateChannel::Beta => "Beta kanalı seçili",
            })
        }
        Action::Install => {
            let channel = *state.channel.lock().map_err(|_| "Kanal okunamadı.")?;
            let Some(update) = app_update(app, state, channel).await? else {
                state.install.set_enabled(false)?;
                return Ok("Daha yeni uygulama sürümü yok");
            };
            update.download_and_install(|_, _| {}, || {}).await?;
            state.journal.record(UpdateEvent::AppInstalled)?;
            app.request_restart();
            Ok("Uygulama güncellemesi kuruldu")
        }
        Action::Models => {
            let channel = *state.channel.lock().map_err(|_| "Kanal okunamadı.")?;
            if update_models(state, channel).await? {
                state.journal.record(UpdateEvent::ModelsStaged)?;
                Ok("Yeni modeller sonraki açılışta kullanılacak")
            } else {
                Ok("Daha yeni model paketi yok")
            }
        }
        Action::Rollback => {
            let worker = Arc::clone(state);
            let rolled_back = tauri::async_runtime::spawn_blocking(move || -> Result<bool> {
                Ok(worker
                    .models
                    .rollback_protected(&model_keys(&worker.settings)?, worker.keys.as_ref())?)
            })
            .await??;
            if rolled_back {
                state.journal.record(UpdateEvent::ModelsRolledBack)?;
                Ok("Önceki modeller sonraki açılışta kullanılacak")
            } else {
                Ok("Geri dönülebilecek model paketi yok")
            }
        }
        Action::Crash => {
            if let Some(report) = state.journal.pending()? {
                let endpoint = state.settings.base.join("v1/crashes")?;
                let response = state.http.post(endpoint).json(&report).send().await?;
                if response.status() != reqwest::StatusCode::NO_CONTENT {
                    return Err("Sunucu raporu kabul etmedi.".into());
                }
                state.journal.clear_report(&report)?;
                state.journal.record(UpdateEvent::CrashSent)?;
                state.crash.set_enabled(false)?;
                return Ok("Çökme raporu gönderildi");
            }
            Ok("Bekleyen çökme raporu yok")
        }
    }
}

async fn app_update(
    app: &AppHandle,
    state: &UpdateState,
    channel: UpdateChannel,
) -> Result<Option<tauri_plugin_updater::Update>> {
    let target = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "windows",
        _ => return Ok(None),
    };
    let endpoint = state.settings.base.join(&format!(
        "v1/app/{}/{target}/{}/{}",
        channel.as_str(),
        std::env::consts::ARCH,
        app.package_info().version,
    ))?;
    let builder = app.updater_builder().endpoints(vec![endpoint])?;
    #[cfg(windows)]
    let builder = {
        let journal = state.journal.clone();
        builder.on_before_exit(move || {
            let _ = journal.record(UpdateEvent::AppInstalled);
            let _ = journal.finish();
        })
    };
    Ok(builder.build()?.check().await?)
}

fn model_keys(settings: &Settings) -> Result<TrustedKeys> {
    let key = settings
        .model_key
        .as_deref()
        .ok_or("Model doğrulama anahtarı eksik.")?;
    Ok(TrustedKeys::from_hex(&[key])?)
}

async fn update_models(state: &Arc<UpdateState>, channel: UpdateChannel) -> Result<bool> {
    let keys = model_keys(&state.settings)?;
    let endpoint = state
        .settings
        .base
        .join(&format!("v1/models/{}", channel.as_str()))?;
    let response = state.http.get(endpoint).send().await?;
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(false);
    }
    let notice: ModelUpdateNotice = serde_json::from_slice(&bounded(response, 4096).await?)?;
    if notice.schema_version != UPDATE_SCHEMA_VERSION {
        return Err("Model güncelleme sözleşmesi desteklenmiyor.".into());
    }
    if state.models.active_versions()?.as_ref() == Some(&notice.versions) {
        return Ok(false);
    }
    let detector = download_model(state, &keys, "face_detector", &notice.versions.detector).await?;
    let landmarker =
        download_model(state, &keys, "face_landmarker", &notice.versions.landmarker).await?;
    let worker = Arc::clone(state);
    Ok(tauri::async_runtime::spawn_blocking(move || {
        worker.models.install_protected(
            notice.versions,
            detector,
            landmarker,
            &keys,
            worker.keys.as_ref(),
        )
    })
    .await??)
}

async fn download_model(
    state: &UpdateState,
    keys: &TrustedKeys,
    name: &str,
    version: &str,
) -> Result<DownloadedModel> {
    if version.len() > 64 || semver::Version::parse(version).is_err() {
        return Err("Geçersiz model sürümü.".into());
    }
    let root = state
        .settings
        .base
        .join(&format!("models/{name}/{version}/"))?;
    let manifest = bounded(
        state.http.get(root.join("manifest.json")?).send().await?,
        1024 * 1024,
    )
    .await?;
    let signature = bounded(
        state.http.get(root.join("manifest.sig")?).send().await?,
        130,
    )
    .await?;
    verify_manifest(&manifest, &signature, keys)?;
    let model: ModelManifest = serde_json::from_slice(&manifest)?;
    model.validate()?;
    let filename = format!("{name}.onnx");
    let size = usize::try_from(model.file.size_bytes)?;
    if model.name != name
        || model.version != version
        || model.file.path != filename
        || !(1..=MAX_MODEL_BYTES).contains(&size)
    {
        return Err("Model paketi güncelleme kapsamına uymuyor.".into());
    }
    naso_perceive::check_model_encryption(model.encrypted)?;
    let payload = bounded(state.http.get(root.join(&filename)?).send().await?, size).await?;
    if payload.len() != size {
        return Err("Model paketi boyutu eşleşmiyor.".into());
    }
    Ok(DownloadedModel {
        manifest,
        signature,
        payload,
    })
}

async fn bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if !response.status().is_success() {
        return Err("Güncelleme yanıtı alınamadı.".into());
    }
    if response
        .content_length()
        .is_some_and(|bytes| bytes > limit as u64)
    {
        return Err("Güncelleme yanıtı boyut sınırını aştı.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - bytes.len() {
            return Err("Güncelleme yanıtı boyut sınırını aştı.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
