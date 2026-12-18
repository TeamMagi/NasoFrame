//! Yalnız sentetik verilerle şifreli yedekleme, geri yükleme ve toplu imha.

use std::{fs, path::Path, sync::Arc};

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use naso_contracts::{
    CAPTURE_SCHEMA_VERSION, CaptureValidation, GeometryResult, IssueCode, JobRequest, JobState,
    JobStatusResponse, Severity, ValidationIssue,
};
use naso_store::{
    DeviceKind, DevicePlatform, DeviceState, FileStore, JobStore, LinkDevice, LinkStore,
    RecoveryKey, StoreError, UserRecord, UserStore, destroy_with, restore_with,
};

const KEY: [u8; 32] = [83; 32];

fn synthetic_user() -> UserRecord {
    UserRecord {
        schema_version: 1,
        id: "11111111111111111111111111111111".into(),
        username: "sentetik".into(),
        display_name: "Sentetik Kullanıcı".into(),
        role: "admin".into(),
        password_hash: "sentetik-parola-ozeti".into(),
        totp_secret: None,
        totp_enabled: false,
        recovery_hashes: Vec::new(),
        last_totp_step: None,
        disabled: false,
        failed_attempts: 0,
        lock_until: 0,
        lock_level: 0,
        created_at: 1,
        updated_at: 1,
    }
}

fn synthetic_device() -> LinkDevice {
    LinkDevice {
        id: "22222222222222222222222222222222".into(),
        name: "sentetik".into(),
        platform: DevicePlatform::Android,
        kind: DeviceKind::Phone,
        token_hash: [7; 32],
        state: DeviceState::Active,
        created_at: 1,
        last_seen_at: 1,
    }
}

fn queued_status() -> JobStatusResponse {
    let mut status: JobStatusResponse = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_status/example.json"
    ))
    .unwrap();
    status.state = JobState::Queued;
    status.stage = None;
    status.stage_progress = None;
    status.error = None;
    status.result = None;
    status
}

fn assert_no_partial(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        assert!(
            !entry.file_name().to_string_lossy().ends_with(".partial"),
            "Yarım hazırlık dizini kalmamalı."
        );
    }
}

