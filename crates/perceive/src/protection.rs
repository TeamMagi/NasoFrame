//! Korumalı model yüklemesinin anahtar erişimi ve derleme politikası.

use std::time::{SystemTime, UNIX_EPOCH};

use naso_contracts::PackageIdentity;
use naso_license::ModelKeyLease;

use crate::Error;

/// Güncel lisans yetkisiyle paket anahtarı kiralayan host sınırı.
pub trait ModelKeyAccess: Send + Sync {
    /// Anahtar yokluğunu ve lisans reddini ayrı sabit hatalarla bildirir.
    fn acquire(&self, id: &PackageIdentity) -> Result<ModelKeyLease, Error>;
}

/// Yalnız korumalı yükleyicide uygulanan, derleme sırasında sabitlenen politika.
pub const REQUIRE_ENCRYPTED_MODELS: bool = match option_env!("NASO_REQUIRE_ENCRYPTED_MODELS") {
    None => !cfg!(debug_assertions),
    // `str` eşleştirmesi const bağlamda kararlı değildir; bayt dilimi kalıbı kullanılır.
    Some(value) => match value.as_bytes() {
        [b'1'] => true,
        [b'0'] => false,
        _ => panic!("NASO_REQUIRE_ENCRYPTED_MODELS yalnız 0 veya 1 olabilir"),
    },
};

/// Derlemenin korumalı yükleyicide şifreli model gerektirip gerektirmediğini verir.
pub const fn requires_encrypted_models() -> bool {
    REQUIRE_ENCRYPTED_MODELS
}

/// Model güncellemesini derlemenin şifreleme politikasına göre denetler.
pub fn check_model_encryption(encrypted: bool) -> Result<(), Error> {
    enforce_policy(encrypted, REQUIRE_ENCRYPTED_MODELS)
}

pub(crate) fn enforce_policy(encrypted: bool, required: bool) -> Result<(), Error> {
    if required && !encrypted {
        Err(Error::PlaintextForbidden)
    } else {
        Ok(())
    }
}

pub(crate) fn unix_now() -> Result<i64, Error> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Internal)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| Error::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn politika_tablosu() {
        for (encrypted, required, expected) in [
            (false, true, Err(Error::PlaintextForbidden)),
            (false, false, Ok(())),
            (true, true, Ok(())),
            (true, false, Ok(())),
        ] {
            assert_eq!(enforce_policy(encrypted, required), expected);
        }
    }

    #[test]
    fn check_model_encryption_derleme_politikasina_uyar() {
        assert_eq!(check_model_encryption(true), Ok(()));
        let expected = if requires_encrypted_models() {
            Err(Error::PlaintextForbidden)
        } else {
            Ok(())
        };
        assert_eq!(check_model_encryption(false), expected);
    }
}
