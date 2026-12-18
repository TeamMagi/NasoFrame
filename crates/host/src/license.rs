//! Lisans sunucusuna sınırlı HTTP/1 taşıması ve host lisans yaşam döngüsü.

use std::{sync::Arc, time::Duration};

use http_body_util::{BodyExt, Full};
use hyper::{Request, Uri, body::Bytes, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use naso_api::{LicenseControl, LicenseHandle};
use naso_license::{
    LicenseKey, LicenseManager, LicenseState, LicenseTransport, ManagerError, TransportResponse,
    TrustedKeys,
};
use naso_store::{LicenseStore, StoreError};
use tokio::{net::TcpStream, runtime::Handle, task::JoinHandle};

use crate::{HostConfig, HostError, StoreKey};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 128 * 1024;

/// Toplam süre ve gövde sınırı uygulayan lisans HTTP/1 taşıyıcısı.
pub(crate) struct HttpTransport {
    base: Uri,
    runtime: Handle,
    tls: Arc<rustls::ClientConfig>,
}

fn allowed_path(path: &str) -> bool {
    matches!(
        path,
        "/v1/activate" | "/v1/refresh" | "/v1/deactivate" | "/v1/model-keys"
    )
}

fn parse_url(url: &str) -> Result<Uri, HostError> {
    let uri: Uri = url.parse().map_err(|_| HostError::License)?;
    let host = uri.host().ok_or(HostError::License)?;
    let authority = uri.authority().ok_or(HostError::License)?;
    rustls::pki_types::ServerName::try_from(host.trim_start_matches('[').trim_end_matches(']'))
        .map_err(|_| HostError::License)?;
    // Köşeli parantez yalnız IPv6 adresi için geçerlidir; yukarıdaki ad denetimi
    // parantez içindeki herhangi bir alan adını da kabul eder.
    if let Some(inner) = host.strip_prefix('[')
        && inner
            .strip_suffix(']')
            .and_then(|inner| inner.parse::<std::net::Ipv6Addr>().ok())
            .is_none()
    {
        return Err(HostError::License);
    }
    let port_suffix = &authority.as_str()[host.len()..];
    let allowed_scheme = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => matches!(host, "127.0.0.1" | "[::1]" | "localhost"),
        _ => false,
    };
    if host.is_empty()
        || (!port_suffix.is_empty() && uri.port_u16().is_none())
        || url.contains(['?', '#', '@', '\\'])
        || !allowed_scheme
    {
        return Err(HostError::License);
    }
    Ok(uri)
}

impl HttpTransport {
    fn new(url: &str) -> Result<Self, HostError> {
        let base = parse_url(url)?;
        let mut roots = rustls::RootCertStore::empty();
        // Sistem deposunda rustls'in okuyamadığı eski sertifikalar bulunabilir; bunlar
        // atlanır. Hiç kök yoksa uygulama yine açılır, yalnız TLS bağlantısı başarısız olur.
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        // ring bilerek kullanılır (`link` ile aynı gerekçe): diğer sağlayıcı aws-lc lisans
        // ilkesi gereği yasaktır. Uyarının tek gerekçesi ring'de kuantum sonrası anahtar
        // değişimi olmamasıdır.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| HostError::License)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            base,
            runtime: Handle::current(),
            tls: Arc::new(tls),
        })
    }

    async fn request(&self, path: &str, json: &[u8]) -> Result<TransportResponse, ()> {
        if !allowed_path(path) {
            return Err(());
        }
        let host = self.base.host().ok_or(())?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let secure = self.base.scheme_str() == Some("https");
        let port = self
            .base
            .port_u16()
            .unwrap_or(if secure { 443 } else { 80 });
        let stream = TcpStream::connect((host, port)).await.map_err(|_| ())?;
        if !secure && !stream.peer_addr().map_err(|_| ())?.ip().is_loopback() {
            return Err(());
        }
        let path = format!("{}{path}", self.base.path().trim_end_matches('/'));
        let authority = self.base.authority().ok_or(())?.as_str();
        let request = Request::post(path)
            .header(header::HOST, authority)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .header(header::CONNECTION, "close")
            .body(Full::new(Bytes::copy_from_slice(json)))
            .map_err(|_| ())?;
        if secure {
            let name = rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| ())?;
            let stream = tokio_rustls::TlsConnector::from(Arc::clone(&self.tls))
                .connect(name, stream)
                .await
                .map_err(|_| ())?;
            exchange(TokioIo::new(stream), request).await
        } else {
            exchange(TokioIo::new(stream), request).await
        }
    }
}

async fn exchange<I>(io: I, request: Request<Full<Bytes>>) -> Result<TransportResponse, ()>
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let (mut sender, connection) = http1::handshake(io).await.map_err(|_| ())?;
    // Bağlantı görevi zaman aşımında da bırakılır; açık soket yetim kalmaz.
    struct ConnectionTask(JoinHandle<()>);
    impl Drop for ConnectionTask {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _connection = ConnectionTask(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let response = sender.send_request(request).await.map_err(|_| ())?;
    let status = response.status().as_u16();
    if status != 204
        && !response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
            })
    {
        return Err(());
    }
    let mut incoming = response.into_body();
    let mut body = Vec::new();
    while let Some(frame) = incoming.frame().await {
        let frame = frame.map_err(|_| ())?;
        if let Some(data) = frame.data_ref() {
            if data.len() > MAX_BODY - body.len() {
                return Err(());
            }
            body.extend_from_slice(data);
        }
    }
    Ok(TransportResponse {
        status,
        body: body.into(),
    })
}

