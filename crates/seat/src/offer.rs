use std::{fmt, net::IpAddr};

use data_encoding::{BASE64, BASE64URL_NOPAD};
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::SeatError;

/// QR'dan alınan, yalnız koltuk eşleştirmesine ait teklif.
pub struct Offer {
    /// Ana bilgisayarın 128 bit küçük onaltılık kimliği.
    pub server_id: String,
    /// TLS dinleyicisinin kapısı.
    pub port: u16,
    /// Denenecek yerel IP adresleri, tercih sırasıyla.
    pub addrs: Vec<IpAddr>,
    /// SPKI SHA-256 özetinin standart base64 gösterimi.
    pub spki: String,
    /// Tek kullanımlık eşleştirme kodu; bırakıldığında sıfırlanır.
    pub code: Zeroizing<String>,
    /// Geçerlilik sonu, Unix saniyesi.
    pub expires_at: u64,
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("server_id", &self.server_id)
            .field("port", &self.port)
            .field("addrs", &self.addrs)
            .field("spki", &self.spki)
            .field("code", &"<gizli>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireOffer {
    v: u64,
    kind: Option<String>,
    id: String,
    port: u16,
    addrs: Vec<IpAddr>,
    spki: String,
    code: String,
    exp: u64,
}

impl Drop for WireOffer {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}

impl Offer {
    /// Tam URI'yi ve alanlarını doğrular; süreyi verilen Unix saniyesiyle karşılaştırır.
    pub fn parse(uri: &str, now: u64) -> Result<Self, SeatError> {
        let encoded = uri
            .strip_prefix("nasoframe://pair?d=")
            .filter(|data| data.len() <= 4096)
            .ok_or(SeatError::InvalidOffer)?;
        let bytes = Zeroizing::new(
            BASE64URL_NOPAD
                .decode(encoded.as_bytes())
                .map_err(|_| SeatError::InvalidOffer)?,
        );
        let mut wire: WireOffer =
            serde_json::from_slice(&bytes).map_err(|_| SeatError::InvalidOffer)?;
        if wire.v != 2 || wire.kind.as_deref() != Some("seat") {
            return Err(SeatError::WrongOfferKind);
        }
        if !is_id(&wire.id)
            || !is_id(&wire.code)
            || wire.port == 0
            || !valid_addresses(&wire.addrs)
            || !valid_spki(&wire.spki)
        {
            return Err(SeatError::InvalidOffer);
        }
        if wire.exp <= now {
            return Err(SeatError::OfferExpired);
        }
        Ok(Self {
            server_id: std::mem::take(&mut wire.id),
            port: wire.port,
            addrs: std::mem::take(&mut wire.addrs),
            spki: std::mem::take(&mut wire.spki),
            code: Zeroizing::new(std::mem::take(&mut wire.code)),
            expires_at: wire.exp,
        })
    }
}

/// Küçük onaltılık 128 bit kimlik veya kod biçimini denetler.
pub(crate) fn is_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Standart base64 gösteriminin tam 32 baytlık özet taşıdığını denetler.
pub(crate) fn valid_spki(value: &str) -> bool {
    value.len() == 44
        && BASE64
            .decode(value.as_bytes())
            .is_ok_and(|bytes| bytes.len() == 32)
}

/// Teklif ve kayıttaki adres sayısını ve yerel adres kümesini denetler.
pub(crate) fn valid_addresses(addresses: &[IpAddr]) -> bool {
    (1..=8).contains(&addresses.len()) && addresses.iter().copied().all(is_local_address)
}

/// Sunucunun yerel eş izin kümesini DNS çözümlemesi olmadan uygular.
pub(crate) fn is_local_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_local_address(IpAddr::V4(ip)),
            None => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn payload() -> Value {
        json!({"v":2,"kind":"seat","id":"0123456789abcdef0123456789abcdef",
            "port":47821,"addrs":["127.0.0.1"],"spki":BASE64.encode(&[7;32]),
            "code":"abcdef0123456789abcdef0123456789","exp":101})
    }

    fn uri(value: &Value) -> String {
        format!(
            "nasoframe://pair?d={}",
            BASE64URL_NOPAD.encode(&serde_json::to_vec(value).unwrap())
        )
    }

    #[test]
    fn valid_and_redacted() {
        let offer = Offer::parse(&uri(&payload()), 100).unwrap();
        assert_eq!(offer.server_id, "0123456789abcdef0123456789abcdef");
        assert_eq!(offer.port, 47821);
        assert_eq!(offer.expires_at, 101);
        assert!(!format!("{offer:?}").contains(offer.code.as_str()));
    }

    #[test]
    fn wrong_kind_and_version() {
        for (version, kind) in [
            (1, Some("seat")),
            (1, None),
            (2, None),
            (2, Some("phone")),
            (3, Some("seat")),
        ] {
            let mut value = payload();
            value["v"] = json!(version);
            if let Some(kind) = kind {
                value["kind"] = json!(kind);
            } else {
                value.as_object_mut().unwrap().remove("kind");
            }
            assert!(matches!(
                Offer::parse(&uri(&value), 100),
                Err(SeatError::WrongOfferKind)
            ));
        }
    }

    #[test]
    fn invalid_fields() {
        for (field, bad) in [
            ("extra", json!(true)),
            ("code", json!("1234")),
            ("id", json!("ABCDEF0123456789abcdef0123456789")),
            ("port", json!(0)),
            ("addrs", json!([])),
            ("addrs", json!(vec!["127.0.0.1"; 9])),
            ("addrs", json!(["8.8.8.8"])),
            ("spki", json!("invalid")),
        ] {
            let mut value = payload();
            value[field] = bad;
            assert!(
                matches!(
                    Offer::parse(&uri(&value), 100),
                    Err(SeatError::InvalidOffer)
                ),
                "{field}"
            );
        }
        for text in [
            "nasoframe://pair?d=!".to_owned(),
            "https://pair?d=abc".to_owned(),
            format!("nasoframe://pair?d={}", "A".repeat(5 * 1024)),
            format!("{}=", uri(&payload())),
        ] {
            assert!(matches!(
                Offer::parse(&text, 100),
                Err(SeatError::InvalidOffer)
            ));
        }
    }

    #[test]
    fn expiration_is_strict() {
        for now in [101, 102] {
            assert!(matches!(
                Offer::parse(&uri(&payload()), now),
                Err(SeatError::OfferExpired)
            ));
        }
    }

    #[test]
    fn local_address_table_matches_server() {
        for (expected, addresses) in [
            (
                true,
                vec![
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
                ],
            ),
            (
                false,
                vec![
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
                ],
            ),
        ] {
            for address in addresses {
                let ip = address.parse().unwrap();
                assert_eq!(is_local_address(ip), expected, "{address}");
                assert_eq!(
                    is_local_address(ip),
                    naso_link::is_local_peer(ip),
                    "{address}"
                );
            }
        }
    }
}
