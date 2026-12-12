//! `_nasoframe._tcp.local.` ilanı. mDNS yalnız adres bulur; güven parmak izindedir.

use std::net::IpAddr;

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};

const SERVICE_TYPE: &str = "_nasoframe._tcp.local.";

/// Yaşadığı sürece süren ilan.
pub(crate) struct Discovery {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Discovery {
    pub(crate) fn start(server_id: &str, bind: IpAddr, port: u16) -> Result<Self, mdns_sd::Error> {
        let info = service_info(server_id, bind, port)?;
        let fullname = info.get_fullname().to_owned();
        let daemon = ServiceDaemon::new()?;
        if let Err(error) = daemon.register(info) {
            let _ = daemon.shutdown();
            return Err(error);
        }
        Ok(Self { daemon, fullname })
    }
}

/// Örnek ve ana makine adı `nasoframe-<id8>`; bilgisayar ya da kullanıcı adı yayınlanmaz.
fn service_info(server_id: &str, bind: IpAddr, port: u16) -> Result<ServiceInfo, mdns_sd::Error> {
    let name = format!("nasoframe-{}", server_id.get(..8).unwrap_or(server_id));
    let host = format!("{name}.local.");
    let address = if bind.is_unspecified() {
        String::new()
    } else {
        bind.to_string()
    };
    let properties = [("v", "1"), ("id", server_id)];
    let mut info = ServiceInfo::new(
        SERVICE_TYPE,
        &name,
        &host,
        address.as_str(),
        port,
        &properties[..],
    )?;
    if bind.is_unspecified() {
        // Ağ değişince (Wi-Fi, USB internet paylaşımı) adresler kendiliğinden güncellenir.
        info = info.enable_addr_auto();
        if bind.is_ipv4() {
            info.set_interfaces(vec![IfKind::IPv4]);
        }
    }
    Ok(info)
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ağa hiçbir şey gönderilmez: yalnız ilan edilecek kayıt denetlenir.
    #[test]
    fn announcement_exposes_only_the_short_server_id() {
        let id = "0123456789abcdef0123456789abcdef";
        let info = service_info(id, IpAddr::from([0, 0, 0, 0]), 4321).unwrap();
        assert_eq!(
            info.get_fullname(),
            "nasoframe-01234567._nasoframe._tcp.local."
        );
        assert_eq!(info.get_hostname(), "nasoframe-01234567.local.");
        assert_eq!(info.get_port(), 4321);
        assert_eq!(info.get_property_val_str("v"), Some("1"));
        assert_eq!(info.get_property_val_str("id"), Some(id));
        assert!(info.is_addr_auto());
        let fixed = service_info(id, IpAddr::from([192, 168, 1, 2]), 4321).unwrap();
        assert!(!fixed.is_addr_auto());
    }
}
