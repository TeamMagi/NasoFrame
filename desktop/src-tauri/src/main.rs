//! Yerel API ile web arayüzünü güvenli bir masaüstü penceresinde birleştirir.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{path::Path, sync::Mutex};

use naso_host::{Host, HostConfig, LicenseConfig, StoreKey};
use naso_seat::{AppMode, host_data_exists, read_mode, write_mode};
use tauri::{App, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

mod seat_mode;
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

fn app_origins() -> Vec<String> {
    let mut origins = vec![
        String::from("tauri://localhost"),
        String::from("http://tauri.localhost"),
        String::from("https://tauri.localhost"),
    ];
    if cfg!(debug_assertions) {
        origins.push(String::from("http://localhost:5173"));
    }
    origins
}

fn api_script(origins: &[String], base_url: &str, token: &str) -> String {
    let origins = serde_json::json!(origins);
    let config = serde_json::json!({ "baseUrl": base_url, "token": token });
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

fn selected_mode(data_dir: &Path) -> Result<AppMode, std::io::Error> {
    let mut seat = false;
    let mut host = false;
    for argument in std::env::args() {
        match argument.as_str() {
            "--seat" => seat = true,
            "--host" => host = true,
            _ => {}
        }
    }
    if seat && host {
        return Err(std::io::Error::other(
            "--seat ve --host birlikte kullanılamaz.",
        ));
    }
    let mode_error = || {
        std::io::Error::other(
            "Kip işareti okunamadı veya bozuk; ana bilgisayar mı koltuk mu olduğu belirlenemedi.",
        )
    };
    let current = read_mode(data_dir).map_err(|_| mode_error())?;
    if seat && current != AppMode::Seat {
        if host_data_exists(data_dir) {
            return Err(std::io::Error::other(
                "Bu bilgisayarda ana bilgisayar verisi var; koltuk kipine geçilemez.",
            ));
        }
        write_mode(data_dir, AppMode::Seat)
            .map_err(|_| std::io::Error::other("Koltuk kipi işareti yazılamadı."))?;
    } else if host && current == AppMode::Seat {
        // Açık kullanıcı seçimi yalnız kipi değiştirir; koltuk kaydı diskte kalır.
        write_mode(data_dir, AppMode::Host)
            .map_err(|_| std::io::Error::other("Ana bilgisayar kipi işareti yazılamadı."))?;
    }
    read_mode(data_dir).map_err(|_| mode_error())
}

fn setup_host(
    app: &App,
    data_dir: &Path,
    update_settings: Option<updates::Settings>,
) -> Result<(), Box<dyn std::error::Error>> {
    let resources = app.path().resource_dir()?;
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
        data_dir: data_dir.to_path_buf(),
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
    let host = tauri::async_runtime::block_on(Host::start(config))
        .map_err(|error| std::io::Error::other(format!("Yerel hizmet başlatılamadı: {error}")))?;
    let license = host.license_handle();
    let script = api_script(&app_origins(), host.base_url(), host.token());
    app.manage(HostState::new(Some(host)));
    if let Err(error) = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("NasoFrame")
        .inner_size(1280.0, 800.0)
        .initialization_script(&script)
        .on_navigation(allowed_navigation)
        .build()
    {
        shutdown(&app.state::<HostState>());
        return Err(error.into());
    }
    updates::setup(app, data_dir, update_settings, license);
    Ok(())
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
            if let Some(window) = app
                .get_webview_window("main")
                .filter(|window| window.is_visible().unwrap_or(false))
                .or_else(|| app.get_webview_window("seat-pairing"))
                .or_else(|| app.get_webview_window("main"))
            {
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
            let data_dir = app.path().app_local_data_dir()?;
            match selected_mode(&data_dir)? {
                AppMode::Host => setup_host(app, &data_dir, update_settings),
                AppMode::Seat => seat_mode::setup(app, &data_dir, update_settings),
            }
        })
        .build(tauri::generate_context!());

    match application {
        Ok(app) => app.run(|app, event| {
            if matches!(
                event,
                RunEvent::WindowEvent {
                    event: tauri::WindowEvent::Destroyed,
                    ..
                }
            ) && app.try_state::<seat_mode::SeatState>().is_some()
                && !app
                    .webview_windows()
                    .values()
                    .any(|window| window.is_visible().unwrap_or(false))
            {
                app.exit(0);
            }
            if matches!(event, RunEvent::Exit) {
                if let Some(state) = app.try_state::<HostState>() {
                    shutdown(&state);
                }
                if let Some(state) = app.try_state::<seat_mode::SeatState>() {
                    seat_mode::shutdown(&state);
                }
                updates::finish(app);
            }
        }),
        Err(_) => {
            eprintln!("NasoFrame başlatılamadı. Yerel hizmet veya pencere açılamadı.");
            std::process::exit(1);
        }
    }
}
