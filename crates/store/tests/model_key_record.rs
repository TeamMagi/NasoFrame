//! Model anahtarı içeren opak lisans kaydının boyutunu ve disk gizliliğini sınar.

use std::{fs, path::Path};

use naso_store::{LicenseStore, StoreError};

const KEY: [u8; 32] = [0x41; 32];
// license::manager içindeki özel MAX_RECORD_BYTES sabitinin kabul sınırı.
const MANAGER_MAX_RECORD_BYTES: usize = 128 * 1024;
const CEK: &[u8; 32] = b"synthetic-model-cek-0123456789ab";
const CEK_HEX: &[u8] = b"73796e7468657469632d6d6f64656c2d63656b2d303132333435363738396162";

fn assert_no_plaintext(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            assert_no_plaintext(&entry.path());
        } else if kind.is_file() {
            let bytes = fs::read(entry.path()).unwrap();
            for pattern in [CEK.as_slice(), CEK_HEX] {
                assert!(
                    !bytes.windows(pattern.len()).any(|part| part == pattern),
                    "Depo dosyasında açık anahtar deseni bulundu: {}",
                    entry.path().display()
                );
            }
        }
    }
}

#[test]
fn license_store_contains_no_raw_key() {
    // Store opaktır: manager'ın 128 KiB sınırını uygulamaz. Dosya okuma sınırı
    // 256 KiB'dır; nonce ve etiket dahil bu iki kayıt da sınırın altında kalır.
    for size in [MANAGER_MAX_RECORD_BYTES, MANAGER_MAX_RECORD_BYTES + 1] {
        let directory = tempfile::tempdir().unwrap();
        let mut record = vec![0x5a; size];
        record[..CEK.len()].copy_from_slice(CEK);
        record[64..64 + CEK_HEX.len()].copy_from_slice(CEK_HEX);
        let store = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
        store.save(&record).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), record);
        assert_no_plaintext(directory.path());
        drop(store);

        assert!(matches!(
            LicenseStore::open_with_key(directory.path(), &[0x42; 32]),
            Err(StoreError::Authentication)
        ));
        let reopened = LicenseStore::open_with_key(directory.path(), &KEY).unwrap();
        assert_eq!(reopened.load().unwrap().unwrap(), record);
        assert_no_plaintext(directory.path());
    }
}
