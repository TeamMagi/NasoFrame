//! Sunucunun imzaladığı lisans belirteçleri ve ağsız geçerlilik değerlendirmesi.

use ed25519_dalek::{Signature, Signer, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{SigningKey, decode_hex};

const DOMAIN: &[u8] = b"nasoframe/license/v1\0";
const DAY_SECONDS: i64 = 86_400;
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Lisans belirtecinin biçim, içerik veya imza hatası; belirteci içermez.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LicenseTokenError {
    /// Kodlama veya JSON yapısı geçersizdir.
    #[error("Lisans belirteci biçimi geçersiz")]
    InvalidFormat,
    /// Şema sürümü desteklenmiyordur.
    #[error("Lisans belirteci sürümü desteklenmiyor")]
    UnsupportedVersion,
    /// Lisans alanları tutarsızdır.
    #[error("Lisans alanları geçersiz")]
    InvalidClaims,
    /// Sunucu açık anahtarı geçersizdir.
    #[error("Lisans sunucusu açık anahtarı geçersiz")]
    InvalidKey,
    /// İmza doğrulanamamıştır.
    #[error("Lisans imzası doğrulanamadı")]
    InvalidSignature,
}

/// Sunucunun yetkilendirdiği lisans alanları; zamanlar Unix saniyesidir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LicenseClaims {
    /// Bu protokolde desteklenen sürüm: 1.
    pub schema_version: u32,
    /// Sunucunun verdiği lisans kimliği.
    pub license_id: String,
    /// Kurulumun 64 küçük onaltılık karakterli Ed25519 açık anahtarı.
    pub install_public_key: String,
    /// Lisans sahibi kliniğin adı.
    pub clinic_name: String,
    /// Lisansın izin verdiği eşzamanlı kurulum sayısı.
    pub seats: u32,
    /// Belirtecin düzenlendiği Unix saniyesi.
    pub issued_at: i64,
    /// Lisansın geçersiz olmaya başladığı Unix saniyesi.
    pub expires_at: i64,
    /// Yenileme olmadan kullanımın bittiği Unix saniyesi.
    pub offline_until: i64,
}

impl LicenseClaims {
    fn validate(&self) -> Result<(), LicenseTokenError> {
        if self.schema_version != 1 {
            return Err(LicenseTokenError::UnsupportedVersion);
        }
        let public = decode_hex::<32>(self.install_public_key.as_bytes())
            .ok_or(LicenseTokenError::InvalidClaims)?;
        if self.license_id.trim().is_empty()
            || self.clinic_name.trim().is_empty()
            || self.seats == 0
            || self.expires_at <= self.issued_at
            || self.offline_until <= self.issued_at
            || VerifyingKey::from_bytes(&public).is_err()
        {
            return Err(LicenseTokenError::InvalidClaims);
        }
        Ok(())
    }
}

/// Aktarımı açıkça istenen, bellekte sıfırlanan ve günlüklerde gizlenen belirteç.
pub struct LicenseToken(Zeroizing<String>);

impl LicenseToken {
    /// Ağ aktarımı veya şifreli saklama için belirtecin metnini verir.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for LicenseToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LicenseToken([gizli])")
    }
}

impl std::fmt::Display for LicenseToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[gizli]")
    }
}

/// Alanları bir kez JSON'a çevirip tam baytlarını sunucunun anahtarıyla imzalar.
/// Çıktı, dolgusuz `base64url(payload).base64url(imza)` biçimindedir.
pub fn sign_license(
    claims: &LicenseClaims,
    key: &SigningKey,
) -> Result<LicenseToken, LicenseTokenError> {
    claims.validate()?;
    let payload = serde_json::to_vec(claims).map_err(|_| LicenseTokenError::InvalidFormat)?;
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(LicenseTokenError::InvalidFormat);
    }
    let signature = key.inner().sign(&message(&payload));
    let mut encoded = Zeroizing::new(String::with_capacity(payload.len().div_ceil(3) * 4 + 87));
    encode_base64url(&payload, &mut encoded);
    encoded.push('.');
    encode_base64url(&signature.to_bytes(), &mut encoded);
    Ok(LicenseToken(encoded))
}

/// İmzayı, JSON'u yeniden serileştirmeden alınan payload baytları üzerinde doğrular.
/// Süre ve kurulum eşleşmesi için ayrıca [`evaluate`] kullanılır.
pub fn verify_license(
    token: &str,
    server_public_key: &str,
) -> Result<LicenseClaims, LicenseTokenError> {
    if token.len() > MAX_PAYLOAD_BYTES.div_ceil(3) * 4 + 87 {
        return Err(LicenseTokenError::InvalidFormat);
    }
    let (payload, signature) = token
        .split_once('.')
        .ok_or(LicenseTokenError::InvalidFormat)?;
    let payload = decode_base64url(payload)?;
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(LicenseTokenError::InvalidFormat);
    }
    let signature: [u8; 64] = decode_base64url(signature)?
        .try_into()
        .map_err(|_| LicenseTokenError::InvalidFormat)?;
    let public =
        decode_hex::<32>(server_public_key.as_bytes()).ok_or(LicenseTokenError::InvalidKey)?;
    let public = VerifyingKey::from_bytes(&public).map_err(|_| LicenseTokenError::InvalidKey)?;
    public
        .verify_strict(&message(&payload), &Signature::from_bytes(&signature))
        .map_err(|_| LicenseTokenError::InvalidSignature)?;
    let claims: LicenseClaims =
        serde_json::from_slice(&payload).map_err(|_| LicenseTokenError::InvalidFormat)?;
    claims.validate()?;
    Ok(claims)
}

