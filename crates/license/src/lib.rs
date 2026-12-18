//! Ağsız lisans çekirdeği ve model manifestlerinin alan ayrımlı Ed25519 imzaları.

pub mod activation;
pub mod license_token;
pub mod manager;
mod model_crypto;
mod model_keys;

pub use model_keys::{
    ModelKeyError, ModelKeyGrant, ModelKeyLease, ModelKeysPayload, ModelKeysRequest,
    ModelKeysResponse, seal_model_keys_response, sign_model_keys, token_sha256, verify_model_keys,
};

pub use model_crypto::{
    EnvelopeHeader, ModelCryptoError, generate_content_key, generate_key_id, open_model,
    parse_header, seal_model,
};

pub use manager::{
    LicenseManager, LicenseStorage, LicenseTransport, ManagerError, TransportResponse,
};

pub use activation::{
    ActivateRequest, ActivationError, DeactivateRequest, InstallKey, LicenseKey, RefreshRequest,
};
pub use license_token::{
    Evaluation, LicenseClaims, LicenseState, LicenseToken, LicenseTokenError, evaluate,
    sign_license, verify_license,
};

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use ed25519_dalek::{Signature, Signer, VerifyingKey};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"nasoframe/model-manifest/v1\0";
const MANIFEST_LIMIT: u64 = 1024 * 1024;

/// Anahtar, imza veya imzalama aracı hatası; hassas ayrıntı taşımaz.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Anahtar kodlaması veya açık anahtar geçersizdir.
    #[error("Geçersiz imza anahtarı")]
    InvalidKey,
    /// İmza kodlaması veya doğrulaması başarısızdır.
    #[error("Manifest imzası doğrulanamadı")]
    InvalidSignature,
    /// İşletim sisteminin rastgele sayı kaynağı kullanılamadı.
    #[error("Güvenli rastgele sayı kaynağı kullanılamıyor")]
    RandomUnavailable,
    /// Dosya okunamadı veya yazılamadı.
    #[error("İmzalama dosyası işlemi başarısız")]
    FileOperation,
}

/// İmza doğrulamasında güvenilen bir veya daha çok açık anahtar.
#[derive(Debug, Clone)]
pub struct TrustedKeys(Vec<VerifyingKey>);

impl TrustedKeys {
    /// Boş olmayan, 64 küçük onaltılık karakterli açık anahtar listesini okur.
    pub fn from_hex(keys: &[&str]) -> Result<Self, Error> {
        if keys.is_empty() {
            return Err(Error::InvalidKey);
        }
        keys.iter()
            .map(|key| {
                VerifyingKey::from_bytes(
                    &decode_hex::<32>(key.as_bytes()).ok_or(Error::InvalidKey)?,
                )
                .map_err(|_| Error::InvalidKey)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }
}

/// İmzalama tohumu; bellekte sıfırlanır ve hata ayıklama çıktısında gizlenir.
pub struct SigningKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SigningKey([gizli])")
    }
}

impl SigningKey {
    /// İşletim sisteminin güvenli kaynağından yeni anahtar üretir.
    pub fn generate() -> Result<Self, Error> {
        let mut seed = Zeroizing::new([0; 32]);
        getrandom::fill(seed.as_mut()).map_err(|_| Error::RandomUnavailable)?;
        Ok(Self(seed))
    }

    /// 64 küçük onaltılık karakterden özel anahtar okur.
    pub fn from_hex(hex: &str) -> Result<Self, Error> {
        let mut seed = Zeroizing::new([0; 32]);
        decode_hex_into(hex.as_bytes(), seed.as_mut()).ok_or(Error::InvalidKey)?;
        Ok(Self(seed))
    }

    /// Özel anahtarı kullanımdan sonra sıfırlanan metin olarak verir.
    pub fn to_hex(&self) -> Zeroizing<String> {
        let mut result = Zeroizing::new(String::with_capacity(64));
        append_hex(&mut result, self.0.as_ref());
        result
    }

    /// İlgili açık anahtarı küçük onaltılık metin olarak verir.
    pub fn public_key_hex(&self) -> String {
        encode_hex(&self.inner().verifying_key().to_bytes())
    }

