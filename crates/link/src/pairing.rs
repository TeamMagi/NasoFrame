//! Tek kullanımlık eşleştirme kodu, QR yükü ve deneme sınırı.

use std::{collections::HashMap, net::IpAddr};

use data_encoding::BASE64URL_NOPAD;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::{DeviceKind, LinkError, secret::sha256};

const PAIR_SECONDS: u64 = 300;
const WINDOW_SECONDS: u64 = 60;
const ATTEMPTS_PER_SOURCE: u32 = 5;
const ATTEMPTS_TOTAL: u32 = 30;
const MAX_AUTH_SOURCES: usize = 4096;

/// Kimlik doğrulama hatalarını kaynak başına sabit 60 saniyelik pencerede tutar.
#[derive(Default)]
pub(crate) struct AuthFailures {
    started: u64,
    sources: HashMap<IpAddr, u32>,
}

impl AuthFailures {
    fn reset_window(&mut self, now: u64) {
        if now
            .checked_sub(self.started)
            .is_none_or(|age| age >= WINDOW_SECONDS)
        {
            self.started = now;
            self.sources.clear();
        }
    }

    /// Kaynak sınırdaysa yeni kimlik doğrulama işlemini engeller.
    pub(crate) fn blocked(&mut self, source: IpAddr, now: u64, limit: u32) -> bool {
        self.reset_window(now);
        self.sources
            .get(&source.to_canonical())
            .copied()
            .unwrap_or(0)
            >= limit
    }

    /// Başarısızlığı sayar; yeni kaynaklar için bellek kullanımını sınırlar.
    pub(crate) fn record(&mut self, source: IpAddr, now: u64) {
        self.reset_window(now);
        let source = source.to_canonical();
        if self.sources.len() >= MAX_AUTH_SOURCES && !self.sources.contains_key(&source) {
            return;
        }
        let count = self.sources.entry(source).or_default();
        *count = count.saturating_add(1);
    }
}

/// Açık eşleştirme; kodun yalnız özeti tutulur.
pub(crate) struct Pairing {
    hash: [u8; 32],
    pub(crate) expires_at: u64,
    /// Yönetici tarafından seçilen cihaz türü.
    pub(crate) kind: DeviceKind,
    /// Eşleştirme anında denetlenecek canlı koltuk sınırı.
    pub(crate) seat_limit: Option<usize>,
}

impl Pairing {
    pub(crate) fn new(code: &str, now: u64, kind: DeviceKind, seat_limit: Option<usize>) -> Self {
        Self {
            hash: sha256(code.as_bytes()),
            expires_at: now.saturating_add(PAIR_SECONDS),
            kind,
            seat_limit,
        }
    }

    pub(crate) fn is_open(&self, now: u64) -> bool {
        now < self.expires_at
    }

    pub(crate) fn accepts(&self, code: &str, now: u64) -> bool {
        self.is_open(now) && self.hash == sha256(code.as_bytes())
    }
}

/// Sabit pencereli deneme sınırı: kaynak başına ve toplam. Kodu iptal etmez.
#[derive(Default)]
pub(crate) struct RateLimit {
    started: u64,
    total: u32,
    sources: HashMap<IpAddr, u32>,
}

impl RateLimit {
    /// Sınır aşılmadıysa denemeyi sayıp `true` döner; reddedilen deneme sayılmaz.
    pub(crate) fn allow(&mut self, source: IpAddr, now: u64) -> bool {
        // Saat geri giderse de yeni pencere açılır.
        if now
            .checked_sub(self.started)
            .is_none_or(|age| age >= WINDOW_SECONDS)
        {
            self.started = now;
            self.total = 0;
            self.sources.clear();
        }
        // Toplam sınır önce denetlenir; böylece harita en çok `ATTEMPTS_TOTAL` kaynak tutar.
        if self.total >= ATTEMPTS_TOTAL {
            return false;
        }
        let count = self.sources.entry(source.to_canonical()).or_default();
        if *count >= ATTEMPTS_PER_SOURCE {
            return false;
        }
        *count += 1;
        self.total += 1;
        true
    }
}

/// QR ile telefona aktarılacak tek kullanımlık eşleştirme bilgisi.
/// Gizli kod içerdiğinden hata ayıklama çıktısı üretilmez.
pub struct PairingTicket {
    /// ADR 0015 biçimindeki `nasoframe://pair?d=...` URI'si.
    pub payload_uri: String,
    /// URI'yi taşıyan SVG QR görüntüsü.
    pub svg: String,
    /// Kodun geçerlilik sonu, Unix saniyesi.
    pub expires_at: u64,
}

/// ADR 0015 QR yükü.
#[derive(Serialize)]
pub(crate) struct Offer<'a> {
    pub(crate) v: u8,
    /// Yalnız ikinci sürüm koltuk teklifinde gönderilen tür.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<&'a str>,
    pub(crate) id: &'a str,
    pub(crate) port: u16,
    pub(crate) addrs: &'a [IpAddr],
    pub(crate) spki: &'a str,
    pub(crate) code: &'a str,
    pub(crate) exp: u64,
}

