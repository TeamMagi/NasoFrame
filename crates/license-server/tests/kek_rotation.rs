//! KEK doğrulama ve atomik döndürme testleri; yalnız sentetik model verileri kullanılır.

use std::{
    path::Path,
    process::{Command, Output},
};

use naso_contracts::PackageIdentity;
use naso_license_server::{Database, Error, ModelVault, key_file};
use rusqlite::{Connection, params};
use zeroize::Zeroizing;

const NOW: i64 = 4_000_000_000;

fn identity(index: u8) -> PackageIdentity {
    PackageIdentity {
        name: format!("synthetic-{index}"),
        version: "1.0".into(),
        key_id: format!("{index:02x}").repeat(16),
        cipher_sha256: Some(format!("{:02x}", index + 16).repeat(32)),
    }
}

struct StoredKey {
    identity: PackageIdentity,
    wrapped: Vec<u8>,
    created_at: i64,
}

fn stored_keys(path: &Path) -> Vec<StoredKey> {
    let connection = Connection::open(path).unwrap();
    let mut query = connection
        .prepare(
            "SELECT name, version, key_id, cipher_sha256, wrapped, created_at
             FROM model_keys ORDER BY name, version",
        )
        .unwrap();
    let rows = query
        .query_map([], |row| {
            Ok(StoredKey {
                identity: PackageIdentity {
                    name: row.get(0)?,
                    version: row.get(1)?,
                    key_id: row.get(2)?,
                    cipher_sha256: Some(row.get(3)?),
                },
                wrapped: row.get(4)?,
                created_at: row.get(5)?,
            })
        })
        .unwrap();
    rows.collect::<Result<Vec<_>, _>>().unwrap()
}

fn seed(db: &Database, vault: &ModelVault, count: u8) {
    for index in 1..=count {
        db.register_model(vault, &identity(index), &Zeroizing::new([index; 32]), NOW)
            .unwrap();
    }
}

fn assert_unchanged(before: &[StoredKey], after: &[StoredKey]) {
    assert_eq!(before.len(), after.len());
    for (before, after) in before.iter().zip(after) {
        assert_eq!(before.identity, after.identity);
        assert_eq!(before.wrapped, after.wrapped);
        assert_eq!(before.created_at, after.created_at);
    }
}

#[test]
fn rewrap_moves_all_keys_and_preserves_ceks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.sqlite");
    let db = Database::open(&path).unwrap();
    let old = ModelVault::new(Zeroizing::new([19; 32]));
    let new = ModelVault::new(Zeroizing::new([29; 32]));
    seed(&db, &old, 3);
    let before = stored_keys(&path);
    assert_eq!(db.verify_model_vault(&old).unwrap(), 3);
    assert_unchanged(&before, &stored_keys(&path));

    assert_eq!(db.rewrap_model_vault(&old, &new).unwrap(), 3);
    assert_eq!(db.verify_model_vault(&new).unwrap(), 3);
    assert!(matches!(db.verify_model_vault(&old), Err(Error::Crypto)));

    let after = stored_keys(&path);
    assert_eq!(after.len(), 3);
    for ((before, after), index) in before.iter().zip(&after).zip(1u8..=3) {
        assert_eq!(before.identity, after.identity);
        assert_eq!(before.created_at, NOW);
        assert_eq!(after.created_at, NOW);
        assert_ne!(before.wrapped, after.wrapped);
        let cek = new.unwrap(&after.identity, &after.wrapped).unwrap();
        assert!(cek.as_slice() == [index; 32]);
    }
}

#[test]
fn rewrap_with_wrong_old_kek_changes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.sqlite");
    let db = Database::open(&path).unwrap();
    let old = ModelVault::new(Zeroizing::new([19; 32]));
    let wrong = ModelVault::new(Zeroizing::new([39; 32]));
    let new = ModelVault::new(Zeroizing::new([29; 32]));
    seed(&db, &old, 3);
    let before = stored_keys(&path);

    assert!(matches!(
        db.rewrap_model_vault(&wrong, &new),
        Err(Error::Crypto)
    ));

    assert_unchanged(&before, &stored_keys(&path));
    assert_eq!(db.verify_model_vault(&old).unwrap(), 3);
}

#[test]
fn rewrap_is_atomic_when_one_row_fails() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.sqlite");
    let db = Database::open(&path).unwrap();
    let old = ModelVault::new(Zeroizing::new([19; 32]));
    let new = ModelVault::new(Zeroizing::new([29; 32]));
    seed(&db, &old, 2);
    // Bozuk kayıt sıralamada sondadır: ilk iki UPDATE de geri alınmalıdır.
    let broken = identity(3);
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO model_keys(name, version, key_id, cipher_sha256, wrapped, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                broken.name,
                broken.version,
                broken.key_id,
                broken.cipher_sha256,
                vec![0u8; 72],
                NOW,
            ],
        )
        .unwrap();
    let before = stored_keys(&path);
    assert_eq!(before.len(), 3);
    assert!(matches!(db.verify_model_vault(&old), Err(Error::Crypto)));

    assert!(matches!(
        db.rewrap_model_vault(&old, &new),
        Err(Error::Crypto)
    ));

    assert_unchanged(&before, &stored_keys(&path));
    for row in stored_keys(&path).iter().take(2) {
        assert!(old.unwrap(&row.identity, &row.wrapped).is_ok());
    }
}

