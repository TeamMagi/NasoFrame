//! Model içerik anahtarlarının kurulum ve paket bağlamına bağlı dağıtım protokolü.

use std::{fmt, io::Write};

use ed25519_dalek::{Signature, Signer};
use naso_contracts::{MODEL_KEYS_SCHEMA_VERSION, PackageIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::{InstallKey, ModelCryptoError, SigningKey, TrustedKeys, activation};

const DOMAIN: &[u8] = b"nasoframe/model-keys/v1\0";
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;

/// Model anahtarı protokolünün sır içermeyen sabit hataları.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelKeyError {
    /// Sunucu veya kurulum imzası doğrulanamadı.
    #[error("Model anahtarı imzası doğrulanamadı")]
    Signature,
    /// Paket, özet veya anahtar bağlamı eşleşmedi.
    #[error("Model anahtarı bağlamı eşleşmedi")]
    Binding,
    /// Anahtar yetkisinin süresi doldu.
    #[error("Model anahtarı yetkisinin süresi doldu")]
    Expired,
    /// Kodlama, şema veya içerik biçimi geçersiz.
    #[error("Model anahtarı biçimi geçersiz")]
    Format,
}

/// Belirteç metninin küçük onaltılık SHA-256 özetini verir.
pub fn token_sha256(token: &str) -> String {
    crate::encode_hex(&Sha256::digest(token.as_bytes()))
}

/// Kurulumun imzaladığı, tekrar koruması için taze nonce taşıyan anahtar isteği.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelKeysRequest {
    /// Protokol sürümü; birdir.
    pub schema_version: u32,
    /// Sunucunun lisans kimliği.
    pub license_id: String,
    /// Kurulumun küçük onaltılık açık anahtarı.
    pub install_public_key: String,
    /// İstek anındaki lisans belirtecinin SHA-256 özeti.
    pub token_sha256: String,
    /// Rastgele 16 baytın küçük onaltılık kodlaması.
    pub request_nonce: String,
    /// UTC Unix saniyesi.
    pub timestamp: i64,
    /// Sırası da imzayla korunan paket kimlikleri.
    pub packages: Vec<PackageIdentity>,
    /// Kurulumun küçük onaltılık Ed25519 imzası.
    pub signature: String,
}

impl ModelKeysRequest {
    /// Alanları doğrular, taze nonce üretir ve kuruluma bağlı isteği imzalar.
    pub fn new(
        token: &str,
        license_id: impl Into<String>,
        packages: Vec<PackageIdentity>,
        timestamp: i64,
        install_key: &InstallKey,
    ) -> Result<Self, ModelKeyError> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| ModelKeyError::Format)?;
        let mut request = Self {
            schema_version: MODEL_KEYS_SCHEMA_VERSION,
            license_id: license_id.into(),
            install_public_key: install_key.public_key_hex(),
            token_sha256: token_sha256(token),
            request_nonce: crate::encode_hex(&nonce),
            timestamp,
            packages,
            signature: String::new(),
        };
        request.validate()?;
        request.signature = install_key.sign(&request.message());
        Ok(request)
    }

    /// Bütün alanları, imzayı ve iki yönlü 600 saniyelik zaman penceresini denetler.
    /// Pencere içindeki tekrarları sunucu nonce kaydıyla ayrıca reddetmelidir.
    pub fn verify(&self, now: i64) -> Result<(), ModelKeyError> {
        self.validate()?;
        activation::verify(
            self.schema_version,
            &self.install_public_key,
            self.timestamp,
            &self.signature,
            &self.message(),
            now,
        )
        .map_err(|_| ModelKeyError::Signature)
    }

    fn validate(&self) -> Result<(), ModelKeyError> {
        validate_binding(
            self.schema_version,
            &self.license_id,
            &self.install_public_key,
            &self.request_nonce,
            &self.token_sha256,
        )?;
        if self.packages.is_empty() || self.packages.len() > 16 {
            return Err(ModelKeyError::Format);
        }
        for (index, identity) in self.packages.iter().enumerate() {
            validate_identity(identity)?;
            if self.packages[..index]
                .iter()
                .any(|previous| same_package(previous, identity))
            {
                return Err(ModelKeyError::Format);
            }
        }
        Ok(())
    }

    fn message(&self) -> Zeroizing<Vec<u8>> {
        let mut packages = Vec::new();
        packages.extend_from_slice(&(self.packages.len() as u64).to_be_bytes());
        for identity in &self.packages {
            for field in [
                identity.name.as_str(),
                &identity.version,
                &identity.key_id,
                identity.cipher_sha256.as_deref().unwrap_or(""),
            ] {
                activation::append_field(&mut packages, field.as_bytes());
            }
        }
        activation::request_message(
            b"model-keys",
            self.schema_version,
            &[
                self.license_id.as_bytes(),
                self.install_public_key.as_bytes(),
                self.token_sha256.as_bytes(),
                self.request_nonce.as_bytes(),
                &packages,
            ],
            self.timestamp,
        )
    }
}