#[test]
fn jobs_glb_and_multichunk_files_round_trip_to_another_directory() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("kaynak");
    let destination = root.path().join("yedekler");
    fs::create_dir(&destination).unwrap();
    let files = FileStore::open_with_key(&source, &KEY).unwrap();
    let jobs = JobStore::open_with_key(&source, &KEY).unwrap();
    let request: JobRequest = serde_json::from_str(include_str!(
        "../../../docs/contracts/job_request/example.json"
    ))
    .unwrap();
    let status = queued_status();
    let id = status.job_id.clone();
    jobs.insert(&request, status).unwrap();
    let mut record = jobs.status(&id).unwrap().unwrap();
    let mut geometry: GeometryResult = serde_json::from_str(include_str!(
        "../../../docs/contracts/geometry_result/example.json"
    ))
    .unwrap();
    geometry.job_id = id.clone();
    record.status.state = JobState::Succeeded;
    record.status.result = Some(geometry);
    record.status.stage_progress = Some(1.0);
    record.validation = Some(CaptureValidation {
        schema_version: CAPTURE_SCHEMA_VERSION,
        photos: vec![],
        issues: vec![ValidationIssue {
            code: IssueCode::Blurry,
            severity: Severity::Warning,
            message: "Sentetik yedek bulgusu.".into(),
            view: None,
            file_id: None,
        }],
    });
    let glb = b"glTF-sentetik-yedek";
    jobs.save_status(&record, Some(glb)).unwrap();
    let payloads = [
        Vec::new(),
        b"sentetik-kucuk".to_vec(),
        vec![97; 3 * 65536 + 19],
    ];
    let ids: Vec<_> = payloads
        .iter()
        .map(|payload| files.put(payload.as_slice()).unwrap())
        .collect();
    let recovery = files.create_recovery_key().unwrap();
    assert!(files.has_recovery_key());
    let backup = files.backup(&destination).unwrap();
    assert!(backup.missing.is_empty());
    assert!(backup.file_count >= payloads.len() + 2);
    assert!(backup.total_bytes > 0);
    assert_no_partial(&destination);

    // Açık kaynak depolar, yedek sonrası da yazılabilir kalır.
    let later_id = files.put(b"yedek-sonrasi".as_slice()).unwrap();
    let mut later = queued_status();
    later.job_id = naso_contracts::JobId("sentetik-sonraki-is".into());
    jobs.insert(&request, later.clone()).unwrap();
    assert!(jobs.status(&later.job_id).unwrap().is_some());
    assert_eq!(files.read(&later_id).unwrap(), b"yedek-sonrasi");

    let target = root.path().join("baska-bilgisayar");
    let mut installed = false;
    let report = restore_with(&backup.directory, &target, &recovery, |directory, key| {
        assert_eq!(directory, target.canonicalize().unwrap());
        assert_eq!(key, &KEY);
        installed = true;
        Ok(())
    })
    .unwrap();
    assert!(installed);
    assert_eq!(report.file_count, backup.file_count);
    assert_eq!(report.total_bytes, backup.total_bytes);
    assert_eq!(report.missing, backup.missing);
    let restored_files = FileStore::open_with_key(&target, &KEY).unwrap();
    let restored_jobs = JobStore::open_with_key(&target, &KEY).unwrap();
    assert_eq!(
        restored_jobs.status(&id).unwrap().unwrap().validation,
        record.validation
    );
    assert_eq!(
        restored_jobs.status(&id).unwrap().unwrap().status,
        record.status
    );
    assert_eq!(
        restored_jobs.glb(&id).unwrap().as_deref(),
        Some(glb.as_slice())
    );
    for (id, payload) in ids.iter().zip(payloads) {
        assert_eq!(restored_files.read(id).unwrap(), payload);
    }
    assert!(matches!(
        restored_files.read(&later_id),
        Err(StoreError::NotFound)
    ));
    assert!(restored_jobs.status(&later.job_id).unwrap().is_none());
    assert!(restored_files.has_recovery_key());
    assert_no_partial(root.path());
}

#[test]
fn backup_and_writes_can_use_open_store_concurrently() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = Arc::new(FileStore::open_with_key(source.path(), &KEY).unwrap());
    files.create_recovery_key().unwrap();
    files.put(vec![13; 2 * 1024 * 1024].as_slice()).unwrap();
    let writer = Arc::clone(&files);
    let writing = std::thread::spawn(move || {
        (0..8)
            .map(|index| writer.put(vec![index; 65539].as_slice()).unwrap())
            .collect::<Vec<_>>()
    });
    let backup = files.backup(destination.path()).unwrap();
    for (index, id) in writing.join().unwrap().iter().enumerate() {
        assert_eq!(files.read(id).unwrap(), vec![index as u8; 65539]);
    }
    assert!(backup.missing.is_empty());
}

