//! mDNS yalnız adres bulur; güven sabitlenmiş TLS parmak izindedir.
//!
//! Bulunan adresler yalnız başarılı sabitlenmiş TLS el sıkışmasından sonra kaydedilir.

use std::{
    future::Future,
    net::IpAddr,
    pin::Pin,
    time::{Duration, Instant},
};

use mdns_sd::{ServiceDaemon, ServiceEvent};

use crate::offer::is_local_address;

const SERVICE_TYPE: &str = "_nasoframe._tcp.local.";

/// Bulunan ana bilgisayarın adresleri ve kapısı.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// IPv4 önce olacak şekilde sıralanmış, en çok sekiz yerel adres.
    pub addrs: Vec<IpAddr>,
    /// Ana bilgisayarın sıfırdan farklı TLS kapısı.
    pub port: u16,
}

/// Ana bilgisayar bulunamadığında `None` döndüren keşif geleceği.
pub type DiscoverFuture = Pin<Box<dyn Future<Output = Option<Found>> + Send>>;

/// Sunucu kimliğine göre ana bilgisayarın güncel adresini arar.
pub trait Discoverer: Send + Sync + 'static {
    /// Verilen sunucu kimliğini arar; sonuç bir güven doğrulaması değildir.
    fn find(&self, server_id: String) -> DiscoverFuture;
}

/// Testler ve keşfi kapalı kurulumlar için her zaman sonuçsuz keşif.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoDiscovery;

impl Discoverer for NoDiscovery {
    fn find(&self, _server_id: String) -> DiscoverFuture {
        Box::pin(async { None })
    }
}

/// Bloklayıcı ağ işlemlerini Tokio işçi havuzunda yürüten mDNS adres bulucu.
///
/// mDNS yalnız adres bulur; güven sabitlenmiş TLS parmak izindedir.
#[derive(Clone, Copy, Debug)]
pub struct MdnsDiscoverer {
    /// Keşif olaylarını beklemek için ayrılan toplam süre.
    pub timeout: Duration,
}

impl Default for MdnsDiscoverer {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(3),
        }
    }
}

impl Discoverer for MdnsDiscoverer {
    fn find(&self, server_id: String) -> DiscoverFuture {
        let timeout = self.timeout;
        Box::pin(async move {
            tokio::task::spawn_blocking(move || browse(&server_id, timeout))
                .await
                .ok()
                .flatten()
        })
    }
}

// Erken dönüşlerde ve panikte de dinleyiciye kapanış komutları gönderilir.
struct Browsing(ServiceDaemon);

impl Drop for Browsing {
    fn drop(&mut self) {
        let _ = self.0.stop_browse(SERVICE_TYPE);
        let _ = self.0.shutdown();
    }
}

fn browse(server_id: &str, timeout: Duration) -> Option<Found> {
    let started = Instant::now();
    let daemon = Browsing(ServiceDaemon::new().ok()?);
    let events = daemon.0.browse(SERVICE_TYPE).ok()?;
    loop {
        let remaining = timeout.checked_sub(started.elapsed())?;
        if remaining.is_zero() {
            return None;
        }
        let event = events.recv_timeout(remaining).ok()?;
        if let ServiceEvent::ServiceResolved(info) = event {
            if info.get_port() == 0
                || !accepts(
                    server_id,
                    info.get_property_val_str("id"),
                    info.get_fullname(),
                )
            {
                continue;
            }
            let addrs = usable_addresses(info.get_addresses().iter().map(|ip| ip.to_ip_addr()));
            if !addrs.is_empty() {
                return Some(Found {
                    addrs,
                    port: info.get_port(),
                });
            }
        }
    }
}

fn accepts(server_id: &str, id_property: Option<&str>, fullname: &str) -> bool {
    let short_id: String = server_id.chars().take(8).collect();
    id_property == Some(server_id) && fullname.starts_with(&format!("nasoframe-{short_id}."))
}

fn usable_addresses(candidates: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut addresses: Vec<_> = candidates
        .into_iter()
        .filter(|ip| is_local_address(*ip) && !ip.is_unspecified() && !ip.is_multicast())
        .collect();
    addresses.sort_unstable_by_key(|ip| (ip.is_ipv6(), *ip));
    addresses.dedup();
    addresses.truncate(8);
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_matching_identity_and_instance() {
        let id = "0123456789abcdef0123456789abcdef";
        let fullname = "nasoframe-01234567._nasoframe._tcp.local.";
        assert!(accepts(id, Some(id), fullname));
        assert!(!accepts(id, Some("other"), fullname));
        assert!(!accepts(id, None, fullname));
        for wrong in [
            "other-01234567._nasoframe._tcp.local.",
            "nasoframe-89abcdef._nasoframe._tcp.local.",
            "nasoframe-012345678._nasoframe._tcp.local.",
        ] {
            assert!(!accepts(id, Some(id), wrong));
        }
    }

    #[test]
    fn accepts_short_identity_without_byte_slicing() {
        assert!(accepts(
            "abc",
            Some("abc"),
            "nasoframe-abc._nasoframe._tcp.local."
        ));
        assert!(!accepts(
            "abc",
            Some("abc"),
            "nasoframe-abcd._nasoframe._tcp.local."
        ));
        assert!(accepts(
            "çığ",
            Some("çığ"),
            "nasoframe-çığ._nasoframe._tcp.local."
        ));
    }

    #[test]
    fn filters_public_multicast_and_unspecified_addresses() {
        let candidates = [
            "8.8.8.8",
            "2001:4860:4860::8888",
            "224.0.0.1",
            "ff02::1",
            "0.0.0.0",
            "::",
            "::ffff:8.8.8.8",
            "192.168.1.2",
            "fd00::1",
        ];
        let result = usable_addresses(candidates.map(|ip| ip.parse().unwrap()));
        let expected: Vec<IpAddr> = ["192.168.1.2", "fd00::1"]
            .map(|ip| ip.parse().unwrap())
            .to_vec();
        assert_eq!(result, expected);
    }

    #[test]
    fn sorts_ipv4_first_and_removes_duplicates() {
        let candidates = [
            "fd00::2", "10.0.0.2", "::1", "10.0.0.1", "10.0.0.2", "fd00::2",
        ];
        let result = usable_addresses(candidates.map(|ip| ip.parse().unwrap()));
        let expected: Vec<IpAddr> = ["10.0.0.1", "10.0.0.2", "::1", "fd00::2"]
            .map(|ip| ip.parse().unwrap())
            .to_vec();
        assert_eq!(result, expected);
    }

    #[test]
    fn limits_to_eight_after_sorting_and_deduplication() {
        let mut candidates = vec!["fd00::1".parse().unwrap()];
        candidates.extend(
            (1..=10)
                .rev()
                .flat_map(|last| [IpAddr::from([10, 0, 0, last]); 2]),
        );
        let result = usable_addresses(candidates);
        let expected: Vec<_> = (1..=8).map(|last| IpAddr::from([10, 0, 0, last])).collect();
        assert_eq!(result, expected);
        assert!(usable_addresses([]).is_empty());
    }

    #[tokio::test]
    async fn no_discovery_returns_none() {
        assert_eq!(NoDiscovery.find("sentetik-kimlik".into()).await, None);
    }

    #[test]
    fn default_timeout_is_three_seconds() {
        assert_eq!(MdnsDiscoverer::default().timeout, Duration::from_secs(3));
    }
}
