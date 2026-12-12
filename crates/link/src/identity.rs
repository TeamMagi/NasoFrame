//! Sunucunun kalıcı kimliği, öz imzalı sertifikası ve TLS ayarı.

use data_encoding::BASE64;
use naso_store::{LinkServerIdentity, LinkStore};
use rcgen::{
    CertificateParams, ExtendedKeyUsagePurpose, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use time::{Date, Month, OffsetDateTime};
use zeroize::Zeroize;

use crate::{
    LinkError,
    secret::{random_hex, sha256},
};

pub(crate) struct Identity {
    pub(crate) stored: LinkServerIdentity,
    /// `base64(SHA-256(DER SubjectPublicKeyInfo))`; telefon bunu sabitler.
    pub(crate) spki: String,
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.stored.key_der.zeroize();
    }
}

/// Depodaki kimliği okur; yoksa üretip kaydeder.
pub(crate) fn load(store: &LinkStore, now: u64) -> Result<Identity, LinkError> {
    let stored = match store.server_identity()? {
        Some(stored) => stored,
        None => {
            let stored = generate(now)?;
            store.set_server_identity(&stored)?;
            stored
        }
    };
    let key = KeyPair::try_from(&PrivatePkcs8KeyDer::from(stored.key_der.as_slice()))
        .map_err(|_| LinkError::Crypto)?;
    let spki = BASE64.encode(&sha256(&key.subject_public_key_info()));
    Ok(Identity { stored, spki })
}

fn generate(now: u64) -> Result<LinkServerIdentity, LinkError> {
    let server_id = random_hex::<16>()?;
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|_| LinkError::Crypto)?;
    let mut params = CertificateParams::new(vec![format!("nasoframe-{}.local", &server_id[..8])])
        .map_err(|_| LinkError::Crypto)?;
    let start =
        OffsetDateTime::from_unix_timestamp(i64::try_from(now).map_err(|_| LinkError::Crypto)?)
            .map_err(|_| LinkError::Crypto)?;
    // 29 Şubat'ta üretilen sertifikanın bitiş günü 28 Şubat olur.
    let end = Date::from_calendar_date(start.year() + 10, start.month(), start.day())
        .or_else(|_| Date::from_calendar_date(start.year() + 10, Month::February, 28))
        .map_err(|_| LinkError::Crypto)?;
    params.not_before = start;
    params.not_after = start.replace_date(end);
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let certificate = params.self_signed(&key).map_err(|_| LinkError::Crypto)?;
    Ok(LinkServerIdentity {
        server_id,
        cert_der: certificate.der().to_vec(),
        key_der: key.serialize_der(),
    })
}

/// Yalnız TLS 1.3, istemci sertifikasız ve erken veri kapalı sunucu ayarı.
pub(crate) fn tls(identity: &Identity) -> Result<rustls::ServerConfig, LinkError> {
    // ring bilerek kullanılır: diğer sağlayıcı aws-lc lisans ilkesi gereği yasaktır.
    // Uyarının tek gerekçesi ring'de kuantum sonrası anahtar değişimi olmamasıdır.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ServerConfig::builder_with_provider(provider.into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| LinkError::Crypto)?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(identity.stored.cert_der.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.stored.key_der.clone())),
        )
        .map_err(|_| LinkError::Crypto)?;
    config.max_early_data_size = 0;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}
