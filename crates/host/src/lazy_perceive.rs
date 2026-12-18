//! Algılama oturumlarını ilk yetkili çalıştırmada bellekte açar.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use naso_api::LicenseHandle;
use naso_contracts::{Artifacts, ErrorCode, ErrorInfo, Stage, StageContext, StageError, StageKind};
use naso_license::{LicenseState, TrustedKeys};
use naso_perceive::{Error, ModelKeyAccess, ModelUpdateCache, PerceiveStage, Provider};
use naso_store::FileStore;
use tokio::runtime::Handle;

use crate::model_keys::HostModelKeys;

pub(crate) trait ModelLoader: Send + Sync {
    fn load(&self, access: &dyn ModelKeyAccess) -> Result<Arc<dyn Stage>, Error>;
}

pub(crate) struct RealModelLoader {
    pub(crate) ort_library: Option<PathBuf>,
    pub(crate) data_dir: PathBuf,
    pub(crate) models_root: Option<PathBuf>,
    pub(crate) trusted_model_keys: Vec<String>,
    pub(crate) files: Arc<FileStore>,
}

impl ModelLoader for RealModelLoader {
    fn load(&self, access: &dyn ModelKeyAccess) -> Result<Arc<dyn Stage>, Error> {
        // Çalışma zamanı aynı kitaplık için idempotandır; hatalar burada saklanmaz.
        match &self.ort_library {
            Some(library) => naso_perceive::init_runtime(library)?,
            None => naso_perceive::init_runtime_from_env()?,
        }
        let keys: Vec<&str> = self.trusted_model_keys.iter().map(String::as_str).collect();
        let keys = TrustedKeys::from_hex(&keys).map_err(|_| Error::Signature)?;
        let cache = ModelUpdateCache::new(self.data_dir.join("model-updates"));
        let stage = load_with_fallback(
            || cache.load_active_protected(&keys, Provider::Auto, access),
            || {
                let root = self.models_root.as_ref().ok_or(Error::Package)?;
                PerceiveStage::load_protected(root, &keys, Provider::Auto, access)
            },
        )?;
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        let stage = stage.with_video_source(self.files.clone());
        // Linux'ta yerel video kaynağı desteklenmez; depo yine host ile paylaşılır.
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let _ = &self.files;
        Ok(Arc::new(stage))
    }
}

pub(crate) fn load_with_fallback<T>(
    active: impl FnOnce() -> Result<Option<T>, Error>,
    bundled: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    match active() {
        Ok(Some(stage)) => Ok(stage),
        Err(error @ (Error::KeyUnavailable | Error::LicenseDenied)) => Err(error),
        result => {
            if result.is_err() {
                tracing::warn!(
                    "Güncellenen modeller yüklenemedi; korumalı gömülü modeller deneniyor."
                );
            }
            bundled()
        }
    }
}

pub(crate) struct LazyPerceiveStage {
    loader: Arc<dyn ModelLoader>,
    license: Option<LicenseHandle>,
    runtime: Handle,
    session: Mutex<Option<Arc<dyn Stage>>>,
    load_gate: Mutex<()>,
}

impl LazyPerceiveStage {
    pub(crate) fn new(
        loader: Arc<dyn ModelLoader>,
        license: Option<LicenseHandle>,
        runtime: Handle,
    ) -> Self {
        Self {
            loader,
            license,
            runtime,
            session: Mutex::new(None),
            load_gate: Mutex::new(()),
        }
    }

    fn check_license(&self) -> Result<(), StageError> {
        if let Some(license) = &self.license
            && !matches!(
                self.runtime.block_on(license.status()),
                Ok(LicenseState::Valid(_) | LicenseState::Disabled)
            )
        {
            *self
                .session
                .lock()
                .map_err(|_| model_error(Error::Internal))? = None;
            return Err(unavailable("Lisans etkin değil; model açılamadı."));
        }
        Ok(())
    }

    // Yalnız worker'ın bloklayan iş parçacığında veya spawn_blocking içinde çağrılır.
    pub(crate) fn ensure_loaded(&self) -> Result<Arc<dyn Stage>, StageError> {
        self.check_license()?;
        if let Some(stage) = self
            .session
            .lock()
            .map_err(|_| model_error(Error::Internal))?
            .clone()
        {
            return Ok(stage);
        }
        let _gate = self
            .load_gate
            .lock()
            .map_err(|_| model_error(Error::Internal))?;
        // Yükleme sırasını beklerken lisans değişmiş olabilir.
        self.check_license()?;
        if let Some(stage) = self
            .session
            .lock()
            .map_err(|_| model_error(Error::Internal))?
            .clone()
        {
            return Ok(stage);
        }
        let access = HostModelKeys {
            license: self.license.clone(),
            runtime: self.runtime.clone(),
        };
        let stage = self.loader.load(&access).map_err(model_error)?;
        // Ağ/ORT beklenirken session kilidi tutulmaz. Ret durumunda yeni oturum da bırakılır.
        self.check_license()?;
        *self
            .session
            .lock()
            .map_err(|_| model_error(Error::Internal))? = Some(stage.clone());
        Ok(stage)
    }
}

