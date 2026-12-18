use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use data_encoding::BASE64;
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::WebPkiSupportedAlgorithms,
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsConnector;

use crate::{
    SeatError,
    offer::{is_id, valid_spki},
};

/// Sertifika otoritesi yerine tek bir SPKI özetine güvenen doğrulayıcı.
#[derive(Debug)]
pub(crate) struct PinnedVerifier {
    spki: String,
    algorithms: WebPkiSupportedAlgorithms,
    mismatch: Arc<AtomicBool>,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let certificate = webpki::EndEntityCert::try_from(end_entity)
            .map_err(|_| rustls::Error::General("sertifika okunamadı".into()))?;
        let actual = BASE64.encode(&Sha256::digest(certificate.subject_public_key_info()));
        if actual != self.spki {
            self.mismatch.store(true, Ordering::Relaxed);
            return Err(rustls::Error::General("parmak izi uyuşmuyor".into()));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("yalnız TLS 1.3 desteklenir".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Yalnız TLS 1.3 ve istemci kimliği olmadan sabitlenen bağlantı yapılandırmasını kurar.
pub(crate) fn connector(spki: &str) -> Result<(TlsConnector, Arc<AtomicBool>), SeatError> {
    if !valid_spki(spki) {
        return Err(SeatError::InvalidRecord);
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mismatch = Arc::new(AtomicBool::new(false));
    let verifier = PinnedVerifier {
        spki: spki.to_owned(),
        algorithms: provider.signature_verification_algorithms,
        mismatch: Arc::clone(&mismatch),
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| SeatError::Unreachable)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok((TlsConnector::from(Arc::new(config)), mismatch))
}

/// Sunucu kimliğinden SNI adını üretir; bu ad bir güven kaynağı değildir.
pub(crate) fn server_name(server_id: &str) -> Result<ServerName<'static>, SeatError> {
    if !is_id(server_id) {
        return Err(SeatError::InvalidRecord);
    }
    ServerName::try_from(format!("nasoframe-{}.local", &server_id[..8]))
        .map_err(|_| SeatError::InvalidRecord)
}
