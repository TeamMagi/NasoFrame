//! Tam paket kimliğine bağlı CEK sarma kasası.

use std::fmt;

use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};
use naso_contracts::PackageIdentity;
use zeroize::Zeroizing;

use crate::Error;

/// KEK'i yalnız sıfırlanan bellekte tutan kasa.
pub struct ModelVault {
    kek: Zeroizing<[u8; 32]>,
}
impl fmt::Debug for ModelVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelVault([gizli])")
    }
}
impl ModelVault {
    /// Çalışma anında alınan KEK'i sahiplenir.
    pub fn new(kek: Zeroizing<[u8; 32]>) -> Self {
        Self { kek }
    }
    /// Anahtarı rastgele nonce ile 72 baytlık sarılı kayda dönüştürür.
    pub fn wrap(&self, id: &PackageIdentity, cek: &Zeroizing<[u8; 32]>) -> Result<Vec<u8>, Error> {
        let aad = aad(id)?;
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce).map_err(|_| Error::Crypto)?;
        let mut bytes = Zeroizing::new(**cek);
        let tag = XChaCha20Poly1305::new((&*self.kek).into())
            .encrypt_inout_detached(&nonce.into(), &aad, bytes.as_mut_slice().into())
            .map_err(|_| Error::Crypto)?;
        let mut blob = Vec::with_capacity(72);
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(bytes.as_slice());
        blob.extend_from_slice(&tag);
        Ok(blob)
    }
    /// Etiketi ve kimlik bağını doğrulayıp anahtarı yalnız bellekte açar.
    pub fn unwrap(&self, id: &PackageIdentity, blob: &[u8]) -> Result<Zeroizing<[u8; 32]>, Error> {
        if blob.len() != 72 {
            return Err(Error::Crypto);
        }
        let aad = aad(id)?;
        let nonce: [u8; 24] = blob[..24].try_into().map_err(|_| Error::Crypto)?;
        let mut bytes = Zeroizing::new([0; 32]);
        bytes.copy_from_slice(&blob[24..56]);
        XChaCha20Poly1305::new((&*self.kek).into())
            .decrypt_inout_detached(
                &nonce.into(),
                &aad,
                bytes.as_mut_slice().into(),
                blob[56..].try_into().map_err(|_| Error::Crypto)?,
            )
            .map_err(|_| Error::Crypto)?;
        Ok(bytes)
    }
}
fn aad(id: &PackageIdentity) -> Result<Vec<u8>, Error> {
    id.validate().map_err(|_| Error::Crypto)?;
    let digest = id.cipher_sha256.as_deref().ok_or(Error::Crypto)?;
    let mut bytes = b"nasoframe/model-vault/v1\0".to_vec();
    for field in [id.name.as_str(), &id.version, &id.key_id, digest] {
        bytes.extend_from_slice(
            &u32::try_from(field.len())
                .map_err(|_| Error::Crypto)?
                .to_le_bytes(),
        );
        bytes.extend_from_slice(field.as_bytes());
    }
    Ok(bytes)
}