impl Stage for LazyPerceiveStage {
    fn kind(&self) -> StageKind {
        StageKind::Perceive
    }
    fn name(&self) -> &'static str {
        "Algılama"
    }
    fn needs_gpu(&self) -> bool {
        true
    }
    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        ctx.cancel().check()?;
        self.ensure_loaded()?.run(ctx)
    }
}

fn model_error(error: Error) -> StageError {
    unavailable(match error {
        Error::KeyUnavailable => "Model anahtarı alınamadı; lisansı etkinleştirip bağlanın.",
        Error::LicenseDenied => "Lisans model yüklemeye izin vermiyor.",
        Error::PlaintextForbidden => "Şifresiz model bu sürümde kullanılamaz.",
        _ => "Yüz algılama modeli yüklenemedi.",
    })
}

fn unavailable(message: &str) -> StageError {
    StageError {
        info: ErrorInfo {
            code: ErrorCode::ModelUnavailable,
            message: message.into(),
            stage: Some(StageKind::Perceive),
            file_id: None,
            view: None,
            retryable: false,
        },
        detail: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostConfig, LicenseConfig, StoreKey};
    use naso_license::{LicenseKey, SigningKey};
    use naso_license_server::{AppState, Database, router};
    use std::{
        net::SocketAddr,
        sync::atomic::{AtomicUsize, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct FakeLoader {
        calls: AtomicUsize,
        fail_first: bool,
    }
    impl ModelLoader for FakeLoader {
        fn load(&self, _: &dyn ModelKeyAccess) -> Result<Arc<dyn Stage>, Error> {
            let previous = self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_first && previous == 0 {
                return Err(Error::KeyUnavailable);
            }
            Ok(Arc::new(FakeStage))
        }
    }
    struct FakeStage;
    impl Stage for FakeStage {
        fn kind(&self) -> StageKind {
            StageKind::Perceive
        }
        fn name(&self) -> &'static str {
            "Sentetik algılama"
        }
        fn run(&self, _: &StageContext) -> Result<Artifacts, StageError> {
            Ok(Artifacts::new())
        }
    }
    struct Fixture {
        stage: Arc<LazyPerceiveStage>,
        loader: Arc<FakeLoader>,
        handle: LicenseHandle,
        key: LicenseKey,
        server: tokio::task::JoinHandle<()>,
        _directory: tempfile::TempDir,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }
    impl Fixture {
        async fn new() -> Self {
            let database = Database::in_memory().unwrap();
            let now = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            )
            .unwrap();
            let (_, key) = database
                .create_license("Sentetik Klinik", 1, now + 86_400)
                .unwrap();
            let signing_key = SigningKey::generate().unwrap();
            let public_key = signing_key.public_key_hex();
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let server_url = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    router(AppState::new(database, signing_key))
                        .into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            });
            let directory = tempfile::tempdir().unwrap();
            let handle = crate::license::open(&HostConfig {
                data_dir: directory.path().to_owned(),
                store_key: StoreKey::Fixed([37; 32]),
                ort_library: Some(directory.path().join("missing-ort")),
                models_root: None,
                trusted_model_keys: Vec::new(),
                license: Some(LicenseConfig {
                    server_url,
                    server_public_key: public_key,
                }),
            })
            .unwrap()
            .unwrap();
            let loader = Arc::new(FakeLoader {
                calls: AtomicUsize::new(0),
                fail_first: false,
            });
            let stage = Arc::new(LazyPerceiveStage::new(
                loader.clone(),
                Some(handle.clone()),
                Handle::current(),
            ));
            Self {
                stage,
                loader,
                handle,
                key,
                server,
                _directory: directory,
            }
        }
        async fn activate(&self) {
            self.handle
                .activate(self.key.expose().as_str().parse().unwrap())
                .await
                .unwrap();
        }
    }
    async fn ensure(stage: &Arc<LazyPerceiveStage>) -> Result<Arc<dyn Stage>, StageError> {
        let stage = stage.clone();
        tokio::task::spawn_blocking(move || stage.ensure_loaded())
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn activation_enables_without_restart() {
        let fixture = Fixture::new().await;
        assert!(ensure(&fixture.stage).await.is_err());
        assert_eq!(fixture.loader.calls.load(Ordering::SeqCst), 0);
        fixture.activate().await;
        let first = ensure(&fixture.stage).await.unwrap();
        let second = ensure(&fixture.stage).await.unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(fixture.loader.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_load_is_not_cached() {
        let loader = Arc::new(FakeLoader {
            calls: AtomicUsize::new(0),
            fail_first: true,
        });
        let stage = Arc::new(LazyPerceiveStage::new(
            loader.clone(),
            None,
            Handle::current(),
        ));
        assert_eq!(
            ensure(&stage).await.err().unwrap().info.message,
            "Model anahtarı alınamadı; lisansı etkinleştirip bağlanın."
        );
        assert!(stage.session.lock().unwrap().is_none());
        assert!(ensure(&stage).await.is_ok());
        assert_eq!(loader.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn expiry_and_deactivation_clear_sessions() {
        let fixture = Fixture::new().await;
        fixture.activate().await;
        let loaded = ensure(&fixture.stage).await.unwrap();
        let weak = Arc::downgrade(&loaded);
        drop(loaded);
        fixture.handle.deactivate().await.unwrap();
        assert!(ensure(&fixture.stage).await.is_err());
        assert!(fixture.stage.session.lock().unwrap().is_none());
        assert!(weak.upgrade().is_none());
        // Etkinleştirme isteği saniye çözünürlüklü zaman damgası ve deterministik imza
        // taşır; aynı saniyedeki ikinci istek sunucuda tekrar saldırısı (425) sayılır.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        fixture.activate().await;
        assert!(ensure(&fixture.stage).await.is_ok());
        assert_eq!(fixture.loader.calls.load(Ordering::SeqCst), 2);
        // Gerçek saatle süre dolumu bu testte beklenmez; bırakma aynı kapıyı sınar.
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unactivated_start_does_not_open_models() {
        let fixture = Fixture::new().await;
        assert_eq!(fixture.loader.calls.load(Ordering::SeqCst), 0);
        let error = ensure(&fixture.stage).await.err().unwrap();
        assert_eq!(error.info.code, ErrorCode::ModelUnavailable);
        assert_eq!(error.info.message, "Lisans etkin değil; model açılamadı.");
        assert_eq!(fixture.loader.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn license_error_never_falls_back_to_plaintext() {
        for error in [Error::KeyUnavailable, Error::LicenseDenied] {
            let result = load_with_fallback::<()>(
                || Err(error),
                || panic!("Lisans reddinde gömülü model denenemez"),
            );
            assert_eq!(result, Err(error));
        }
        for error in [
            Error::Package,
            Error::Decryption,
            Error::Integrity,
            Error::Signature,
            Error::Incompatible,
        ] {
            assert_eq!(load_with_fallback(|| Err(error), || Ok(7)), Ok(7));
        }
        assert_eq!(load_with_fallback(|| Ok(None), || Ok(7)), Ok(7));
        assert_eq!(
            load_with_fallback(|| Ok(Some(8)), || panic!("Gömülü model denenmemeli")),
            Ok(8)
        );
    }

    #[test]
    fn error_mapping_is_fixed_and_safe() {
        for error in [
            Error::Package,
            Error::Signature,
            Error::Integrity,
            Error::KeyUnavailable,
            Error::LicenseDenied,
            Error::Decryption,
            Error::PlaintextForbidden,
            Error::Incompatible,
            Error::UnsupportedType,
            Error::Runtime,
            Error::Gpu,
            Error::Input,
            Error::Internal,
        ] {
            let mapped = model_error(error);
            let expected = match error {
                Error::KeyUnavailable => {
                    "Model anahtarı alınamadı; lisansı etkinleştirip bağlanın."
                }
                Error::LicenseDenied => "Lisans model yüklemeye izin vermiyor.",
                Error::PlaintextForbidden => "Şifresiz model bu sürümde kullanılamaz.",
                _ => "Yüz algılama modeli yüklenemedi.",
            };
            assert_eq!(mapped.info.message, expected);
            assert_eq!(mapped.info.code, ErrorCode::ModelUnavailable);
            assert_eq!(mapped.info.stage, Some(StageKind::Perceive));
            assert!(!mapped.info.retryable);
            assert!(
                mapped.info.file_id.is_none()
                    && mapped.info.view.is_none()
                    && mapped.detail.is_none()
            );
        }
    }
}