    fn inner(&self) -> ed25519_dalek::SigningKey {
        // Dalek'in varsayılan zeroize özelliği geçici anahtarı da Drop sırasında siler.
        ed25519_dalek::SigningKey::from_bytes(&self.0)
    }
}

/// Manifestin tam baytlarını alan ayrımı önekiyle imzalar; satır sonu eklemez.
pub fn sign_manifest(manifest: &[u8], key: &SigningKey) -> String {
    encode_hex(&key.inner().sign(&message(manifest)).to_bytes())
}

/// Ayrı imzayı JSON ayrıştırılmadan önce güvenilen anahtarlardan biriyle doğrular.
pub fn verify_manifest(manifest: &[u8], signature: &[u8], keys: &TrustedKeys) -> Result<(), Error> {
    let signature = signature.strip_suffix(b"\n").unwrap_or(signature);
    let bytes = decode_hex::<64>(signature).ok_or(Error::InvalidSignature)?;
    let signature = Signature::from_bytes(&bytes);
    let message = message(manifest);
    if keys
        .0
        .iter()
        .any(|key| key.verify_strict(&message, &signature).is_ok())
    {
        Ok(())
    } else {
        Err(Error::InvalidSignature)
    }
}

/// Özel anahtarı yeni dosyaya yazar; mevcut dosyayı açmaz. Unix izinleri 0600'dür.
/// Özel anahtar repo dışında veya `.secrets/` içinde tutulmalıdır.
pub fn generate_key_file(path: &Path) -> Result<String, Error> {
    let key = SigningKey::generate()?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|_| Error::FileOperation)?;
    file.write_all(key.to_hex().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| Error::FileOperation)?;
    Ok(key.public_key_hex())
}

/// Paket manifestini özel anahtar dosyasıyla imzalar ve yazılan imzayı geri doğrular.
pub fn sign_package(directory: &Path, key_file: &Path) -> Result<(), Error> {
    // Sabit kapasite, büyüme sırasında gizli metnin eski bellek alanında kalmasını önler.
    let mut encoded = Zeroizing::new(Vec::with_capacity(66));
    File::open(key_file)
        .map_err(|_| Error::FileOperation)?
        .take(66)
        .read_to_end(&mut encoded)
        .map_err(|_| Error::FileOperation)?;
    let hex = encoded.strip_suffix(b"\n").unwrap_or(&encoded);
    let key = SigningKey::from_hex(std::str::from_utf8(hex).map_err(|_| Error::InvalidKey)?)?;
    let mut manifest = Vec::new();
    File::open(directory.join("manifest.json"))
        .map_err(|_| Error::FileOperation)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut manifest)
        .map_err(|_| Error::FileOperation)?;
    if manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(Error::FileOperation);
    }
    let signature = sign_manifest(&manifest, &key);
    let keys = TrustedKeys::from_hex(&[&key.public_key_hex()])?;
    verify_manifest(&manifest, signature.as_bytes(), &keys)?;
    let signature_file = directory.join("manifest.sig");
    // Eski imza silinip yenisi oluşturulur; yerinde sembolik bağ varsa hedefine yazılmaz.
    match std::fs::remove_file(&signature_file) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Error::FileOperation),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&signature_file)
        .map_err(|_| Error::FileOperation)?;
    file.write_all(signature.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| Error::FileOperation)?;
    let stored = std::fs::read(signature_file).map_err(|_| Error::FileOperation)?;
    verify_manifest(&manifest, &stored, &keys)
}

fn message(manifest: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(DOMAIN.len() + manifest.len());
    result.extend_from_slice(DOMAIN);
    result.extend_from_slice(manifest);
    result
}

fn decode_hex<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    let mut result = [0; N];
    decode_hex_into(bytes, &mut result)?;
    Some(result)
}

fn decode_hex_into(bytes: &[u8], result: &mut [u8]) -> Option<()> {
    if bytes.len() != result.len() * 2 {
        return None;
    }
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    for (pair, target) in bytes.as_chunks::<2>().0.iter().zip(result) {
        *target = digit(pair[0])? * 16 + digit(pair[1])?;
    }
    Some(())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    append_hex(&mut result, bytes);
    result
}

fn append_hex(result: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        result.push(char::from(DIGITS[usize::from(byte >> 4)]));
        result.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
}