#[test]
fn empty_vault_returns_zero() {
    let db = Database::in_memory().unwrap();
    let old = ModelVault::new(Zeroizing::new([19; 32]));
    let new = ModelVault::new(Zeroizing::new([29; 32]));

    assert_eq!(db.verify_model_vault(&old).unwrap(), 0);
    assert_eq!(db.rewrap_model_vault(&old, &new).unwrap(), 0);
    assert_eq!(db.verify_model_vault(&new).unwrap(), 0);
}

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_naso-license-server"))
}

fn generate_kek(path: &Path) {
    let output = command()
        .args(["keygen-kek", "--kek-file"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
}

fn verify(path: &Path, kek: &Path) -> Output {
    command()
        .args(["verify-kek", "--db"])
        .arg(path)
        .arg("--kek-file")
        .arg(kek)
        .output()
        .unwrap()
}

fn rewrap(path: &Path, old: &Path, new: &Path) -> Output {
    command()
        .args(["rewrap-kek", "--db"])
        .arg(path)
        .arg("--old-kek-file")
        .arg(old)
        .arg("--new-kek-file")
        .arg(new)
        .output()
        .unwrap()
}

fn successful_stdout(output: Output) -> String {
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

fn assert_safe_failure(output: &Output, secrets: &[Zeroizing<Vec<u8>>]) {
    assert!(!output.status.success());
    let mut combined = output.stdout.clone();
    combined.extend_from_slice(&output.stderr);
    for secret in secrets {
        assert!(!secret.is_empty());
        let leaked = combined
            .windows(secret.len())
            .any(|bytes| bytes == secret.as_slice());
        assert!(!leaked);
    }
}

#[test]
fn cli_rewrap_then_verify_round_trip() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.sqlite");
    let old_path = directory.path().join("old.hex");
    let new_path = directory.path().join("new.hex");
    generate_kek(&old_path);
    generate_kek(&new_path);
    let old = ModelVault::new(key_file::read_kek(&old_path).unwrap());
    let db = Database::open(&path).unwrap();
    seed(&db, &old, 2);
    drop(db);

    assert_eq!(
        successful_stdout(verify(&path, &old_path)),
        "2 model anahtarı bu KEK ile açılabiliyor.\n"
    );
    assert!(!verify(&path, &new_path).status.success());
    assert_eq!(
        successful_stdout(rewrap(&path, &old_path, &new_path)),
        "2 model anahtarı yeni KEK ile yeniden sarıldı. \
         Sunucuyu yeni KEK dosyasıyla yeniden başlatın.\n"
    );
    assert_eq!(
        successful_stdout(verify(&path, &new_path)),
        "2 model anahtarı bu KEK ile açılabiliyor.\n"
    );
    assert!(!verify(&path, &old_path).status.success());
}

#[test]
fn cli_rejects_identical_kek_and_missing_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.sqlite");
    let missing = directory.path().join("missing.sqlite");
    let old_path = directory.path().join("old.hex");
    let new_path = directory.path().join("new.hex");
    let copy_path = directory.path().join("copy.hex");
    generate_kek(&old_path);
    generate_kek(&new_path);
    std::fs::copy(&old_path, &copy_path).unwrap();
    // Kopya dosyanın Unix izin denetimini de geçtiğini doğrula.
    let permissions = std::fs::metadata(&old_path).unwrap().permissions();
    std::fs::set_permissions(&copy_path, permissions).unwrap();
    let old_key = key_file::read_kek(&old_path).unwrap();
    assert!(key_file::read_kek(&copy_path).unwrap().as_slice() == old_key.as_slice());
    let old = ModelVault::new(old_key);
    let db = Database::open(&path).unwrap();
    seed(&db, &old, 2);
    drop(db);
    let before = stored_keys(&path);
    let secrets = [
        Zeroizing::new(std::fs::read(&old_path).unwrap()),
        Zeroizing::new(std::fs::read(&new_path).unwrap()),
    ];

    for same in [&old_path, &copy_path] {
        let output = rewrap(&path, &old_path, same);
        assert_safe_failure(&output, &secrets);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("Eski ve yeni KEK aynı olamaz."));
        assert_unchanged(&before, &stored_keys(&path));
    }

    for output in [
        verify(&missing, &old_path),
        rewrap(&missing, &old_path, &new_path),
    ] {
        assert_safe_failure(&output, &secrets);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("Veritabanı dosyası bulunamadı."));
        assert!(!missing.exists());
    }
}
