use std::{
    fmt,
    net::{IpAddr, SocketAddr},
};

use naso_store::SeatStore;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    SeatError,
    offer::{is_id, valid_addresses, valid_spki},
};

/// Şifreli depoda tutulan, hasta verisi içermeyen koltuk eşleştirmesi.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatRecord {
    /// Kayıt şema sürümü; bu sürümde daima 1.
    pub schema_version: u32,
    /// Ana bilgisayarın küçük onaltılık kimliği.
    pub server_id: String,
    /// Sabitlenen SPKI SHA-256 özetinin base64 gösterimi.
    pub spki: String,
    /// Ana bilgisayarın TLS kapısı.
    pub port: u16,
    /// Ana bilgisayarın yerel adresleri, tercih sırasıyla.
    pub addrs: Vec<IpAddr>,
    /// Eşleştirilen koltuğun küçük onaltılık kimliği.
    pub device_id: String,
    token: String,
    /// Yöneticiye gösterilen cihaz adı.
    pub device_name: String,
    /// Eşleştirme zamanı, Unix saniyesi.
    pub paired_at: u64,
}

impl Drop for SeatRecord {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

impl fmt::Debug for SeatRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeatRecord")
            .field("schema_version", &self.schema_version)
            .field("server_id", &self.server_id)
            .field("spki", &self.spki)
            .field("port", &self.port)
            .field("addrs", &self.addrs)
            .field("device_id", &self.device_id)
            .field("token", &"<gizli>")
            .field("device_name", &self.device_name)
            .field("paired_at", &self.paired_at)
            .finish()
    }
}