#[test]
fn recovery_text_is_grouped_tolerant_and_redacted_and_wrong_key_is_rejected() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    assert!(!files.has_recovery_key());
    let recovery = files.create_recovery_key().unwrap();
    let text = recovery.to_text();
    assert_eq!(text.len(), 79);
    assert!(text.split('-').all(|group| group.len() == 4));
    assert!(
        text.chars()
            .all(|ch| ch == '-' || ch.is_ascii_digit() || ('A'..='F').contains(&ch))
    );
    let tolerant = format!(" \n{}\t ", text.to_lowercase().replace('-', " - "));
    assert_eq!(*RecoveryKey::parse(&tolerant).unwrap().to_text(), *text);
    assert!(!format!("{recovery:?}").contains(text.as_str()));
    for invalid in [
        "",
        "ABCD",
        &"G".repeat(64),
        &"0".repeat(63),
        &"0".repeat(65),
    ] {
        assert!(matches!(
            RecoveryKey::parse(invalid),
            Err(StoreError::InvalidRecoveryKey)
        ));
    }
    let backup = files.backup(destination.path()).unwrap();
    let wrong = RecoveryKey::parse(&"01".repeat(32)).unwrap();
    let target = destination.path().join("hedef");
    assert!(matches!(
        restore_with(&backup.directory, &target, &wrong, |_, _| panic!(
            "Anahtar kurulmamalı."
        )),
        Err(StoreError::Authentication)
    ));
    assert!(!target.exists());
    assert_no_partial(destination.path());
}

#[test]
fn corrupt_blob_manifest_and_missing_blob_leave_no_target() {
    for mode in 0..3 {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
        let id = files.put(b"sentetik-butunluk".as_slice()).unwrap();
        let recovery = files.create_recovery_key().unwrap();
        let backup = files.backup(destination.path()).unwrap();
        let blob = backup.directory.join("blobs").join(&id);
        if mode == 2 {
            fs::remove_file(&blob).unwrap();
        } else {
            let path = if mode == 0 {
                blob
            } else {
                backup.directory.join("manifest.bin")
            };
            let mut bytes = fs::read(&path).unwrap();
            let index = bytes.len() - 1;
            bytes[index] ^= 1;
            fs::write(path, bytes).unwrap();
        }
        let target = destination.path().join("hedef");
        let result = restore_with(&backup.directory, &target, &recovery, |_, _| {
            panic!("Bozuk yedek için anahtar kurulmamalı.")
        });
        if mode == 1 {
            assert!(matches!(result, Err(StoreError::Authentication)));
        } else {
            assert!(matches!(result, Err(StoreError::InvalidBackup)));
        }
        assert!(!target.exists());
        assert_no_partial(destination.path());
    }
}

#[test]
fn occupied_target_is_preserved_and_install_failure_removes_new_target() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    files.put(b"sentetik".as_slice()).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(destination.path()).unwrap();
    let target = destination.path().join("hedef");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("koru.txt"), b"degistirme").unwrap();
    assert!(matches!(
        restore_with(&backup.directory, &target, &recovery, |_, _| panic!(
            "Kurulum yapılmamalı."
        )),
        Err(StoreError::TargetNotEmpty)
    ));
    assert_eq!(fs::read(target.join("koru.txt")).unwrap(), b"degistirme");
    fs::remove_file(target.join("koru.txt")).unwrap();
    assert!(matches!(
        restore_with(&backup.directory, &target, &recovery, |_, _| Err(
            StoreError::KeyStoreUnavailable
        )),
        Err(StoreError::KeyStoreUnavailable)
    ));
    assert!(!target.exists());
    assert_no_partial(destination.path());
}

#[test]
fn backup_requires_recovery_and_rejects_source_or_descendant() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    assert!(matches!(
        files.backup(destination.path()),
        Err(StoreError::NoRecoveryKey)
    ));
    assert_eq!(fs::read_dir(destination.path()).unwrap().count(), 0);
    files.create_recovery_key().unwrap();
    for path in [source.path().to_path_buf(), source.path().join("ic-yedek")] {
        fs::create_dir_all(&path).unwrap();
        assert!(matches!(
            files.backup(&path),
            Err(StoreError::InvalidDestination)
        ));
        assert_no_partial(&path);
    }
}

