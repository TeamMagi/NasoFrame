//! Ağ kullanmadan lisans anahtarı, kurulum kimliği ve imzalı istekler.

use std::{fmt, str::FromStr};

use ed25519_dalek::{Signature, Signer, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const DOMAIN: &[u8] = b"nasoframe/activation/v1\0";
const SCHEMA_VERSION: u32 = 1;

/// Etkinleştirme protokolü hatası; sır veya istek içeriği taşımaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ActivationError {
    /// Lisans anahtarı biçimi veya kurulum açık anahtarı geçersizdir.
    #[error("Geçersiz lisans veya kurulum anahtarı")]
    InvalidKey,
    /// İmza kodlaması veya imzanın doğrulaması başarısızdır.
    #[error("Etkinleştirme isteğinin imzası doğrulanamadı")]
    InvalidSignature,
    /// İsteğin şema sürümü desteklenmiyor.
    #[error("Desteklenmeyen etkinleştirme şema sürümü")]
    UnsupportedVersion,
    /// Zaman damgası sunucunun saatinden on dakikadan fazla uzaktır.
    #[error("Etkinleştirme isteğinin zaman damgası kabul penceresi dışında")]
    TimestampOutOfRange,
    /// İşletim sisteminin güvenli rastgele sayı kaynağı kullanılamadı.
    #[error("Güvenli rastgele sayı kaynağı kullanılamıyor")]
    RandomUnavailable,
}

/// Yüz bitlik lisans sırrı; metin ve hata ayıklama çıktılarında gizlenir.
///
/// Serde aktarımı ve [`Self::expose`] sırrı açık olarak verir; bu çıktılar loglanmamalıdır.
#[derive(Clone, PartialEq, Eq)]
pub struct LicenseKey(Zeroizing<[u8; 20]>);

impl LicenseKey {
    /// Güvenli rastgele kaynaktan, eşit olasılıklı yirmi Crockford hanesi üretir.
    pub fn generate() -> Result<Self, ActivationError> {
        let mut digits = Zeroizing::new([0; 20]);
        getrandom::fill(digits.as_mut()).map_err(|_| ActivationError::RandomUnavailable)?;
        for digit in digits.iter_mut() {
            *digit = CROCKFORD[usize::from(*digit & 31)];
        }
        Ok(Self(digits))
    }

    /// Sırrı `NF-XXXXX-XXXXX-XXXXX-XXXXX` biçiminde, sıfırlanan bellekte verir.
    pub fn expose(&self) -> Zeroizing<String> {
        let mut result = Zeroizing::new(String::with_capacity(26));
        result.push_str("NF");
        for group in self.0.as_chunks::<5>().0 {
            result.push('-');
            for byte in group {
                result.push(char::from(*byte));
            }
        }
        result
    }

    /// Kanonik, tireli ve büyük harfli anahtarın SHA-256 özetini sunucuya verir.
    pub fn sha256_digest(&self) -> [u8; 32] {
        Sha256::digest(self.expose().as_bytes()).into()
    }
}

impl FromStr for LicenseKey {
    type Err = ActivationError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let bytes = value.as_bytes();
        if bytes.len() != 26
            || !bytes[..2].eq_ignore_ascii_case(b"NF")
            || [2, 8, 14, 20].iter().any(|index| bytes[*index] != b'-')
        {
            return Err(ActivationError::InvalidKey);
        }
        let mut digits = Zeroizing::new([0; 20]);
        for (target, byte) in digits.iter_mut().zip(
            bytes[3..]
                .iter()
                .enumerate()
                .filter(|(index, _)| index % 6 != 5)
                .map(|(_, byte)| byte),
        ) {
            let canonical = match byte.to_ascii_uppercase() {
                b'O' => b'0',
                b'I' | b'L' => b'1',
                other => other,
            };
            if !CROCKFORD.contains(&canonical) {
                return Err(ActivationError::InvalidKey);
            }
            *target = canonical;
        }
        Ok(Self(digits))
    }
}

impl fmt::Debug for LicenseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LicenseKey([gizli])")
    }
}

impl fmt::Display for LicenseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[gizli lisans anahtarı]")
    }
}

impl Serialize for LicenseKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.expose())
    }
}

impl<'de> Deserialize<'de> for LicenseKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;

        impl de::Visitor<'_> for KeyVisitor {
            type Value = LicenseKey;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("geçerli bir NasoFrame lisans anahtarı")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                value.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_str(KeyVisitor)
    }
}

