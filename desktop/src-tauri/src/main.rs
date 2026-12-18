//! Yerel API ile web arayüzünü güvenli bir masaüstü penceresinde birleştirir.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Mutex;

use naso_host::{Host, HostConfig, LicenseConfig, StoreKey};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

mod updates;

type HostState = Mutex<Option<Host>>;

fn allowed_navigation(url: &tauri::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    ) || (cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(5173))
}

fn initialization_script(host: &Host) -> String {
    let mut origins = vec![
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ];
    if cfg!(debug_assertions) {
        origins.push("http://localhost:5173");
    }
    let origins = serde_json::json!(origins);
    let config = serde_json::json!({ "baseUrl": host.base_url(), "token": host.token() });
    format!(
        "(() => {{ if (window === window.top && {origins}.includes(location.origin)) {{ \
         Object.defineProperty(window, '__NASOFRAME_API__', \
         {{ value: Object.freeze({config}), writable: false, configurable: false }}); \
         }} }})();"
    )
}

fn shutdown(state: &HostState) {
    let host = state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(host) = host {
        tauri::async_runtime::block_on(host.shutdown());
    }
}

fn main() {
    let update_settings = updates::Settings::configured();
    if update_settings.is_some() {
        // ring bilerek kullanılır (`host` ve `link` ile aynı gerekçe): aws-lc lisans ilkesi
        // gereği yasaktır. Uyarının tek gerekçesi ring'de kuantum sonrası anahtar değişimi olmamasıdır.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .on_menu_event(|app, event| updates::menu_event(app, event.id().as_ref()));
    if let Some(key) = update_settings
        .as_ref()
        .and_then(|settings| settings.app_key.as_ref())
    {
        builder = builder.plugin(
            tauri_plugin_updater::Builder::new()
                .pubkey(key.clone())
                .build(),
        );
    }
    let application = builder
        .setup(move |app| {
            let resources = app.path().resource_dir()?;
            let data_dir = app.path().app_local_data_dir()?;
            let library_name = if cfg!(target_os = "windows") {
                "onnxruntime.dll"
            } else if cfg!(target_os = "macos") {
                "libonnxruntime.dylib"
            } else {
                "libonnxruntime.so"
            };
            let library = resources.join("onnxruntime").join(library_name);
            let models = resources.join("models");
            let config = HostConfig {
                license: LicenseConfig::from_options(
                    option_env!("NASO_LICENSE_SERVER_URL"),
                    option_env!("NASO_LICENSE_PUBLIC_KEY"),
                )?,
                data_dir: data_dir.clone(),
                store_key: StoreKey::Keychain,
                ort_library: library.is_file().then_some(library),
                models_root: models.is_dir().then_some(models),
                trusted_model_keys: option_env!("NASO_MODEL_PUBLIC_KEY")
                    .filter(|key| !key.is_empty())
                    .map(String::from)
                    .into_iter()
                    .collect(),
            };
            // HostError metinleri yol, belirteç ve hasta verisi içermez.
            let host = tauri::async_runtime::block_on(Host::start(config)).map_err(|error| {
                std::io::Error::other(format!("Yerel hizmet başlatılamadı: {error}"))
            })?;
            let license = host.license_handle();
            let script = initialization_script(&host);
            app.manage(HostState::new(Some(host)));
            if let Err(error) =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("NasoFrame")
                    .inner_size(1280.0, 800.0)
                    .initialization_script(&script)
                    .on_navigation(allowed_navigation)
                    .build()
            {
                shutdown(&app.state::<HostState>());
                return Err(error.into());
            }
            updates::setup(app, &data_dir, update_settings, license);
            Ok(())
        })
        .build(tauri::generate_context!());

    match application {
        Ok(app) => app.run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                shutdown(&app.state::<HostState>());
                updates::finish(app);
            }
        }),
        Err(_) => {
            eprintln!("NasoFrame başlatılamadı. Yerel hizmet veya pencere açılamadı.");
            std::process::exit(1);
        }
    }
}