/// Özgün payload baytları ve sunucu imzası; yük bırakılırken sıfırlanır.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelKeysResponse {
    /// Dolgusuz base64url ile kodlanmış hassas yük.
    pub payload: String,
    /// Alan ayrımlı sunucu imzası.
    pub signature: String,
}

impl Drop for ModelKeysResponse {
    fn drop(&mut self) {
        self.payload.zeroize();
    }
}

impl fmt::Debug for ModelKeysResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelKeysResponse([gizli])")
    }
}

/// Yetki yükünün özgün baytlarını kodlar ve imzalar.
pub fn seal_model_keys_response(
    payload: &ModelKeysPayload,
    key: &SigningKey,
) -> Result<ModelKeysResponse, ModelKeyError> {
    let bytes = payload.encode();
    if bytes.is_empty() {
        return Err(ModelKeyError::Format);
    }
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    crate::license_token::encode_base64url(&bytes, &mut encoded);
    Ok(ModelKeysResponse {
        payload: encoded,
        signature: sign_model_keys(&bytes, key),
    })
}

/// Tek paket için verilen içerik anahtarı; metin bırakılırken sıfırlanır.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelKeyGrant {
    /// Şifreli dosya özetini de içeren tam paket kimliği.
    pub identity: PackageIdentity,
    /// 32 bayt içerik anahtarının 64 küçük onaltılık karakterli kodlaması.
    pub key: String,
}

impl Drop for ModelKeyGrant {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl fmt::Debug for ModelKeyGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelKeyGrant([gizli])")
    }
}

impl fmt::Display for ModelKeyGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[gizli]")
    }
}

/// Sunucunun özgün baytlarını imzaladığı süreli anahtar yetkisi.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelKeysPayload {
    /// Protokol sürümü; birdir.
    pub schema_version: u32,
    /// Yetkilendirilen lisans kimliği.
    pub license_id: String,
    /// Yetkilendirilen kurulumun açık anahtarı.
    pub install_public_key: String,
    /// Yanıtın bağlandığı taze istek nonce'u.
    pub request_nonce: String,
    /// Yanıtın bağlandığı lisans belirtecinin özeti.
    pub token_sha256: String,
    /// Yetkinin düzenlendiği UTC Unix saniyesi.
    pub issued_at: i64,
    /// Yetkinin geçersiz olmaya başladığı UTC Unix saniyesi.
    pub not_after: i64,
    /// En fazla 16 paket için içerik anahtarı.
    pub keys: Vec<ModelKeyGrant>,
}

impl ModelKeysPayload {
    /// Payload'u yalnız sıfırlanan bir JSON tamponuna kodlar.
    /// 64 KiB veya 16 anahtar sınırı aşılırsa boş tampon döndürür; bu çıktı
    /// geçerli bir payload değildir ve doğrulama tarafından reddedilir.
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        if self.keys.len() > 16 {
            return Zeroizing::new(Vec::new());
        }
        // Ön sayım yeniden ayırmada anahtar metninin eski bellekte kalmasını önler.
        struct Counter(usize);
        impl Write for Counter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0 += bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut counter = Counter(0);
        serde_json::to_writer(&mut counter, self).expect("JSON boyutu hesaplanamadı");
        if counter.0 > MAX_PAYLOAD_BYTES {
            return Zeroizing::new(Vec::new());
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(counter.0));
        serde_json::to_writer(&mut *bytes, self).expect("JSON kodlanamadı");
        bytes
    }

    /// Boyut, şema, bağlama alanları, anahtar kodlamaları ve tekrarları denetler.
    pub fn decode(bytes: &[u8]) -> Result<Self, ModelKeyError> {
        if bytes.len() > MAX_PAYLOAD_BYTES {
            return Err(ModelKeyError::Format);
        }
        let payload: Self = serde_json::from_slice(bytes).map_err(|_| ModelKeyError::Format)?;
        validate_binding(
            payload.schema_version,
            &payload.license_id,
            &payload.install_public_key,
            &payload.request_nonce,
            &payload.token_sha256,
        )?;
        if payload.keys.len() > 16 || payload.not_after <= payload.issued_at {
            return Err(ModelKeyError::Format);
        }
        for (index, grant) in payload.keys.iter().enumerate() {
            validate_identity(&grant.identity)?;
            let mut key = Zeroizing::new([0; 32]);
            if crate::decode_hex_into(grant.key.as_bytes(), key.as_mut()).is_none()
                || payload.keys[..index]
                    .iter()
                    .any(|previous| same_package(&previous.identity, &grant.identity))
            {
                return Err(ModelKeyError::Format);
            }
        }
        Ok(payload)
    }
}

