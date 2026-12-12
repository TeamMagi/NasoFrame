//! İş deposu için Windows Credential Manager ve macOS Keychain bağlantısı.

use std::path::Path;
use zeroize::Zeroizing;

use crate::StoreError;

#[cfg(any(target_os = "windows", target_os = "macos"))]
const SERVICE: &str = "com.nasoframe.jobs.v1";
const KEY_LEN: usize = 32;

// Çağıran taraf gerçek dizin yolunu ve dizinin süreç kilidini sağlar.
pub(super) fn load_key(
    directory: &Path,
    database_exists: bool,
) -> Result<Zeroizing<[u8; KEY_LEN]>, StoreError> {
    #[cfg(target_os = "windows")]
    {
        let store = windows_native_keyring_store::Store::new()
            .map_err(|_| StoreError::KeyStoreUnavailable)?;
        let modifiers = std::collections::HashMap::from([("persistence", "Local")]);
        load_or_create(store.as_ref(), directory, database_exists, Some(&modifiers))
    }

    #[cfg(target_os = "macos")]
    {
        let store = apple_native_keyring_store::keychain::Store::new()
            .map_err(|_| StoreError::KeyStoreUnavailable)?;
        load_or_create(store.as_ref(), directory, database_exists, None)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (directory, database_exists);
        Err(StoreError::UnsupportedKeyStore)
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn load_or_create(
    store: &dyn keyring_core::api::CredentialStoreApi,
    directory: &Path,
    database_exists: bool,
    modifiers: Option<&std::collections::HashMap<&str, &str>>,
) -> Result<Zeroizing<[u8; KEY_LEN]>, StoreError> {
    let account = account_for(directory);
    let entry = store
        .build(SERVICE, &account, modifiers)
        .map_err(|_| StoreError::KeyStoreUnavailable)?;

    let mut key = Zeroizing::new([0; KEY_LEN]);
    match entry.get_secret() {
        Ok(secret) => {
            let secret = Zeroizing::new(secret);
            if secret.len() != KEY_LEN {
                return Err(StoreError::InvalidKey);
            }
            key.copy_from_slice(&secret);
        }
        Err(keyring_core::Error::NoEntry) if !database_exists => {
            getrandom::fill(&mut key[..]).map_err(|_| StoreError::RandomKey)?;
            entry
                .set_secret(&key[..])
                .map_err(|_| StoreError::KeyStoreUnavailable)?;
        }
        Err(keyring_core::Error::NoEntry) => return Err(StoreError::MissingKey),
        Err(_) => return Err(StoreError::KeyStoreUnavailable),
    }
    Ok(key)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn account_for(directory: &Path) -> String {
    use sha2::Digest as _;
    use std::fmt::Write as _;

    let digest = sha2::Sha256::digest(directory.as_os_str().as_encoded_bytes());
    let mut account = String::with_capacity(KEY_LEN * 2);
    for byte in digest.iter() {
        let _ = write!(account, "{byte:02x}");
    }
    account
}