/// Kurulum kimliğini oluşturan ve bellekte sıfırlanan Ed25519 özel anahtarı.
pub struct InstallKey(Zeroizing<[u8; 32]>);

impl InstallKey {
    /// İşletim sisteminin güvenli kaynağından yeni kurulum kimliği üretir.
    pub fn generate() -> Result<Self, ActivationError> {
        let mut seed = Zeroizing::new([0; 32]);
        getrandom::fill(seed.as_mut()).map_err(|_| ActivationError::RandomUnavailable)?;
        Ok(Self(seed))
    }

    /// Şifresi dış katmanda çözülmüş, sıfırlanan otuz iki baytlık tohumu yükler.
    pub fn from_secret(secret: Zeroizing<[u8; 32]>) -> Self {
        Self(secret)
    }

    /// Dış katmanda şifreli saklamak üzere tohumu sıfırlanan bellekte verir.
    pub fn to_secret(&self) -> Zeroizing<[u8; 32]> {
        self.0.clone()
    }

    /// Kurulumun açık anahtarını altmış dört küçük onaltılık karakterle verir.
    pub fn public_key_hex(&self) -> String {
        crate::encode_hex(&self.inner().verifying_key().to_bytes())
    }

    fn inner(&self) -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&self.0)
    }

    pub(crate) fn sign(&self, message: &[u8]) -> String {
        crate::encode_hex(&self.inner().sign(message).to_bytes())
    }
}

impl fmt::Debug for InstallKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InstallKey([gizli])")
    }
}

/// Lisans sırrını kurulum kimliğiyle bağlayan etkinleştirme isteği.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateRequest {
    /// İmza protokolünün sürümü; şu anda birdir.
    pub schema_version: u32,
    /// Etkinleştirilecek lisans sırrı; serde aktarımı açık metindir.
    pub license_key: LicenseKey,
    /// Kurulumun küçük onaltılık Ed25519 açık anahtarı.
    pub install_public_key: String,
    /// İstemcinin uygulama sürümü.
    pub app_version: String,
    /// İstek zamanı; UTC Unix saniyesidir.
    pub timestamp: i64,
    /// Alan ayrımlı isteğin küçük onaltılık Ed25519 imzası.
    pub signature: String,
}

impl ActivateRequest {
    /// Etkinleştirme alanlarını kurulum anahtarıyla imzalayarak istek oluşturur.
    pub fn new(
        license_key: LicenseKey,
        app_version: impl Into<String>,
        timestamp: i64,
        install_key: &InstallKey,
    ) -> Self {
        let mut result = Self {
            schema_version: SCHEMA_VERSION,
            license_key,
            install_public_key: install_key.public_key_hex(),
            app_version: app_version.into(),
            timestamp,
            signature: String::new(),
        };
        result.signature = install_key.sign(&result.message());
        result
    }

    /// İmzayı ve sunucu saatine göre iki yönlü on dakikalık pencereyi denetler.
    ///
    /// Pencere içindeki tekrarları önlemek sunucunun sorumluluğundadır.
    pub fn verify(&self, now: i64) -> Result<(), ActivationError> {
        verify(
            self.schema_version,
            &self.install_public_key,
            self.timestamp,
            &self.signature,
            &self.message(),
            now,
        )
    }

    fn message(&self) -> Zeroizing<Vec<u8>> {
        let key = self.license_key.expose();
        request_message(
            b"activate",
            self.schema_version,
            &[
                key.as_bytes(),
                self.install_public_key.as_bytes(),
                self.app_version.as_bytes(),
            ],
            self.timestamp,
        )
    }
}

/// Mevcut lisansın çevrimdışı süresini yenileme isteği.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshRequest {
    /// İmza protokolünün sürümü; şu anda birdir.
    pub schema_version: u32,
    /// Sunucunun verdiği lisans kimliği.
    pub license_id: String,
    /// Kurulumun küçük onaltılık Ed25519 açık anahtarı.
    pub install_public_key: String,
    /// İstek zamanı; UTC Unix saniyesidir.
    pub timestamp: i64,
    /// Alan ayrımlı isteğin küçük onaltılık Ed25519 imzası.
    pub signature: String,
}

impl RefreshRequest {
    /// Lisans kimliği ve zamanı kurulum anahtarıyla imzalar.
    pub fn new(license_id: impl Into<String>, timestamp: i64, install_key: &InstallKey) -> Self {
        let mut result = Self {
            schema_version: SCHEMA_VERSION,
            license_id: license_id.into(),
            install_public_key: install_key.public_key_hex(),
            timestamp,
            signature: String::new(),
        };
        result.signature = install_key.sign(&result.message());
        result
    }