#[test]
fn live_missing_blob_is_reported_in_backup_and_restore() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    let id = files.put(b"sentetik-kayip".as_slice()).unwrap();
    let kept = files.put(b"sentetik-korunan".as_slice()).unwrap();
    fs::remove_file(source.path().join("blobs").join(&id)).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(destination.path()).unwrap();
    assert_eq!(backup.missing, vec![id.clone()]);
    let target = destination.path().join("hedef");
    let report = restore_with(&backup.directory, &target, &recovery, |_, key| {
        assert_eq!(key, &KEY);
        Ok(())
    })
    .unwrap();
    assert_eq!(report.missing, vec![id.clone()]);
    let restored = FileStore::open_with_key(&target, &KEY).unwrap();
    assert_eq!(restored.size(&id).unwrap(), 14);
    assert!(restored.read(&id).is_err());
    assert_eq!(restored.read(&kept).unwrap(), b"sentetik-korunan");
}

#[test]
fn destruction_locks_both_stores_and_key_failure_preserves_files() {
    let source = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    let jobs = JobStore::open_with_key(source.path(), &KEY).unwrap();
    let id = files.put(b"sentetik-imha".as_slice()).unwrap();
    let blob = source.path().join("blobs").join(&id);
    files.create_recovery_key().unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!(
            "Açık depoda anahtar silinmemeli."
        )),
        Err(StoreError::InUse)
    ));
    drop(files);
    assert!(matches!(
        destroy_with(source.path(), |_| panic!(
            "Açık iş deposunda anahtar silinmemeli."
        )),
        Err(StoreError::InUse)
    ));
    drop(jobs);
    let before = fs::read(&blob).unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| Err(StoreError::KeyStoreUnavailable)),
        Err(StoreError::KeyStoreUnavailable)
    ));
    assert_eq!(fs::read(&blob).unwrap(), before);
    assert!(source.path().join("jobs.sqlite3").exists());
    assert!(source.path().join("files.sqlite3").exists());
    assert!(source.path().join("recovery.bin").exists());

    fs::write(source.path().join("yabanci.txt"), b"koru").unwrap();
    fs::write(source.path().join("blobs/dokunma.txt"), b"koru").unwrap();
    fs::write(
        source
            .path()
            .join("blobs/11111111111111111111111111111111.partial"),
        b"yarim",
    )
    .unwrap();
    fs::write(source.path().join("recovery.bin.partial"), b"yarim").unwrap();
    fs::write(source.path().join("key.lock"), []).unwrap();
    let mut deleted = false;
    destroy_with(source.path(), |directory| {
        assert_eq!(directory, source.path().canonicalize().unwrap());
        assert!(blob.exists());
        deleted = true;
        Ok(())
    })
    .unwrap();
    assert!(deleted);
    assert!(source.path().is_dir());
    assert_eq!(
        fs::read(source.path().join("yabanci.txt")).unwrap(),
        b"koru"
    );
    assert_eq!(
        fs::read(source.path().join("blobs/dokunma.txt")).unwrap(),
        b"koru"
    );
    for name in [
        "jobs.sqlite3",
        "files.sqlite3",
        "recovery.bin",
        "recovery.bin.partial",
        "jobs.lock",
        "files.lock",
        "key.lock",
    ] {
        assert!(!source.path().join(name).exists());
    }
    assert_eq!(
        fs::read_dir(source.path().join("blobs")).unwrap().count(),
        1
    );
}

#[test]
fn destruction_removes_empty_blob_directory() {
    let source = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    files.put(b"sentetik".as_slice()).unwrap();
    drop(files);
    destroy_with(source.path(), |_| Ok(())).unwrap();
    assert!(source.path().is_dir());
    assert!(!source.path().join("blobs").exists());
}

