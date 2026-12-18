//! Koltuk deposunun sentetik şifreleme, kilitleme ve dosya bütünlüğü kontrolleri.

use std::fs;

use naso_store::{LicenseStore, SeatStore, StoreError};

const KEY: [u8; 32] = [51; 32];
const PLAINTEXT: &[u8] = b"sentetik-koltuk-eslestirme-belirteci";
const MAX_FILE_BYTES: usize = 256 * 1024;

#[test]
fn encrypted_round_trip_and_atomic_replacement() {
    let directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.load().unwrap(), None);
    store.save(PLAINTEXT).unwrap();
    let ciphertext = fs::read(directory.path().join("seat.bin")).unwrap();
    assert!(
        !ciphertext
            .windows(PLAINTEXT.len())
            .any(|part| part == PLAINTEXT)
    );
    assert_eq!(store.load().unwrap().unwrap(), PLAINTEXT);
    store.save(PLAINTEXT).unwrap();
    assert_ne!(
        ciphertext,
        fs::read(directory.path().join("seat.bin")).unwrap()
    );
    store.save(b"yeni-kayit").unwrap();
    assert!(!directory.path().join("seat.bin.partial").exists());
    drop(store);
    let reopened = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(reopened.load().unwrap().unwrap(), b"yeni-kayit");
}

#[test]
fn license_and_seat_records_cannot_be_interchanged() {
    let directory = tempfile::tempdir().unwrap();
    let license = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
    let seat = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    license.save(PLAINTEXT).unwrap();
    seat.save(PLAINTEXT).unwrap();
    let license_bytes = fs::read(directory.path().join("license.bin")).unwrap();
    let seat_bytes = fs::read(directory.path().join("seat.bin")).unwrap();
    drop((license, seat));

    fs::write(directory.path().join("seat.bin"), &license_bytes).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
    assert_eq!(
        fs::read(directory.path().join("seat.bin")).unwrap(),
        license_bytes
    );
    fs::write(directory.path().join("license.bin"), &seat_bytes).unwrap();
    // Lisans deposunun mevcut doğrulama hatası sözleşmesi korunur.
    assert!(matches!(
        LicenseStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::Authentication)
    ));
    assert_eq!(
        fs::read(directory.path().join("license.bin")).unwrap(),
        seat_bytes
    );
}

#[test]
fn opening_removes_partial_files_and_rejects_a_second_instance() {
    let directory = tempfile::tempdir().unwrap();
    let partial = directory.path().join("seat.bin.partial");
    fs::write(&partial, b"sentetik-yarim-sifreli-kayit").unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(!partial.exists());
    assert_eq!(store.load().unwrap(), None);
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InUse)
    ));
    store.save(PLAINTEXT).unwrap();
    drop(store);
    fs::write(&partial, b"sentetik-yarim-sifreli-kayit").unwrap();
    let reopened = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(!partial.exists());
    assert_eq!(reopened.load().unwrap().unwrap(), PLAINTEXT);
}

#[test]
fn delete_removes_record_and_partial_and_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    store.save(PLAINTEXT).unwrap();
    fs::write(directory.path().join("seat.bin.partial"), b"sentetik-yarim").unwrap();
    store.delete().unwrap();
    store.delete().unwrap();
    assert_eq!(store.load().unwrap(), None);
    for name in ["seat.bin", "seat.bin.partial"] {
        assert!(!directory.path().join(name).exists());
    }
    // Silme, açık deponun tek örnek kilidini bırakmaz.
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InUse)
    ));
}

#[test]
fn wrong_key_and_tampering_preserve_the_record() {
    let directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    store.save(PLAINTEXT).unwrap();
    drop(store);
    let path = directory.path().join("seat.bin");
    let mut ciphertext = fs::read(&path).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &[52; 32]),
        Err(StoreError::InvalidRecord)
    ));
    assert_eq!(fs::read(&path).unwrap(), ciphertext);
    // Başarısız açılış kilidi bırakır; doğru anahtarla yeniden açılabilir.
    drop(SeatStore::open_with_key(directory.path(), &KEY).unwrap());
    ciphertext[0] ^= 1;
    fs::write(&path, &ciphertext).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
    assert_eq!(fs::read(path).unwrap(), ciphertext);
}

#[test]
fn oversized_disk_record_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join("seat.bin"),
        vec![0; MAX_FILE_BYTES + 1],
    )
    .unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
}

#[test]
fn size_limit_includes_encryption_overhead_and_preserves_previous_record() {
    let directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    // XChaCha20-Poly1305 zarfı 24 bayt nonce ve 16 bayt etiket taşır.
    let largest = vec![7; MAX_FILE_BYTES - 40];
    store.save(&largest).unwrap();
    assert_eq!(store.load().unwrap().unwrap(), largest);
    let path = directory.path().join("seat.bin");
    let ciphertext = fs::read(&path).unwrap();
    assert_eq!(ciphertext.len(), MAX_FILE_BYTES);
    for length in [MAX_FILE_BYTES - 39, MAX_FILE_BYTES + 1] {
        assert!(matches!(
            store.save(&vec![8; length]),
            Err(StoreError::InvalidRecord)
        ));
        assert_eq!(fs::read(&path).unwrap(), ciphertext);
        assert!(!directory.path().join("seat.bin.partial").exists());
    }
}

#[test]
fn a_failed_partial_write_preserves_the_previous_record() {
    let directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    store.save(PLAINTEXT).unwrap();
    let path = directory.path().join("seat.bin");
    let before = fs::read(&path).unwrap();
    let partial = directory.path().join("seat.bin.partial");
    fs::create_dir(&partial).unwrap();
    assert!(store.save(b"yeni-kayit").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(store.load().unwrap().unwrap(), PLAINTEXT);
    fs::remove_dir(partial).unwrap();
    store.save(b"yeni-kayit").unwrap();
    assert_eq!(store.load().unwrap().unwrap(), b"yeni-kayit");
}

#[test]
fn a_directory_cannot_replace_the_record() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("seat.bin");
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
    fs::remove_dir(&path).unwrap();
    let store = SeatStore::open_with_key(directory.path(), &KEY).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(store.load(), Err(StoreError::InvalidRecord)));
    assert!(matches!(
        store.save(PLAINTEXT),
        Err(StoreError::InvalidRecord)
    ));
    assert!(path.is_dir());
}

#[test]
fn seat_is_excluded_from_backup_and_restore() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("kaynak");
    let files = naso_store::FileStore::open_with_key(&source, &KEY).unwrap();
    let seat = SeatStore::open_with_key(&source, &KEY).unwrap();
    seat.save(PLAINTEXT).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(root.path().join("yedekler")).unwrap();
    for name in ["seat.bin", "seat.bin.partial", "seat.lock"] {
        assert!(!backup.directory.join(name).exists());
    }
    let restored = root.path().join("geri-yuklenen");
    naso_store::restore_with(&backup.directory, &restored, &recovery, |_, key| {
        assert_eq!(key, &KEY);
        Ok(())
    })
    .unwrap();
    let restored_seat = SeatStore::open_with_key(restored, &KEY).unwrap();
    assert_eq!(restored_seat.load().unwrap(), None);
    assert_eq!(seat.load().unwrap().unwrap(), PLAINTEXT);
}

#[cfg(unix)]
#[test]
fn symbolic_links_including_dangling_ones_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let target = foreign.path().join("koru.bin");
    fs::write(&target, b"sentetik-korunan").unwrap();
    let path = directory.path().join("seat.bin");
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"sentetik-korunan");
    fs::remove_file(&target).unwrap();
    assert!(matches!(
        SeatStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InvalidRecord)
    ));
}
