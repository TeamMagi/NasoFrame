//! İş deposu için Windows Credential Manager ve macOS Keychain bağlantısı.

use std::path::Path;
use zeroize::Zeroizing;

use crate::StoreError;

#[cfg(any(target_os = "windows", target_os = "macos"))]
const SERVICE: &str = "com.nasoframe.jobs.v1";
const KEY_LEN: usize = 32;

/// Kurtarılan anahtarı kaydeder; farklı bir mevcut anahtarı değiştirmez.
pub(super) fn install_key(directory: &Path, key: &[u8; KEY_LEN]) -> Result<(), StoreError> {
    update_key(directory, Some(key))
}

/// Anahtar kaydını siler; kayıt zaten yoksa başarı döndürür.
pub(super) fn delete_key(directory: &Path) -> Result<(), StoreError> {
    update_key(directory, None)
}

fn update_key(directory: &Path, key: Option<&[u8; KEY_LEN]>) -> Result<(), StoreError> {
    #[cfg(target_os = "windows")]
    {
        let store = windows_native_keyring_store::Store::new()
            .map_err(|_| StoreError::KeyStoreUnavailable)?;
        let modifiers = std::collections::HashMap::from([("persistence", "Local")]);
        update_entry(store.as_ref(), directory, key, Some(&modifiers))
    }

    #[cfg(target_os = "macos")]
    {
        let store = apple_native_keyring_store::keychain::Store::new()
            .map_err(|_| StoreError::KeyStoreUnavailable)?;
        update_entry(store.as_ref(), directory, key, None)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (directory, key);
        Err(StoreError::UnsupportedKeyStore)
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn update_entry(
    store: &dyn keyring_core::api::CredentialStoreApi,
    directory: &Path,
    key: Option<&[u8; KEY_LEN]>,
    modifiers: Option<&std::collections::HashMap<&str, &str>>,
) -> Result<(), StoreError> {
    // Oluşturma, geri yükleme ve silme aynı süreçler arası kilidi kullanır.
    let key_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("key.lock"))?;
    key_lock.lock()?;

    let entry = store
        .build(SERVICE, &account_for(directory), modifiers)
        .map_err(|_| StoreError::KeyStoreUnavailable)?;
    let Some(key) = key else {
        return match entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(_) => Err(StoreError::KeyStoreUnavailable),
        };
    };
    match entry.get_secret() {
        Ok(secret) => {
            let secret = Zeroizing::new(secret);
            if secret.as_slice() == key {
                Ok(())
            } else {
                Err(StoreError::KeyExists)
            }
        }
        Err(keyring_core::Error::NoEntry) => entry
            .set_secret(key)
            .map_err(|_| StoreError::KeyStoreUnavailable),
        Err(_) => Err(StoreError::KeyStoreUnavailable),
    }
}

// Çağıran taraf gerçek dizin yolunu ve dizinin süreç kilidini sağlar.
pub(super) fn load_key(
    directory: &Path,
    database_exists: bool,
) -> Result<Zeroizing<[u8; KEY_LEN]>, StoreError> {
    // Lisans veya koltuk kaydı ilk/tek şifreli veri olabilir. Diğer depolar
    // açılırken kayıp anahtarın yerine yenisini üretip kayıtları erişilemez bırakmayalım.
    let database_exists = database_exists
        || directory.join("license.bin").try_exists()?
        || directory.join("seat.bin").try_exists()?;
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
    // İş ve dosya deposu ilk kez aynı anda açılırsa ikisi ayrı anahtar üretmesin.
    let creation_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("key.lock"))?;
    creation_lock.lock()?;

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

// Gerçek Windows Credential Manager'a yazar; yalnız geçici bir dizine ait kaydı kullanır
// ve siler. Windows CI'da koşar.
#[cfg(all(test, target_os = "windows"))]
mod tests {
    use std::path::PathBuf;

    use keyring_core::api::CredentialStoreApi as _;

    use super::*;

    /// Testin yazdığı kimlik bilgisini, test başarısız olsa da siler.
    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Ok(store) = windows_native_keyring_store::Store::new()
                && let Ok(entry) = store.build(SERVICE, &account_for(&self.0), None)
            {
                let _ = entry.delete_credential();
            }
        }
    }

    #[test]
    fn license_only_directory_with_missing_key_never_creates_another_key() {
        let directory = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(directory.path().to_path_buf());
        std::fs::write(
            directory.path().join("license.bin"),
            b"synthetic-ciphertext",
        )
        .unwrap();
        // Çağıran depo henüz kendi veritabanını oluşturmamış olsa bile lisans
        // kaydı anahtar kaybını görünür kılar; çağrı anahtar üretmez.
        assert!(matches!(
            load_key(directory.path(), false),
            Err(StoreError::MissingKey)
        ));
        std::fs::remove_file(directory.path().join("license.bin")).unwrap();
        // Kayıt gerçekten yoksa ilk açılış yine anahtar üretebilir.
        assert!(load_key(directory.path(), false).is_ok());
    }

    #[test]
    fn key_round_trips_through_windows_credential_manager() {
        let directory = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(directory.path().to_path_buf());

        // Veritabanı varken kayıt yoksa yeni anahtar üretilmez.
        assert!(matches!(
            load_key(directory.path(), true),
            Err(StoreError::MissingKey)
        ));
        // İlk açılış anahtar üretir, sonraki açılış aynısını okur.
        let created = load_key(directory.path(), false).unwrap();
        let loaded = load_key(directory.path(), true).unwrap();
        assert_eq!(*created, *loaded);
        assert_ne!(*created, [0; KEY_LEN]);
    }

    #[test]
    fn install_and_delete_preserve_existing_windows_key() {
        let directory = tempfile::tempdir().unwrap();
        let _cleanup = Cleanup(directory.path().to_path_buf());
        let key = [93; KEY_LEN];

        delete_key(directory.path()).unwrap();
        install_key(directory.path(), &key).unwrap();
        install_key(directory.path(), &key).unwrap();
        assert!(matches!(
            install_key(directory.path(), &[94; KEY_LEN]),
            Err(StoreError::KeyExists)
        ));
        assert_eq!(*load_key(directory.path(), true).unwrap(), key);
        delete_key(directory.path()).unwrap();
        delete_key(directory.path()).unwrap();
        assert!(matches!(
            load_key(directory.path(), true),
            Err(StoreError::MissingKey)
        ));
    }
}
