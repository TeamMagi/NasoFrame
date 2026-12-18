//! HTTP sunucusunu yalnız loopback adreslerinde açan yardımcılar.

use std::{io, net::SocketAddr};

use crate::{AppState, router};

/// Geliştirme sunucusunun varsayılan dinleme adresi.
pub const DEFAULT_ADDR: &str = "127.0.0.1:48080";

/// Dinleme adresi hatası.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AddrError {
    /// Metin `IP:port` biçiminde değil; sunucu adı kabul edilmez.
    #[error("Adres `IP:port` biçiminde olmalı (örn. 127.0.0.1:48080).")]
    Invalid,
    /// IP loopback değil.
    #[error("Yalnız loopback adresine (127.0.0.0/8 veya ::1) bağlanılabilir.")]
    NotLoopback,
}

/// `IP:port` metnini çözer; IP loopback değilse `NotLoopback` döner.
///
/// 127.0.0.0/8 aralığı kabul edilir; ancak Host denetimi yalnız `localhost`, `127.0.0.1` ve
/// `[::1]` adlarını tanıdığından `127.0.0.1` ve `::1` dışındaki adreslerde sunucu açılır
/// ama bütün istekler 403 alır.
pub fn parse_listen_addr(raw: &str) -> Result<SocketAddr, AddrError> {
    let addr = raw.parse::<SocketAddr>().map_err(|_| AddrError::Invalid)?;
    if !addr.ip().is_loopback() {
        return Err(AddrError::NotLoopback);
    }
    Ok(addr)
}

/// Dinleme adresinin loopback olduğunu doğrular.
pub(crate) fn ensure_loopback(addr: SocketAddr) -> io::Result<()> {
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            AddrError::NotLoopback,
        ));
    }
    Ok(())
}

/// Yalnız loopback'e bağlanır; başka adreste bağlanmadan `InvalidInput` hatası verir.
pub async fn bind(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    ensure_loopback(addr)?;
    tokio::net::TcpListener::bind(addr).await
}

/// API'yi sunar; kapanış bildirimi sonrası yeni bağlantıları durdurup açık bağlantıları bekler.
/// Dinleyici loopback değilse `InvalidInput` hatası verir.
pub async fn serve<F>(
    listener: tokio::net::TcpListener,
    state: AppState,
    shutdown: F,
) -> std::io::Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    ensure_loopback(listener.local_addr()?)?;
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
}