    /// İmzayı ve sunucu saatine göre iki yönlü on dakikalık pencereyi denetler.
    pub fn verify(&self, now: i64) -> Result<(), ActivationError> {
        verify(
            self.schema_version,
            &self.install_public_key,
            self.timestamp,
            &self.signature,
            &self.message(),
            now,
        )
    }

    fn message(&self) -> Zeroizing<Vec<u8>> {
        request_message(
            b"refresh",
            self.schema_version,
            &[
                self.license_id.as_bytes(),
                self.install_public_key.as_bytes(),
            ],
            self.timestamp,
        )
    }
}

/// Kurulumun lisans koltuğunu serbest bırakma isteği.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeactivateRequest {
    /// İmza protokolünün sürümü; şu anda birdir.
    pub schema_version: u32,
    /// Sunucunun verdiği lisans kimliği.
    pub license_id: String,
    /// Kurulumun küçük onaltılık Ed25519 açık anahtarı.
    pub install_public_key: String,
    /// İstek zamanı; UTC Unix saniyesidir.
    pub timestamp: i64,
    /// Alan ayrımlı isteğin küçük onaltılık Ed25519 imzası.
    pub signature: String,
}

impl DeactivateRequest {
    /// Lisans kimliği ve zamanı kurulum anahtarıyla imzalar.
    pub fn new(license_id: impl Into<String>, timestamp: i64, install_key: &InstallKey) -> Self {
        let mut result = Self {
            schema_version: SCHEMA_VERSION,
            license_id: license_id.into(),
            install_public_key: install_key.public_key_hex(),
            timestamp,
            signature: String::new(),
        };
        result.signature = install_key.sign(&result.message());
        result
    }

    /// İmzayı ve sunucu saatine göre iki yönlü on dakikalık pencereyi denetler.
    pub fn verify(&self, now: i64) -> Result<(), ActivationError> {
        verify(
            self.schema_version,
            &self.install_public_key,
            self.timestamp,
            &self.signature,
            &self.message(),
            now,
        )
    }

    fn message(&self) -> Zeroizing<Vec<u8>> {
        request_message(
            b"deactivate",
            self.schema_version,
            &[
                self.license_id.as_bytes(),
                self.install_public_key.as_bytes(),
            ],
            self.timestamp,
        )
    }
}

// DOMAIN ardından tür, u32 BE sürüm, bildirim sırasıyla metin alanları ve i64 BE
// zaman gelir. Her alanın önünde bayt uzunluğunu taşıyan u64 BE öneki vardır.
pub(crate) fn request_message(
    kind: &[u8],
    version: u32,
    fields: &[&[u8]],
    timestamp: i64,
) -> Zeroizing<Vec<u8>> {
    // Baştan ayırma, lisans sırrının yeniden ayırma sırasında bellekte kalmasını önler.
    let capacity = DOMAIN.len()
        + 8
        + kind.len()
        + 8
        + 4
        + fields.iter().map(|f| 8 + f.len()).sum::<usize>()
        + 8
        + 8;
    let mut result = Zeroizing::new(Vec::with_capacity(capacity));
    result.extend_from_slice(DOMAIN);
    append_field(&mut result, kind);
    append_field(&mut result, &version.to_be_bytes());
    for field in fields {
        append_field(&mut result, field);
    }
    append_field(&mut result, &timestamp.to_be_bytes());
    result
}

pub(crate) fn append_field(message: &mut Vec<u8>, field: &[u8]) {
    message.extend_from_slice(&(field.len() as u64).to_be_bytes());
    message.extend_from_slice(field);
}

pub(crate) fn verify(
    version: u32,
    public_key: &str,
    timestamp: i64,
    signature: &str,
    message: &[u8],
    now: i64,
) -> Result<(), ActivationError> {
    if version != SCHEMA_VERSION {
        return Err(ActivationError::UnsupportedVersion);
    }
    if timestamp.abs_diff(now) > 600 {
        return Err(ActivationError::TimestampOutOfRange);
    }
    let key = crate::decode_hex::<32>(public_key.as_bytes()).ok_or(ActivationError::InvalidKey)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| ActivationError::InvalidKey)?;
    let signature =
        crate::decode_hex::<64>(signature.as_bytes()).ok_or(ActivationError::InvalidSignature)?;
    key.verify_strict(message, &Signature::from_bytes(&signature))
        .map_err(|_| ActivationError::InvalidSignature)
}
