//! Veri dizininin ortak anahtarıyla şifrelenen, yedeğe alınmayan lisans kaydı.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use zeroize::Zeroizing;

use crate::{StoreError, crypto::RecordCipher, keys};

const AAD: &[u8] = b"nasoframe/license-store/v1";
/// Yöneticinin 128 KiB kayıt sınırı ve şifreleme ek yükü için bolca yeterlidir.
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// Kurulum anahtarı, belirteç ve saat bilgisinin opak baytlarını şifreli saklar.
///
/// `license.lock` depo yaşadığı sürece tutulur; aynı dizin ikinci kez açılamaz.
/// Anahtar `FileStore`, `JobStore` ve `LinkStore` ile paylaşılır. Depo içeriği
/// kurtarma yedeğine girmez. Dönen açık baytları çağıran taraf korumalıdır.
pub struct LicenseStore {
    directory: PathBuf,
    cipher: RecordCipher,
    access: Mutex<()>,
    _lock: File,
}

impl LicenseStore {
    /// Veri dizininin mevcut işletim sistemi anahtarını yükler; yoksa ilk kez üretir.
    /// Mevcut şifreli veri varken anahtar kayıpsa yeni anahtar üretmez.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }

    /// Verilen anahtarla açar; işletim sistemi anahtar deposunu değiştirmez.
    pub fn open_with_key(directory: impl AsRef<Path>, key: &[u8; 32]) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), |_, _| Ok(Zeroizing::new(*key)))
    }

    fn open_with(
        directory: &Path,
        load_key: impl FnOnce(&Path, bool) -> Result<Zeroizing<[u8; 32]>, StoreError>,
    ) -> Result<Self, StoreError> {
        fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("license.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let mut existing = false;
        for name in [
            "jobs.sqlite3",
            "clinic.sqlite3",
            "files.sqlite3",
            "link.sqlite3",
            "license.bin",
            "seat.bin",
        ] {
            existing |= directory.join(name).try_exists()?;
        }
        let key = load_key(&directory, existing)?;
        let store = Self {
            directory,
            cipher: RecordCipher::new(&key),
            access: Mutex::new(()),
            _lock: lock,
        };
        // Yanlış anahtarla açılan depo mevcut kaydın üzerine yazamasın.
        if let Some(bytes) = store.load()? {
            let _plaintext = Zeroizing::new(bytes);
        }
        remove_if_exists(&store.directory.join("license.bin.partial"))?;
        Ok(store)
    }

    /// Kaydı doğrulayarak çözer; hiç kaydedilmemiş veya silinmişse `None` döner.
    pub fn load(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let _access = self.access.lock().map_err(|_| StoreError::InvalidRecord)?;
        let path = self.directory.join("license.bin");
        match fs::symlink_metadata(&path) {
            // Aşırı büyük (bozuk) dosya belleğe alınmadan reddedilir.
            Ok(metadata) if metadata.file_type().is_file() && metadata.len() <= MAX_FILE_BYTES => {}
            Ok(_) => return Err(StoreError::InvalidRecord),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        Ok(Some(self.cipher.open_aad(AAD, &fs::read(path)?)?))
    }

    /// Baytları şifreler; senkronize geçici dosyayı atomik olarak `license.bin` yapar.
    /// Atomik değiştirmeye kadar oluşan hatalar mevcut kaydı korur. Dizin
    /// senkronizasyonu hata verirse yeni kayıt görünür olabilir; geçici dosyada
    /// da yalnız şifreli veri vardır.
    pub fn save(&self, bytes: &[u8]) -> Result<(), StoreError> {
        let _access = self.access.lock().map_err(|_| StoreError::InvalidRecord)?;
        let ciphertext = self.cipher.seal_aad(AAD, bytes)?;
        let partial = self.directory.join("license.bin.partial");
        remove_if_exists(&partial)?;
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&partial)?;
            file.write_all(&ciphertext)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&partial, self.directory.join("license.bin"))?;
            sync_directory(&self.directory)
        })();
        if result.is_err() {
            let _ = remove_if_exists(&partial);
        }
        result
    }

    /// Kaydı ve varsa yarım yazımı siler; ortak veri dizini anahtarını korur.
    pub fn delete(&self) -> Result<(), StoreError> {
        let _access = self.access.lock().map_err(|_| StoreError::InvalidRecord)?;
        remove_if_exists(&self.directory.join("license.bin"))?;
        remove_if_exists(&self.directory.join("license.bin.partial"))?;
        sync_directory(&self.directory)
    }
}

// Bağımlılık yönü store -> license'dır; lisans çekirdeği depodan bağımsız kalır.
impl naso_license::LicenseStorage for LicenseStore {
    type Error = StoreError;

    fn load(&self) -> Result<Option<Vec<u8>>, Self::Error> {
        LicenseStore::load(self)
    }

    fn save(&self, bytes: &[u8]) -> Result<(), Self::Error> {
        LicenseStore::save(self, bytes)
    }

    fn delete(&self) -> Result<(), Self::Error> {
        LicenseStore::delete(self)
    }
}

fn remove_if_exists(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn sync_directory(directory: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_loading_detects_all_shared_encrypted_stores() {
        for existing_name in [
            "jobs.sqlite3",
            "clinic.sqlite3",
            "files.sqlite3",
            "link.sqlite3",
            "license.bin",
            "seat.bin",
        ] {
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join(existing_name), b"sentetik").unwrap();
            let mut called = false;
            let result = LicenseStore::open_with(directory.path(), |path, existing| {
                called = true;
                assert_eq!(path, directory.path().canonicalize().unwrap());
                assert!(existing);
                // Gerçek anahtar yükleyici mevcut veri için bu hatayı döndürür;
                // yeni anahtar üretip üzerine yazmaya çalışmamalıdır.
                Err(StoreError::MissingKey)
            });
            assert!(called);
            assert!(matches!(result, Err(StoreError::MissingKey)));
            assert_eq!(
                fs::read(directory.path().join(existing_name)).unwrap(),
                b"sentetik"
            );
        }
    }
}
