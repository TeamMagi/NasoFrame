//! TCP kabul döngüsü, eş adresi süzgeci ve bağlantı sınırları.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use rustls::ServerConfig;
use tokio::{
    net::TcpListener,
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;

use crate::{LinkConfig, LinkError};

const ACCEPT_RETRY: Duration = Duration::from_millis(100);
const CONNECTIONS_PER_SOURCE: usize = 8;

/// İzinler el sıkışmasından bağlantı kapanana kadar tutulur. Son izin bırakılınca
/// adres silinir; zamanla yeni kaynak adresleri bellekte birikmez.
#[derive(Default)]
struct SourceLimits(Mutex<HashMap<IpAddr, usize>>);

impl SourceLimits {
    fn counts(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        match self.0.lock() {
            Ok(counts) => counts,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn acquire(self: &Arc<Self>, address: IpAddr) -> Option<SourcePermit> {
        let address = match address {
            IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or(address, IpAddr::V4),
            address => address,
        };
        let mut counts = self.counts();
        let count = counts.entry(address).or_default();
        if *count >= CONNECTIONS_PER_SOURCE {
            return None;
        }
        *count += 1;
        Some(SourcePermit {
            limits: self.clone(),
            address,
        })
    }
}

struct SourcePermit {
    limits: Arc<SourceLimits>,
    address: IpAddr,
}

impl Drop for SourcePermit {
    fn drop(&mut self) {
        let mut counts = self.limits.counts();
        if let Some(count) = counts.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.address);
            }
        }
    }
}

/// İstenen kapı kullanılamıyorsa işletim sisteminin seçtiği kapıya bağlanır.
pub(crate) async fn bind(mut address: SocketAddr) -> Result<TcpListener, LinkError> {
    match TcpListener::bind(address).await {
        Ok(listener) => Ok(listener),
        // Windows'ta ayrılmış kapı aralığı (Hyper-V) "dolu" yerine izin hatası verir.
        Err(error)
            if address.port() != 0
                && matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
        {
            address.set_port(0);
            Ok(TcpListener::bind(address).await?)
        }
        Err(error) => Err(error.into()),
    }
}

/// `stop` bildirilene kadar bağlantı kabul eder; çıkarken açık bağlantıları keser.
pub(crate) async fn run(
    listener: TcpListener,
    tls: Arc<ServerConfig>,
    router: Router,
    config: LinkConfig,
    mut stop: watch::Receiver<bool>,
) {
    let semaphore = Arc::new(Semaphore::new(config.max_connections));
    let sources = Arc::new(SourceLimits::default());
    let acceptor = TlsAcceptor::from(tls);
    let mut tasks = JoinSet::new();
    loop {
        if *stop.borrow() {
            break;
        }
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            accepted = listener.accept() => {
                // Geçici hata (kopan bağlantı, tanıtıcı sınırı) dinleyiciyi düşürmez.
                let Ok((stream, peer)) = accepted else {
                    sleep(ACCEPT_RETRY).await;
                    continue;
                };
                if !is_local_peer(peer.ip()) {
                    continue;
                }
                let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                    continue;
                };
                let Some(source_permit) = sources.acquire(peer.ip()) else {
                    continue;
                };
                let acceptor = acceptor.clone();
                let app = router.clone().layer(Extension(peer));
                let config = config.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let _source_permit = source_permit;
                    let Ok(Ok(tls)) = timeout(config.tls_timeout, acceptor.accept(stream)).await
                    else {
                        return;
                    };
                    let mut builder = http1::Builder::new();
                    builder.timer(TokioTimer::new());
                    // Açık kalan boş bağlantıda sonraki isteğin beklenmesi de bu süreye dahildir.
                    builder.header_read_timeout(config.header_timeout);
                    builder.max_buf_size(config.max_header_bytes);
                    builder.max_headers(64);
                    let _ = builder
                        .serve_connection(TokioIo::new(tls), TowerToHyperService::new(app))
                        .await;
                });
            }
        }
    }
    tasks.shutdown().await;
}

