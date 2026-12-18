use crate::ContractError;
use crate::error::validate_field;

/// Model anahtarı protokolünün sözleşme sürümü.
pub const MODEL_KEYS_SCHEMA_VERSION: u32 = 1;

/// Sır içermeyen model paketi kimliği.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageIdentity {
    /// Güvenli yol bileşeni olan paket adı.
    pub name: String,
    /// Güvenli yol bileşeni olan paket sürümü.
    pub version: String,
    /// 32 küçük onaltılık karakterli opak anahtar kimliği.
    pub key_id: String,
    /// Varsa şifreli zarfın 64 küçük onaltılık karakterli özeti.
    pub cipher_sha256: Option<String>,
}

impl PackageIdentity {
    /// Yol bileşenlerini ve onaltılık alanların kodlamasını doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        validate_field(safe_component(&self.name), "name")?;
        validate_field(safe_component(&self.version), "version")?;
        validate_field(lower_hex(&self.key_id, 32), "key_id")?;
        validate_field(
            self.cipher_sha256.as_ref().is_none_or(|v| lower_hex(v, 64)),
            "cipher_sha256",
        )
    }
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.ends_with('.')
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        // Windows aygıt adları normal yol bileşeni değildir.
        && !matches!(value.split('.').next().unwrap_or("").to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" |
            "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")
}
