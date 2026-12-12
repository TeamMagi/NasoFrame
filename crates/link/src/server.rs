//! TCP kabul döngüsü, eş adresi süzgeci ve bağlantı sınırları.

use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::Arc,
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
                let acceptor = acceptor.clone();
                let app = router.clone().layer(Extension(peer));
                let config = config.clone();
                tasks.spawn(async move {
                    let _permit = permit;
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
    use super::{bind, is_local_peer};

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