impl Offer<'_> {
    pub(crate) fn ticket(&self) -> Result<PairingTicket, LinkError> {
        let json = Zeroizing::new(serde_json::to_vec(self).map_err(|_| LinkError::Crypto)?);
        let payload_uri = format!("nasoframe://pair?d={}", BASE64URL_NOPAD.encode(&json));
        let svg = qrcode::QrCode::new(payload_uri.as_bytes())
            .map_err(|_| LinkError::Crypto)?
            .render::<qrcode::render::svg::Color>()
            .build();
        Ok(PairingTicket {
            payload_uri,
            svg,
            expires_at: self.exp,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(last: u8) -> IpAddr {
        IpAddr::from([192, 168, 1, last])
    }

    #[test]
    fn auth_failures_block_only_after_the_limit_and_reset_after_sixty_seconds() {
        let mut failures = AuthFailures::default();
        for _ in 0..30 {
            assert!(!failures.blocked(source(1), 1000, 30));
            failures.record(source(1), 1000);
        }
        assert!(failures.blocked(source(1), 1059, 30));
        assert!(!failures.blocked(source(1), 1060, 30));
        assert!(failures.sources.is_empty());
        // record da tek başına yeni pencere açabilmelidir.
        failures.record(source(1), 1060);
        failures.record(source(1), 1120);
        assert_eq!(failures.sources[&source(1)], 1);
    }

    #[test]
    fn auth_failure_sources_are_independent_and_mapped_addresses_share_counts() {
        let mut failures = AuthFailures::default();
        failures.record(source(1), 1000);
        let mapped = "::ffff:192.168.1.1".parse().unwrap();
        assert!(failures.blocked(mapped, 1000, 1));
        assert!(!failures.blocked(source(2), 1000, 1));
        failures.record(mapped, 1000);
        assert_eq!(failures.sources.len(), 1);
        assert!(failures.blocked(source(1), 1000, 2));
    }

    #[test]
    fn auth_failure_map_is_bounded_but_existing_sources_keep_counting() {
        let mut failures = AuthFailures::default();
        for address in 0..4096_u32 {
            failures.record(IpAddr::from(address.to_be_bytes()), 1000);
        }
        assert_eq!(failures.sources.len(), MAX_AUTH_SOURCES);
        let new_source = source(1);
        failures.record(new_source, 1000);
        assert_eq!(failures.sources.len(), MAX_AUTH_SOURCES);
        assert!(!failures.blocked(new_source, 1000, 1));
        let existing = IpAddr::from([0, 0, 0, 1]);
        failures.record(existing, 1000);
        assert!(failures.blocked(existing, 1000, 2));
    }

    #[test]
    fn auth_failures_reset_when_the_clock_moves_backwards() {
        let mut failures = AuthFailures::default();
        failures.record(source(1), 5000);
        assert!(failures.blocked(source(1), 5000, 1));
        assert!(!failures.blocked(source(1), 100, 1));
        failures.record(source(1), 100);
        failures.record(source(2), 99);
        assert!(!failures.blocked(source(1), 99, 1));
        assert!(failures.blocked(source(2), 99, 1));
    }

    #[test]
    fn code_is_accepted_only_before_expiry() {
        let pairing = Pairing::new("sentetik-kod", 1000, DeviceKind::Phone, None);
        assert_eq!(pairing.expires_at, 1300);
        assert!(pairing.accepts("sentetik-kod", 1299));
        assert!(!pairing.accepts("sentetik-kod", 1300));
        assert!(!pairing.accepts("baska-kod", 1000));
    }

    #[test]
    fn limits_each_source_and_the_total_per_window() {
        let mut limit = RateLimit::default();
        for _ in 0..ATTEMPTS_PER_SOURCE {
            assert!(limit.allow(source(1), 1000));
        }
        assert!(!limit.allow(source(1), 1000));
        // IPv4 eşlenmiş adres aynı kaynaktır.
        assert!(!limit.allow("::ffff:192.168.1.1".parse().unwrap(), 1000));
        let mut allowed = ATTEMPTS_PER_SOURCE;
        for last in 2..=40 {
            if limit.allow(source(last), 1059) {
                allowed += 1;
            }
        }
        assert_eq!(allowed, ATTEMPTS_TOTAL);
        assert!(limit.sources.len() <= ATTEMPTS_TOTAL as usize);
        assert!(limit.allow(source(1), 1060));
    }

    #[test]
    fn a_clock_moving_backwards_opens_a_new_window() {
        let mut limit = RateLimit::default();
        for _ in 0..ATTEMPTS_PER_SOURCE {
            assert!(limit.allow(source(1), 5000));
        }
        assert!(limit.allow(source(1), 100));
    }
}