#[test]
fn destruction_rejects_an_open_seat_and_removes_its_files_after_close() {
    let source = tempfile::tempdir().unwrap();
    let seat = naso_store::SeatStore::open_with_key(source.path(), &KEY).unwrap();
    seat.save(b"sentetik-koltuk-kaydi").unwrap();
    fs::write(source.path().join("seat.bin.partial"), b"sentetik-yarim").unwrap();
    fs::write(source.path().join("yabanci.txt"), b"koru").unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!(
            "Açık koltuk deposunda anahtar silinmemeli."
        )),
        Err(StoreError::InUse)
    ));
    assert_eq!(seat.load().unwrap().unwrap(), b"sentetik-koltuk-kaydi");
    assert!(source.path().join("seat.bin.partial").exists());
    drop(seat);
    assert!(matches!(
        destroy_with(source.path(), |_| Err(StoreError::KeyStoreUnavailable)),
        Err(StoreError::KeyStoreUnavailable)
    ));
    assert!(source.path().join("seat.bin").exists());
    assert!(source.path().join("seat.bin.partial").exists());
    destroy_with(source.path(), |_| Ok(())).unwrap();
    for name in ["seat.bin", "seat.bin.partial", "seat.lock"] {
        assert!(!source.path().join(name).exists());
    }
    assert_eq!(
        fs::read(source.path().join("yabanci.txt")).unwrap(),
        b"koru"
    );
}

#[test]
fn destruction_removes_user_and_link_stores_and_rejects_open_ones() {
    let source = tempfile::tempdir().unwrap();
    let users = UserStore::open_with_key(source.path(), &KEY).unwrap();
    users.insert(&synthetic_user()).unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!(
            "Açık kullanıcı deposunda anahtar silinmemeli."
        )),
        Err(StoreError::InUse)
    ));
    drop(users);
    let link = LinkStore::open_with_key(source.path(), &KEY).unwrap();
    link.insert_device(&synthetic_device()).unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!(
            "Açık bağlantı deposunda anahtar silinmemeli."
        )),
        Err(StoreError::InUse)
    ));
    drop(link);
    assert!(source.path().join("users.sqlite3").exists());
    assert!(source.path().join("link.sqlite3").exists());

    // Kesintiden kalmış yan dosyalar, anahtar kilidi ve yabancı dosyalar.
    for name in ["users.sqlite3-wal", "link.sqlite3-journal"] {
        fs::write(source.path().join(name), b"artik").unwrap();
    }
    fs::write(source.path().join("users-key/key.lock"), []).unwrap();
    fs::write(source.path().join("users-key/yabanci.txt"), b"koru").unwrap();
    fs::write(source.path().join("yabanci.txt"), b"koru").unwrap();
    let directory = source.path().canonicalize().unwrap();
    let mut deleted = Vec::new();
    destroy_with(source.path(), |path| {
        deleted.push(path.to_path_buf());
        Ok(())
    })
    .unwrap();
    assert_eq!(deleted, [directory.clone(), directory.join("users-key")]);
    for name in [
        "users.sqlite3",
        "users.sqlite3-wal",
        "users.sqlite3-shm",
        "users.lock",
        "users-key/key.lock",
        "link.sqlite3",
        "link.sqlite3-journal",
        "link.lock",
    ] {
        assert!(!source.path().join(name).exists(), "{name}");
    }
    for name in ["users-key/yabanci.txt", "yabanci.txt"] {
        assert_eq!(fs::read(source.path().join(name)).unwrap(), b"koru");
    }

    let users = UserStore::open_with_key(source.path(), &KEY).unwrap();
    assert_eq!(users.count().unwrap(), 0);
    let link = LinkStore::open_with_key(source.path(), &KEY).unwrap();
    assert!(link.devices().unwrap().is_empty());
}