/// Ağsız kullanımın güncel durumu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LicenseState {
    /// Sunucu açık anahtarı verilmemiştir; geliştirme ortamında denetim kapalıdır.
    Disabled,
    /// İmza, kurulum, saat ve süreler geçerlidir.
    Valid(LicenseClaims),
    /// Lisans süresi dolmuştur.
    Expired,
    /// Sunucuya yeniden bağlanma süresi aşılmıştır.
    OfflineTooLong,
    /// Saat, güvenilen en yüksek zamandan bir günden fazla geridedir.
    ClockRolledBack,
    /// Belirteç başka bir kuruluma aittir.
    WrongInstall,
    /// Biçim, alanlar, sürüm veya imza geçersizdir.
    Invalid,
    /// Saklanmış belirteç yoktur.
    Missing,
}

/// Lisans durumu ve şifreli depoya geri yazılacak zaman üst sınırı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    /// Lisansın bu değerlendirmedeki durumu.
    pub state: LicenseState,
    /// Görülen en büyük güvenilen Unix saniyesi.
    pub high_water: i64,
}

/// İmzalı lisansı ağ erişmeden değerlendirir; geçersiz veya eksik belirteç zamanı artırmaz.
/// Başarılı doğrulamada üst sınır `max(high_water, now, issued_at)` olur.
/// Öncelik: başka kurulum, saat geri alma, lisans bitişi, çevrimdışı sınır.
/// Tam bir günlük geri alma kabul edilir; süre sınırlarının kendisi kabul edilmez.
pub fn evaluate(
    token: Option<&str>,
    server_public_key: &str,
    install_public_key: &str,
    now: i64,
    high_water: i64,
) -> Evaluation {
    let Some(token) = token else {
        return Evaluation {
            state: LicenseState::Missing,
            high_water,
        };
    };
    let Ok(claims) = verify_license(token, server_public_key) else {
        return Evaluation {
            state: LicenseState::Invalid,
            high_water,
        };
    };
    let next_high_water = high_water.max(now).max(claims.issued_at);
    let state = if claims.install_public_key != install_public_key {
        LicenseState::WrongInstall
    } else if now.saturating_add(DAY_SECONDS) < next_high_water {
        LicenseState::ClockRolledBack
    } else if now >= claims.expires_at {
        LicenseState::Expired
    } else if now >= claims.offline_until {
        LicenseState::OfflineTooLong
    } else {
        LicenseState::Valid(claims)
    };
    Evaluation {
        state,
        high_water: next_high_water,
    }
}

fn message(payload: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(DOMAIN.len() + payload.len());
    result.extend_from_slice(DOMAIN);
    result.extend_from_slice(payload);
    result
}

pub(crate) fn encode_base64url(bytes: &[u8], target: &mut String) {
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        target.push(char::from(BASE64URL[usize::from(a >> 2)]));
        match chunk {
            [_, b, c] => {
                target.push(char::from(BASE64URL[usize::from((a & 3) << 4 | b >> 4)]));
                target.push(char::from(BASE64URL[usize::from((b & 15) << 2 | c >> 6)]));
                target.push(char::from(BASE64URL[usize::from(c & 63)]));
            }
            [_, b] => {
                target.push(char::from(BASE64URL[usize::from((a & 3) << 4 | b >> 4)]));
                target.push(char::from(BASE64URL[usize::from((b & 15) << 2)]));
            }
            _ => target.push(char::from(BASE64URL[usize::from((a & 3) << 4)])),
        }
    }
}

pub(crate) fn decode_base64url(encoded: &str) -> Result<Vec<u8>, LicenseTokenError> {
    if encoded.is_empty() || encoded.len() % 4 == 1 {
        return Err(LicenseTokenError::InvalidFormat);
    }
    let mut result = Vec::with_capacity(encoded.len() / 4 * 3 + 2);
    for chunk in encoded.as_bytes().chunks(4) {
        let mut values = [0_u8; 4];
        for (byte, target) in chunk.iter().zip(&mut values) {
            *target = match byte {
                b'A'..=b'Z' => Ok(byte - b'A'),
                b'a'..=b'z' => Ok(byte - b'a' + 26),
                b'0'..=b'9' => Ok(byte - b'0' + 52),
                b'-' => Ok(62),
                b'_' => Ok(63),
                _ => Err(LicenseTokenError::InvalidFormat),
            }?;
        }
        match &values[..chunk.len()] {
            [a, b, c, d] => {
                result.push(a << 2 | b >> 4);
                result.push(b << 4 | c >> 2);
                result.push(c << 6 | d);
            }
            [a, b, c] if c & 3 == 0 => {
                result.push(a << 2 | b >> 4);
                result.push(b << 4 | c >> 2);
            }
            [a, b] if b & 15 == 0 => result.push(a << 2 | b >> 4),
            _ => return Err(LicenseTokenError::InvalidFormat),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{decode_base64url, encode_base64url};

    #[test]
    fn base64url_vectors_and_canonical_bits() {
        for (bytes, expected) in [
            (&b"f"[..], "Zg"),
            (&b"fo"[..], "Zm8"),
            (&b"foo"[..], "Zm9v"),
            (&[251, 255, 255][..], "-___"),
        ] {
            let mut encoded = String::new();
            encode_base64url(bytes, &mut encoded);
            assert_eq!(encoded, expected);
            assert_eq!(decode_base64url(expected).unwrap(), bytes);
        }
        for bad in ["", "A", "Zh", "Zm9", "Zg==", "Zm+8", "Zm/8", "Z g", "é"] {
            assert!(decode_base64url(bad).is_err(), "{bad}");
        }
    }
}