/// Yalnız özel (RFC 1918, fc00::/7), yerel bağlantı (169.254/16, fe80::/10) ve loopback
/// eş adreslerine izin verir. IPv4 eşlenmiş IPv6 adresleri IPv4 kurallarıyla değerlendirilir.
pub fn is_local_peer(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_local_peer(IpAddr::V4(ip)),
            None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceLimits, bind, is_local_peer};
    use std::{net::IpAddr, sync::Arc};

    #[test]
    fn source_limit_is_eight_normalizes_mapped_addresses_and_releases_entries() {
        let limits = Arc::new(SourceLimits::default());
        let source: IpAddr = "192.168.1.2".parse().unwrap();
        let mapped: IpAddr = "::ffff:192.168.1.2".parse().unwrap();
        let other: IpAddr = "192.168.1.3".parse().unwrap();
        let mut permits: Vec<_> = (0..8).map(|_| limits.acquire(source).unwrap()).collect();
        assert!(limits.acquire(source).is_none());
        assert!(limits.acquire(mapped).is_none());
        let other_permit = limits.acquire(other).unwrap();
        drop(permits.pop());
        let replacement = limits.acquire(mapped).unwrap();
        assert!(limits.acquire(source).is_none());
        drop(replacement);
        drop(permits);
        assert!(!limits.counts().contains_key(&source));
        drop(other_permit);
        assert!(limits.counts().is_empty());
    }

    #[tokio::test]
    async fn source_permit_is_released_when_a_connection_task_is_aborted() {
        let limits = Arc::new(SourceLimits::default());
        let source: IpAddr = "127.0.0.1".parse().unwrap();
        let permit = limits.acquire(source).unwrap();
        let (started, receive) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _permit = permit;
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        receive.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(limits.counts().is_empty());
    }

    #[tokio::test]
    async fn ninth_connection_is_closed_before_tls_handshake() {
        use crate::{LinkConfig, LinkService};
        use naso_store::{FileStore, LinkStore};
        use std::{net::SocketAddr, time::Duration};
        use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};

        let directory = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        let files = Arc::new(FileStore::open_with_key(directory.path(), &[9; 32]).unwrap());
        let config = LinkConfig {
            bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            mdns: false,
            tls_timeout: Duration::from_secs(60),
            ..LinkConfig::default()
        };
        let service = LinkService::open(store, files, config).await.unwrap();
        service.start_pairing().await.unwrap();
        let address = service.local_addr().await.unwrap();
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(TcpStream::connect(address).await.unwrap());
        }
        let mut refused = TcpStream::connect(address).await.unwrap();
        let mut byte = [0; 1];
        let closed = timeout(Duration::from_secs(5), refused.read(&mut byte))
            .await
            .unwrap();
        // Windows may report a reset instead of EOF when the accepted socket closes.
        assert!(matches!(closed, Ok(0)) || closed.is_err());
        drop(held);
        service.shutdown().await;
    }

    #[test]
    fn peer_allowlist_has_no_public_or_unspecified_addresses() {
        for address in [
            "127.0.0.1",
            "10.2.3.4",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.2.3",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "::ffff:192.168.1.1",
        ] {
            assert!(is_local_peer(address.parse().unwrap()), "{address}");
        }
        for address in [
            "0.0.0.0",
            "8.8.8.8",
            "100.64.0.1",
            "172.32.0.1",
            "192.0.0.1",
            "::",
            "2001:4860:4860::8888",
            "fec0::1",
            "ff02::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_local_peer(address.parse().unwrap()), "{address}");
        }
    }

    #[tokio::test]
    async fn a_busy_port_falls_back_to_another_one() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = taken.local_addr().unwrap();
        let listener = bind(address).await.unwrap();
        assert_ne!(listener.local_addr().unwrap().port(), address.port());
    }
}