#[test]
fn destruction_of_a_user_only_directory_removes_key_directory_after_keys() {
    let source = tempfile::tempdir().unwrap();
    let users = UserStore::open_with_key(source.path(), &KEY).unwrap();
    users.insert(&synthetic_user()).unwrap();
    drop(users);
    // Kullanıcı anahtarı silinemezse hiçbir dosyaya dokunulmaz.
    let mut calls = 0;
    assert!(matches!(
        destroy_with(source.path(), |_| {
            calls += 1;
            if calls == 2 {
                Err(StoreError::KeyStoreUnavailable)
            } else {
                Ok(())
            }
        }),
        Err(StoreError::KeyStoreUnavailable)
    ));
    assert_eq!(calls, 2);
    let users = UserStore::open_with_key(source.path(), &KEY).unwrap();
    assert_eq!(users.count().unwrap(), 1);
    drop(users);
    destroy_with(source.path(), |_| Ok(())).unwrap();
    assert!(source.path().is_dir());
    assert_eq!(fs::read_dir(source.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn destruction_rejects_a_linked_user_key_directory() {
    let source = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    fs::write(foreign.path().join("key.lock"), b"koru").unwrap();
    std::os::unix::fs::symlink(foreign.path(), source.path().join("users-key")).unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!("Anahtar silinmemeli.")),
        Err(StoreError::InvalidBackup)
    ));
    assert_eq!(fs::read(foreign.path().join("key.lock")).unwrap(), b"koru");
}

fn edit_authenticated_manifest(directory: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = directory.join("manifest.bin");
    let bytes = fs::read(&path).unwrap();
    let sealed = bytes.strip_prefix(b"NASOMAN1").unwrap();
    let (ciphertext, old_nonce) = sealed.split_last_chunk::<24>().unwrap();
    let cipher = XChaCha20Poly1305::new((&KEY).into());
    let aad = b"nasoframe/backup/v1/manifest";
    let plaintext = cipher
        .decrypt(
            old_nonce.into(),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .unwrap();
    let mut manifest = serde_json::from_slice(&plaintext).unwrap();
    edit(&mut manifest);
    let plaintext = serde_json::to_vec(&manifest).unwrap();
    let mut nonce = [0; 24];
    getrandom::fill(&mut nonce).unwrap();
    let ciphertext = cipher
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: &plaintext,
                aad,
            },
        )
        .unwrap();
    let mut bytes = b"NASOMAN1".to_vec();
    bytes.extend(ciphertext);
    bytes.extend(nonce);
    fs::write(path, bytes).unwrap();
}

#[test]
fn clinic_wal_snapshot_round_trips_and_v1_rejects_clinic() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    let clinic = rusqlite::Connection::open(source.path().join("clinic.sqlite3")).unwrap();
    clinic.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE records (value TEXT NOT NULL); INSERT INTO records VALUES ('sentetik');").unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(destination.path()).unwrap();
    let target = destination.path().join("hedef");
    restore_with(&backup.directory, &target, &recovery, |_, _| Ok(())).unwrap();
    let restored = rusqlite::Connection::open(target.join("clinic.sqlite3")).unwrap();
    let value: String = restored
        .query_row("SELECT value FROM records", [], |row| row.get(0))
        .unwrap();
    assert_eq!(value, "sentetik");

    edit_authenticated_manifest(&backup.directory, |manifest| manifest["format"] = 1.into());
    let invalid_target = destination.path().join("eski-gecersiz");
    assert!(matches!(
        restore_with(
            &backup.directory,
            &invalid_target,
            &recovery,
            |_, _| panic!("Anahtar kurulmamalı")
        ),
        Err(StoreError::InvalidBackup)
    ));
    assert!(!invalid_target.exists());
}

#[test]
fn legacy_format_one_backup_restores() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(destination.path()).unwrap();
    edit_authenticated_manifest(&backup.directory, |manifest| manifest["format"] = 1.into());
    let target = destination.path().join("hedef");
    restore_with(&backup.directory, &target, &recovery, |_, _| Ok(())).unwrap();
    assert!(target.join("files.sqlite3").exists());
    assert!(!target.join("clinic.sqlite3").exists());
}

