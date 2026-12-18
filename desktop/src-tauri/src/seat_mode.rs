//! Koltuk vekilinin, eşleştirme penceresinin ve durum geçişlerinin yaşam döngüsü.

use std::{path::Path, sync::Mutex};

use naso_seat::{SeatApp, SeatConfig, SeatKey, SeatStatus};
use tauri::{App, AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::{allowed_navigation, api_script, app_origins, updates};

pub(crate) type SeatState = Mutex<Option<SeatApp>>;

pub(crate) fn setup(
    app: &App,
    data_dir: &Path,
    update_settings: Option<updates::Settings>,
) -> Result<(), Box<dyn std::error::Error>> {
    let seat = tauri::async_runtime::block_on(SeatApp::start(SeatConfig::new(
        data_dir.to_path_buf(),
        SeatKey::Keychain,
    )))
    .map_err(|_| std::io::Error::other("Koltuk hizmeti başlatılamadı."))?;
    let mut status = seat.subscribe();
    // URL ayrıştırması veya pencere kurulumu başarısızsa vekili de kapatırız.
    if let Err(error) = build_windows(app, &seat) {
        tauri::async_runtime::block_on(seat.shutdown());
        return Err(error);
    }
    app.manage(SeatState::new(Some(seat)));
    updates::setup(app, data_dir, update_settings, None);

    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        loop {
            // watch::Ref await boyunca tutulmaz; görev Send kalır ve yazarı kilitlemez.
            let current = *status.borrow_and_update();
            if current != SeatStatus::Unreachable {
                let app = handle.clone();
                if handle
                    .run_on_main_thread(move || apply_status(&app, current))
                    .is_err()
                {
                    break;
                }
            }
            if status.changed().await.is_err() {
                break;
            }
        }
    });
    Ok(())
}

fn build_windows(app: &App, seat: &SeatApp) -> Result<(), Box<dyn std::error::Error>> {
    let url: tauri::Url = format!("{}/seat/pairing", seat.base_url()).parse()?;
    let port = url
        .port()
        .ok_or_else(|| std::io::Error::other("Koltuk vekili kapısı belirlenemedi."))?;
    let proxy_origin = url.origin().ascii_serialization();
    let script = api_script(&[proxy_origin], seat.base_url(), seat.token());
    WebviewWindowBuilder::new(app, "seat-pairing", WebviewUrl::External(url))
        .title("NasoFrame — Koltuk eşleştirme")
        .inner_size(520.0, 640.0)
        .initialization_script(script)
        .on_navigation(move |url| {
            url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.port() == Some(port)
                && url.path() == "/seat/pairing"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        // Yeni pencereler gezinti denetimini aşamaz.
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()?;
    // Windows'ta olay işleyicisinden WebView oluşturma riskini önlemek için
    // ana pencere kurulumda hazırlanır, bağlantı doğrulanana kadar gizli kalır.
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("NasoFrame")
        .inner_size(1280.0, 800.0)
        .visible(false)
        .initialization_script(api_script(&app_origins(), seat.base_url(), seat.token()))
        .on_navigation(allowed_navigation)
        .build()?;
    Ok(())
}

fn apply_status(app: &AppHandle, status: SeatStatus) {
    match status {
        SeatStatus::Connected => {
            if let Some(window) = app.get_webview_window("main") {
                if !window.is_visible().unwrap_or(true) {
                    // Vekil bağlanmadan önceki istek hatalarını temizler.
                    let _ = window.reload();
                }
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            if let Some(pairing) = app.get_webview_window("seat-pairing") {
                let _ = pairing.hide();
            }
        }
        SeatStatus::Unreachable => {}
        SeatStatus::Unpaired
        | SeatStatus::Pending
        | SeatStatus::IdentityChanged
        | SeatStatus::Revoked
        | SeatStatus::VersionMismatch => {
            if let Some(pairing) = app.get_webview_window("seat-pairing") {
                let _ = pairing.unminimize();
                let _ = pairing.show();
                let _ = pairing.set_focus();
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
            }
        }
    }
}

pub(crate) fn shutdown(state: &SeatState) {
    let seat = state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(seat) = seat {
        tauri::async_runtime::block_on(seat.shutdown());
    }
}