impl fmt::Debug for ModelKeysPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelKeysPayload([gizli])")
    }
}

impl fmt::Display for ModelKeysPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[gizli]")
    }
}

/// Payload'un özgün baytlarını lisans belirtecinden ayrı alanda imzalar.
pub fn sign_model_keys(payload: &[u8], key: &SigningKey) -> String {
    crate::encode_hex(&key.inner().sign(&response_message(payload)).to_bytes())
}

/// Önce özgün baytların imzasını, ardından payload biçimini doğrular.
pub fn verify_model_keys(
    payload: &[u8],
    signature: &str,
    keys: &TrustedKeys,
) -> Result<ModelKeysPayload, ModelKeyError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ModelKeyError::Format);
    }
    let signature = crate::decode_hex::<64>(signature.as_bytes())
        .map(|bytes| Signature::from_bytes(&bytes))
        .ok_or(ModelKeyError::Signature)?;
    let message = response_message(payload);
    if !keys
        .0
        .iter()
        .any(|key| key.verify_strict(&message, &signature).is_ok())
    {
        return Err(ModelKeyError::Signature);
    }
    ModelKeysPayload::decode(payload)
}

/// İçerik anahtarını dışarı vermeden, süre ve tam kimlik denetimiyle model çözer.
pub struct ModelKeyLease {
    identity: PackageIdentity,
    key: Zeroizing<[u8; 32]>,
    not_after: i64,
}

impl ModelKeyLease {
    pub(crate) fn new(identity: PackageIdentity, key: Zeroizing<[u8; 32]>, not_after: i64) -> Self {
        Self {
            identity,
            key,
            not_after,
        }
    }

    /// Yetkilendirilen tam paket kimliğini verir.
    pub fn identity(&self) -> &PackageIdentity {
        &self.identity
    }

    /// Yetkinin geçersiz olmaya başladığı UTC Unix saniyesini verir.
    pub fn not_after(&self) -> i64 {
        self.not_after
    }

    /// Süreyi, kimliği ve zarf özetini denetleyip modeli yalnız bellekte çözer.
    pub fn decrypt_model(
        &self,
        envelope: &[u8],
        id: &PackageIdentity,
        now: i64,
    ) -> Result<Zeroizing<Vec<u8>>, ModelKeyError> {
        if now >= self.not_after {
            return Err(ModelKeyError::Expired);
        }
        if id != &self.identity
            || id.cipher_sha256.as_deref()
                != Some(crate::encode_hex(&Sha256::digest(envelope)).as_str())
        {
            return Err(ModelKeyError::Binding);
        }
        crate::open_model(envelope, id, &self.key).map_err(|error| match error {
            ModelCryptoError::Authentication => ModelKeyError::Binding,
            _ => ModelKeyError::Format,
        })
    }
}

impl fmt::Debug for ModelKeyLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModelKeyLease([gizli])")
    }
}

impl fmt::Display for ModelKeyLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[gizli]")
    }
}

fn response_message(payload: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(DOMAIN.len() + payload.len()));
    bytes.extend_from_slice(DOMAIN);
    bytes.extend_from_slice(payload);
    bytes
}

fn validate_identity(identity: &PackageIdentity) -> Result<(), ModelKeyError> {
    identity.validate().map_err(|_| ModelKeyError::Format)?;
    if identity.cipher_sha256.is_none() {
        return Err(ModelKeyError::Format);
    }
    Ok(())
}

fn same_package(left: &PackageIdentity, right: &PackageIdentity) -> bool {
    left.name == right.name && left.version == right.version
}

fn validate_binding(
    version: u32,
    license_id: &str,
    install_public_key: &str,
    nonce: &str,
    token_hash: &str,
) -> Result<(), ModelKeyError> {
    if version != MODEL_KEYS_SCHEMA_VERSION
        || license_id.trim().is_empty()
        || crate::decode_hex::<16>(nonce.as_bytes()).is_none()
        || crate::decode_hex::<32>(token_hash.as_bytes()).is_none()
    {
        return Err(ModelKeyError::Format);
    }
    let public =
        crate::decode_hex::<32>(install_public_key.as_bytes()).ok_or(ModelKeyError::Format)?;
    ed25519_dalek::VerifyingKey::from_bytes(&public).map_err(|_| ModelKeyError::Format)?;
    Ok(())
}