#[test]
fn destruction_waits_for_clinic_lock_and_removes_all_clinic_files() {
    let source = tempfile::tempdir().unwrap();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        fs::write(
            source.path().join(format!("clinic.sqlite3{suffix}")),
            b"sentetik",
        )
        .unwrap();
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(source.path().join("clinic.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        destroy_with(source.path(), |_| panic!("Anahtar silinmemeli")),
        Err(StoreError::InUse)
    ));
    for suffix in ["", "-wal", "-shm", "-journal"] {
        assert!(
            source
                .path()
                .join(format!("clinic.sqlite3{suffix}"))
                .exists()
        );
    }
    drop(lock);
    destroy_with(source.path(), |_| Ok(())).unwrap();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        assert!(
            !source
                .path()
                .join(format!("clinic.sqlite3{suffix}"))
                .exists()
        );
    }
    assert!(!source.path().join("clinic.lock").exists());
}

#[test]
fn authenticated_invalid_format_duplicates_missing_database_and_paths_are_rejected() {
    let invalid_paths = [
        "../koru.txt",
        "blobs/../../koru.txt",
        "blobs\\00000000000000000000000000000000",
        "blobs/ABCDEF0123456789ABCDEF0123456789",
        "/koru.txt",
        "recovery.bin",
        "manifest.bin",
        "jobs.sqlite3-wal",
    ];
    for mode in 0..3 + invalid_paths.len() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
        files.put(b"sentetik-manifest".as_slice()).unwrap();
        let recovery = files.create_recovery_key().unwrap();
        let backup = files.backup(destination.path()).unwrap();
        edit_authenticated_manifest(&backup.directory, |manifest| match mode {
            0 => manifest["format"] = serde_json::json!(3),
            1 => {
                let entries = manifest["files"].as_array_mut().unwrap();
                entries.push(entries[0].clone());
            }
            2 => manifest["files"]
                .as_array_mut()
                .unwrap()
                .retain(|entry| entry["path"] != "files.sqlite3"),
            index => manifest["files"][0]["path"] = invalid_paths[index - 3].into(),
        });
        let sentinel = destination.path().join("koru.txt");
        fs::write(&sentinel, b"sentetik-korunan").unwrap();
        let target = destination.path().join("hedef");
        assert!(matches!(
            restore_with(&backup.directory, &target, &recovery, |_, _| panic!(
                "Geçersiz manifest için kurulum yapılmamalı."
            )),
            Err(StoreError::InvalidBackup)
        ));
        assert!(!target.exists());
        assert_eq!(fs::read(sentinel).unwrap(), b"sentetik-korunan");
        assert_no_partial(destination.path());
    }
}

#[test]
fn recovery_rotation_uses_new_key_and_preserves_old_backup_recovery() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let files = FileStore::open_with_key(source.path(), &KEY).unwrap();
    let id = files.put(b"sentetik-anahtar-yenileme".as_slice()).unwrap();
    let old_key = files.create_recovery_key().unwrap();
    let old_backup = files.backup(destination.path()).unwrap();
    let new_key = files.create_recovery_key().unwrap();
    assert_ne!(*old_key.to_text(), *new_key.to_text());
    let new_backup = files.backup(destination.path()).unwrap();
    let failed_target = destination.path().join("yanlis-anahtar");
    assert!(matches!(
        restore_with(
            &new_backup.directory,
            &failed_target,
            &old_key,
            |_, _| panic!("Eski anahtar yeni yedeği açmamalı.")
        ),
        Err(StoreError::Authentication)
    ));
    assert!(!failed_target.exists());
    for (backup, key, name) in [
        (&old_backup, &old_key, "eski-yedek"),
        (&new_backup, &new_key, "yeni-yedek"),
    ] {
        let target = destination.path().join(name);
        restore_with(&backup.directory, &target, key, |_, master| {
            assert_eq!(master, &KEY);
            Ok(())
        })
        .unwrap();
        let restored = FileStore::open_with_key(&target, &KEY).unwrap();
        assert_eq!(restored.read(&id).unwrap(), b"sentetik-anahtar-yenileme");
    }
    assert_no_partial(destination.path());
}
