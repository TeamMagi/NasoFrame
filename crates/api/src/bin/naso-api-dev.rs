//! Geliştirme sunucusu; sahte işleme hattıyla yerel API'yi loopback'te açar, üretimde kullanılmaz.

use std::{env, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, bail};
use naso_api::{
    AppState, DEFAULT_ADDR, FakeConfig, FakeRunner, SecurityPolicy, SessionToken, bind,
    parse_listen_addr, serve,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, SqliteJobQueue};
use naso_store::JobStore;
use tokio::sync::oneshot;
use tracing::Level;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let level = match optional_env("NASO_LOG")?.as_deref().unwrap_or("info") {
        "error" => Level::ERROR,
        "warn" => Level::WARN,
        "info" => Level::INFO,
        "debug" => Level::DEBUG,
        "trace" => Level::TRACE,
        _ => bail!("NASO_LOG error, warn, info, debug veya trace olmalı."),
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(false)
        .with_target(false)
        .init();

    let token = optional_env("NASO_API_TOKEN")?
        .map(|value| SessionToken::new(&value))
        .transpose()
        .context("NASO_API_TOKEN geçersiz oturum belirteci içeriyor.")?;
    let raw_addr = optional_env("NASO_API_ADDR")?.unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let addr = parse_listen_addr(&raw_addr).context("NASO_API_ADDR geçersiz dinleme adresi.")?;
    let mut policy = SecurityPolicy::local_default();
    if let Some(origins) = optional_env("NASO_API_ORIGINS")? {
        for origin in origins.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            policy = policy
                .allow_origin(origin)
                .context("NASO_API_ORIGINS geçersiz kaynak içeriyor.")?;
        }
    }
    let mut config = FakeConfig::default();
    if let Some(step_ms) = optional_env("NASO_FAKE_STEP_MS")? {
        config.step_delay = Duration::from_millis(
            step_ms
                .parse::<u64>()
                .context("NASO_FAKE_STEP_MS negatif olmayan bir tam sayı olmalı.")?,
        );
    }
    let listener = bind(addr)
        .await
        .context("Yerel API dinleyicisi açılamadı.")?;
    let (queue, source): (Arc<dyn JobQueue>, Arc<dyn JobWorkSource>) =
        if let Some(dir) = job_store_dir()? {
            let store = JobStore::open(dir).context("Kalıcı iş deposu açılamadı.")?;
            let queue = Arc::new(SqliteJobQueue::new(store));
            (queue.clone(), queue)
        } else {
            let queue = Arc::new(MemoryJobQueue::new());
            (queue.clone(), queue)
        };
    let runner = FakeRunner::spawn(source, config);
    let mut state = AppState::new(queue).with_security(policy);
    if let Some(token) = token {
        state = state.with_token(token);
        tracing::info!("kimlik doğrulama açık");
    } else {
        tracing::warn!("NASO_API_TOKEN ayarlanmadı: kimlik doğrulama kapalı (yalnız geliştirme)");
    }
    tracing::info!(
        addr = %listener.local_addr().context("Dinleme adresi okunamadı.")?,
        "Geliştirme API'si hazır; GET /v1/health; yüz bulunamadı denemesi: fake:no_face"
    );

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let serve_future = serve(listener, state, async move {
        let _ = shutdown_rx.await;
    });
    tokio::pin!(serve_future);
    let result = tokio::select! {
        result = &mut serve_future => result.context("Yerel API sunucusu durdu."),
        signal = tokio::signal::ctrl_c() => {
            tracing::info!("kapatılıyor");
            let _ = shutdown_tx.send(());
            let stopped = tokio::time::timeout(Duration::from_secs(3), &mut serve_future).await;
            signal.context("Ctrl-C sinyali beklenemedi.").and_then(|()| match stopped {
                Ok(result) => result.context("Yerel API kapatılırken hata oluştu."),
                Err(_) => Ok(()),
            })
        }
    };
    runner.abort();
    result
}

fn job_store_dir() -> anyhow::Result<Option<PathBuf>> {
    if let Some(path) = env::var_os("NASO_JOB_STORE_DIR") {
        return Ok(Some(PathBuf::from(path)));
    }
    if cfg!(windows) {
        let app_data = env::var_os("LOCALAPPDATA").context("LOCALAPPDATA bulunamadı.")?;
        Ok(Some(PathBuf::from(app_data).join("NasoFrame").join("dev")))
    } else if cfg!(target_os = "macos") {
        let home = env::var_os("HOME").context("HOME bulunamadı.")?;
        Ok(Some(
            PathBuf::from(home).join("Library/Application Support/NasoFrame/dev"),
        ))
    } else {
        Ok(None)
    }
}

fn optional_env(name: &str) -> anyhow::Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => bail!("{name} geçerli Unicode metni olmalı."),
    }
}