impl LicenseTransport for HttpTransport {
    type Error = ();

    fn post(&mut self, path: &str, json: &[u8]) -> Result<TransportResponse, Self::Error> {
        // LicenseHandle bu senkron yöntemi yalnız spawn_blocking içinde çağırır.
        self.runtime.block_on(async {
            tokio::time::timeout(REQUEST_TIMEOUT, self.request(path, json))
                .await
                .map_err(|_| ())?
        })
    }
}

struct InvalidControl;

impl LicenseControl for InvalidControl {
    fn status(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        Ok(LicenseState::Invalid)
    }
    fn activate(&mut self, _: LicenseKey, _: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::InvalidRecord)
    }
    fn refresh(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::InvalidRecord)
    }
    fn deactivate(&mut self, _: i64) -> Result<LicenseState, ManagerError> {
        Err(ManagerError::InvalidRecord)
    }
}

/// Lisans denetleyicisini ortak veri dizini ve depo anahtarıyla açar.
pub(crate) fn open(config: &HostConfig) -> Result<Option<LicenseHandle>, HostError> {
    let Some(license) = &config.license else {
        return Ok(None);
    };
    // Kayıt bozuk olsa bile hatalı yapılandırma denetimi kapatamaz.
    TrustedKeys::from_hex(&[&license.server_public_key]).map_err(|_| HostError::License)?;
    let transport = HttpTransport::new(&license.server_url)?;
    let store = match &config.store_key {
        StoreKey::Keychain => LicenseStore::open(&config.data_dir),
        StoreKey::Fixed(key) => LicenseStore::open_with_key(&config.data_dir, key),
    };
    let store = match store {
        Ok(store) => store,
        Err(StoreError::InUse) => return Err(HostError::AlreadyRunning),
        // Lisans kaydına özgü her hata (bozuk kayıt, erişim reddi) yalnız yeni işi kapatır;
        // ortak anahtar ya da dizin sorunu varsa diğer depolar açılırken ayrıca bildirilir.
        Err(_) => return Ok(Some(LicenseHandle::new(InvalidControl))),
    };
    match LicenseManager::new(
        store,
        transport,
        Some(&license.server_public_key),
        env!("CARGO_PKG_VERSION"),
    ) {
        Ok(manager) => Ok(Some(LicenseHandle::new(manager))),
        Err(ManagerError::InvalidRecord | ManagerError::Storage) => {
            Ok(Some(LicenseHandle::new(InvalidControl)))
        }
        Err(_) => Err(HostError::License),
    }
}

/// İlk dakika sonunda başlayıp her on iki saatte lisansı yeniler.
pub(crate) fn renewal(handle: LicenseHandle) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(60),
            Duration::from_secs(12 * 60 * 60),
        );
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            match handle.status().await {
                Ok(LicenseState::Disabled | LicenseState::Missing) => {}
                Ok(_) => {
                    if handle.refresh().await.is_err() {
                        tracing::warn!("Lisans yenilenemedi.");
                    }
                }
                Err(_) => tracing::warn!("Lisans durumu okunamadı."),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{allowed_path, parse_url};

    #[test]
    fn transport_paths_are_explicitly_allowed() {
        for (path, expected) in [
            ("/v1/activate", true),
            ("/v1/refresh", true),
            ("/v1/deactivate", true),
            ("/v1/model-keys", true),
            ("/v1/model-keys/", false),
            ("/v1/model-keys?x=1", false),
            ("/v1/other", false),
            ("/v1/../model-keys", false),
            ("", false),
        ] {
            assert_eq!(allowed_path(path), expected, "{path}");
        }
    }
    use crate::LicenseConfig;

    #[test]
    fn build_settings_must_be_present_together() {
        for (url, key) in [
            (None, None),
            (Some(""), Some("")),
            (None, Some("")),
            (Some(""), None),
        ] {
            assert!(matches!(LicenseConfig::from_options(url, key), Ok(None)));
        }
        assert!(matches!(
            LicenseConfig::from_options(Some("https://license.example"), Some("key")),
            Ok(Some(_))
        ));
        for (url, key) in [
            (Some("https://license.example"), None),
            (None, Some("key")),
            (Some(""), Some("key")),
            (Some("https://license.example"), Some("")),
        ] {
            assert!(matches!(
                LicenseConfig::from_options(url, key),
                Err(crate::HostError::License)
            ));
        }
    }

    #[test]
    fn urls_require_tls_except_explicit_loopback() {
        for url in [
            "https://license.example",
            "https://license.example/prefix/",
            "http://127.0.0.1:123",
            "http://[::1]:123",
            "http://localhost:123",
        ] {
            assert!(parse_url(url).is_ok(), "{url}");
        }
        for url in [
            "http://example.com",
            "http://127.0.0.2",
            "http://localhost.evil",
            "http://2130706433",
            "https://user:secret@example.com",
            "https://example.com?secret",
            "https://example.com#fragment",
            "file:///tmp",
            "//example.com",
            "https://example.com/?",
            "https://example.com/#",
            "https://example.com:abc",
            "https://example.com:70000",
            "https://example.com:",
            "https://[invalid]",
        ] {
            assert!(parse_url(url).is_err(), "{url}");
        }
    }
}
