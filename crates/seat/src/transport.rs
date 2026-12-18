use std::{
    net::{IpAddr, SocketAddr},
    sync::atomic::Ordering,
    time::Duration,
};

use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::client::TlsStream;

use crate::{Offer, SeatError, SeatRecord, tls};

/// Kod veya cihaz belirteci içermeyen TLS bağlantı hedefi.
#[derive(Clone, Debug)]
pub struct Target {
    /// Ana bilgisayarın küçük onaltılık kimliği.
    pub server_id: String,
    /// TLS dinleyicisinin kapısı.
    pub port: u16,
    /// Denenecek IP adresleri, tercih sırasıyla.
    pub addrs: Vec<IpAddr>,
    /// Sabitlenen SPKI SHA-256 özetinin base64 gösterimi.
    pub spki: String,
}

impl Target {
    /// Teklifin yalnız bağlantı için gereken açık alanlarını kopyalar.
    pub fn from_offer(offer: &Offer) -> Self {
        Self {
            server_id: offer.server_id.clone(),
            port: offer.port,
            addrs: offer.addrs.clone(),
            spki: offer.spki.clone(),
        }
    }

    /// Kaydın yalnız bağlantı için gereken açık alanlarını kopyalar.
    pub fn from_record(record: &SeatRecord) -> Self {
        Self {
            server_id: record.server_id.clone(),
            port: record.port,
            addrs: record.addrs.clone(),
            spki: record.spki.clone(),
        }
    }
}

/// Her adres için ayrı uygulanan TCP ve TLS süre sınırları.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// TCP bağlantısının süre sınırı.
    pub connect: Duration,
    /// TLS el sıkışmasının süre sınırı.
    pub handshake: Duration,
    /// İstek gönderme ve yanıtı okuma işlemlerinin toplam süre sınırı.
    pub request: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(3),
            handshake: Duration::from_secs(5),
            request: Duration::from_secs(10),
        }
    }
}

/// Adresleri sırayla dener; ilk doğrulanmış TLS akışını ve çalışan adresi döndürür.
/// Hiçbiri çalışmazsa kimlik uyuşmazlığı diğer bağlantı hatalarına göre önceliklidir.
pub async fn connect(
    target: &Target,
    timeouts: Timeouts,
) -> Result<(TlsStream<TcpStream>, SocketAddr), SeatError> {
    let (connector, mismatch) = tls::connector(&target.spki)?;
    let name = tls::server_name(&target.server_id)?;
    for ip in &target.addrs {
        let address = SocketAddr::new(*ip, target.port);
        let Ok(Ok(tcp)) = timeout(timeouts.connect, TcpStream::connect(address)).await else {
            continue;
        };
        if let Ok(Ok(stream)) =
            timeout(timeouts.handshake, connector.connect(name.clone(), tcp)).await
        {
            return Ok((stream, address));
        }
    }
    if mismatch.load(Ordering::Relaxed) {
        Err(SeatError::IdentityChanged)
    } else {
        Err(SeatError::Unreachable)
    }
}