impl SeatRecord {
    /// Alanları doğrulayarak birinci sürüm kayıt oluşturur.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        server_id: String,
        spki: String,
        port: u16,
        addrs: Vec<IpAddr>,
        device_id: String,
        token: String,
        device_name: String,
        paired_at: u64,
    ) -> Result<Self, SeatError> {
        let record = Self {
            schema_version: 1,
            server_id,
            spki,
            port,
            addrs,
            device_id,
            token,
            device_name,
            paired_at,
        };
        record.validate()?;
        Ok(record)
    }

    /// Cihaz belirtecini yalnız istek hazırlanırken ödünç verir.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Çalışan adresi ilk sıraya taşır; tekrarları siler ve en çok sekiz adres tutar.
    /// Yalnız başarılı sabitlenmiş TLS el sıkışmasından sonra çağrılmalıdır.
    pub fn note_working_address(&mut self, address: SocketAddr) {
        let mut addrs = Vec::with_capacity(8);
        addrs.push(address.ip());
        for ip in &self.addrs {
            if !addrs.contains(ip) && addrs.len() < 8 {
                addrs.push(*ip);
            }
        }
        self.addrs = addrs;
        self.port = address.port();
    }

    fn validate(&self) -> Result<(), SeatError> {
        if self.schema_version != 1
            || !is_id(&self.server_id)
            || !is_id(&self.device_id)
            || !valid_spki(&self.spki)
            || self.port == 0
            || !valid_addresses(&self.addrs)
            || self.token.is_empty()
            || self.token.len() > 128
            || !self.token.bytes().all(|b| b.is_ascii_graphic())
            || self.device_name.chars().count() > 64
            || self.device_name.chars().any(char::is_control)
        {
            return Err(SeatError::InvalidRecord);
        }
        Ok(())
    }

    /// Kaydı bırakıldığında sıfırlanan JSON baytlarına dönüştürür.
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        // Yalnız JSON'un hatasız serileştirebildiği somut alanlar bulunur.
        Zeroizing::new(serde_json::to_vec(self).expect("koltuk kaydı JSON olarak yazılabilir"))
    }

    /// Boyut, şema ve tüm alanları doğrulayarak JSON kaydını okur.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SeatError> {
        if bytes.len() > 64 * 1024 {
            return Err(SeatError::InvalidRecord);
        }
        let record: Self = serde_json::from_slice(bytes).map_err(|_| SeatError::InvalidRecord)?;
        record.validate()?;
        Ok(record)
    }

    /// Şifreli depodan kaydı okur; açık baytlar işlem sonunda sıfırlanır.
    pub fn load(store: &SeatStore) -> Result<Option<Self>, SeatError> {
        store
            .load()?
            .map(|bytes| Self::from_bytes(&Zeroizing::new(bytes)))
            .transpose()
    }

    /// Kaydı doğrular ve şifreli depoya yazar.
    pub fn save(&self, store: &SeatStore) -> Result<(), SeatError> {
        self.validate()?;
        store.save(&self.to_bytes())?;
        Ok(())
    }

    /// Eşleştirme kaydını siler; ortak depo anahtarını korur.
    pub fn forget(store: &SeatStore) -> Result<(), SeatError> {
        store.delete()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use data_encoding::BASE64;
    use serde_json::{Value, json};

    const TOKEN: &str = "sentetik-koltuk-belirteci-0123456789";

    fn record() -> SeatRecord {
        SeatRecord::new(
            "0123456789abcdef0123456789abcdef".into(),
            BASE64.encode(&[7; 32]),
            47821,
            vec!["127.0.0.1".parse().unwrap()],
            "abcdef0123456789abcdef0123456789".into(),
            TOKEN.into(),
            "Koltuk 1".into(),
            100,
        )
        .unwrap()
    }

    #[test]
    fn round_trip_and_redaction() {
        let original = record();
        let restored = SeatRecord::from_bytes(&original.to_bytes()).unwrap();
        assert_eq!(
            restored.to_bytes().as_slice(),
            original.to_bytes().as_slice()
        );
        assert_eq!(restored.token(), TOKEN);
        assert!(!format!("{restored:?}").contains(TOKEN));
    }

    #[test]
    fn rejects_invalid_fields() {
        let value: Value = serde_json::from_slice(&record().to_bytes()).unwrap();
        for (field, bad) in [
            ("schema_version", json!(2)),
            ("server_id", json!("short")),
            ("device_id", json!("ABCDEF0123456789abcdef0123456789")),
            ("spki", json!(BASE64.encode(&[7; 31]))),
            ("port", json!(0)),
            ("addrs", json!([])),
            ("addrs", json!(vec!["127.0.0.1"; 9])),
            ("addrs", json!(["8.8.8.8"])),
            ("token", json!("")),
            ("token", json!("x".repeat(129))),
            ("token", json!("with space")),
            ("token", json!("Türkçe")),
            ("device_name", json!("x".repeat(65))),
            ("device_name", json!("ad\n")),
            ("extra", json!(true)),
        ] {
            let mut invalid = value.clone();
            invalid[field] = bad;
            assert!(
                matches!(
                    SeatRecord::from_bytes(&serde_json::to_vec(&invalid).unwrap()),
                    Err(SeatError::InvalidRecord)
                ),
                "{field}"
            );
        }
        for bytes in [vec![b' '; 64 * 1024 + 1], b"{".to_vec()] {
            assert!(matches!(
                SeatRecord::from_bytes(&bytes),
                Err(SeatError::InvalidRecord)
            ));
        }
    }

    #[test]
    fn encrypted_store_lifecycle() {
        let directory = tempfile::tempdir().unwrap();
        let store = SeatStore::open_with_key(directory.path(), &[9; 32]).unwrap();
        assert!(SeatRecord::load(&store).unwrap().is_none());
        record().save(&store).unwrap();
        let ciphertext = std::fs::read(directory.path().join("seat.bin")).unwrap();
        assert!(
            !ciphertext
                .windows(TOKEN.len())
                .any(|window| window == TOKEN.as_bytes())
        );
        assert_eq!(SeatRecord::load(&store).unwrap().unwrap().token(), TOKEN);
        SeatRecord::forget(&store).unwrap();
        assert!(SeatRecord::load(&store).unwrap().is_none());
    }
}
