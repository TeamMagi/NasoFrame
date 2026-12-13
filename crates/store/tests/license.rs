//! Lisans deposu için sentetik şifreleme, yedek dışlama ve imha kontrolleri.

use std::fs;

use naso_store::{FileStore, LicenseStore, StoreError, destroy_with, restore_with};

const KEY: [u8; 32] = [41; 32];
const PLAINTEXT: &[u8] = b"synthetic-private-install-key-and-license-token";

#[test]
fn encrypted_round_trip_replacement_and_delete() {
    fn accepts_storage<S: naso_license::LicenseStorage<Error = StoreError>>() {}
    accepts_storage::<LicenseStore>();
    let directory = tempfile::tempdir().unwrap();
    let store = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(store.load().unwrap().is_none());
    store.save(PLAINTEXT).unwrap();
    let ciphertext = fs::read(directory.path().join("license.bin")).unwrap();
    assert!(
        !ciphertext
            .windows(PLAINTEXT.len())
            .any(|part| part == PLAINTEXT)
    );
    assert_eq!(store.load().unwrap().unwrap(), PLAINTEXT);
    store.save(PLAINTEXT).unwrap();
    assert_ne!(
        ciphertext,
        fs::read(directory.path().join("license.bin")).unwrap()
    );
    store.save(b"replacement").unwrap();
    assert!(!directory.path().join("license.bin.partial").exists());
    drop(store);

    assert!(matches!(
        LicenseStore::open_with_key(directory.path(), &[42; 32]),
        Err(StoreError::Authentication)
    ));
    let store = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.load().unwrap().unwrap(), b"replacement");
    store.delete().unwrap();
    store.delete().unwrap();
    assert!(store.load().unwrap().is_none());
}

#[test]
fn tampering_is_rejected_without_overwriting_the_record() {
    let directory = tempfile::tempdir().unwrap();
    let store = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
    store.save(PLAINTEXT).unwrap();
    drop(store);
    let path = directory.path().join("license.bin");
    let mut ciphertext = fs::read(&path).unwrap();
    ciphertext[0] ^= 1;
    fs::write(&path, &ciphertext).unwrap();
    assert!(matches!(
        LicenseStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::Authentication)
    ));
    assert_eq!(fs::read(path).unwrap(), ciphertext);
}

#[test]
fn an_open_license_blocks_destroy_then_destroy_removes_all_license_files() {
    let directory = tempfile::tempdir().unwrap();
    let store = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
    store.save(PLAINTEXT).unwrap();
    fs::write(directory.path().join("foreign.txt"), b"keep").unwrap();
    assert!(matches!(
        LicenseStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InUse)
    ));
    let mut deleted = false;
    assert!(matches!(
        destroy_with(directory.path(), |_| {
            deleted = true;
            Ok(())
        }),
        Err(StoreError::InUse)
    ));
    assert!(!deleted);
    assert_eq!(store.load().unwrap().unwrap(), PLAINTEXT);
    drop(store);
    fs::write(
        directory.path().join("license.bin.partial"),
        b"synthetic-ciphertext",
    )
    .unwrap();
    destroy_with(directory.path(), |_| {
        deleted = true;
        Ok(())
    })
    .unwrap();
    assert!(deleted);
    for name in ["license.bin", "license.bin.partial", "license.lock"] {
        assert!(!directory.path().join(name).exists());
    }
    assert_eq!(
        fs::read(directory.path().join("foreign.txt")).unwrap(),
        b"keep"
    );
}

#[test]
fn license_is_excluded_from_backup_and_restore() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let files = FileStore::open_with_key(&source, &KEY).unwrap();
    let license = LicenseStore::open_with_key(&source, &KEY).unwrap();
    license.save(PLAINTEXT).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(root.path().join("backups")).unwrap();
    for name in ["license.bin", "license.bin.partial", "license.lock"] {
        assert!(!backup.directory.join(name).exists());
    }
    let restored = root.path().join("restored");
    restore_with(&backup.directory, &restored, &recovery, |_, key| {
        assert_eq!(key, &KEY);
        Ok(())
    })
    .unwrap();
    let restored_license = LicenseStore::open_with_key(restored, &KEY).unwrap();
    assert!(restored_license.load().unwrap().is_none());
    assert_eq!(license.load().unwrap().unwrap(), PLAINTEXT);
}

#[cfg(target_os = "windows")]
#[test]
fn production_open_shares_the_existing_data_directory_key() {
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = naso_store::destroy(&self.0);
        }
    }

    let root = tempfile::tempdir().unwrap();
    let cleanup = Cleanup(root.path().to_path_buf());
    let files = FileStore::open(root.path()).unwrap();
    let license = LicenseStore::open(root.path()).unwrap();
    license.save(PLAINTEXT).unwrap();
    drop(license);
    drop(files);
    let reopened = LicenseStore::open(root.path()).unwrap();
    assert_eq!(reopened.load().unwrap().unwrap(), PLAINTEXT);
    drop(reopened);
    // LicenseStore ilk açıldığında FileStore'un mevcut anahtarını değiştirmiş
    // olsaydı bu açılış şifreli anahtar kontrolünü geçemezdi.
    drop(FileStore::open(root.path()).unwrap());
    drop(cleanup);
}
