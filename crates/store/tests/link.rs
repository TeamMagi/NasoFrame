//! Telefon deposu için yalnız sentetik kayıtlarla kalıcılık ve bütünlük testleri.

use naso_contracts::{MediaKind, ViewLabel};
use naso_store::{
    DeviceKind, DevicePlatform, DeviceState, FileStore, JobStore, LinkDevice, LinkServerIdentity,
    LinkStore, LinkUpload, StoreError, UploadState, restore_with,
};
use rusqlite::{Connection, params};

const KEY: [u8; 32] = [61; 32];
const DEVICE: &str = "11111111111111111111111111111111";
const OTHER: &str = "22222222222222222222222222222222";
const UPLOAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn identity() -> LinkServerIdentity {
    LinkServerIdentity {
        server_id: "ffffffffffffffffffffffffffffffff".into(),
        cert_der: b"sentetik-sertifika-isareti".to_vec(),
        key_der: b"sentetik-ozel-anahtar-isareti".to_vec(),
    }
}

fn device(id: &str) -> LinkDevice {
    LinkDevice {
        id: id.into(),
        name: "Sentetik telefon adı".into(),
        platform: DevicePlatform::Ios,
        kind: DeviceKind::Phone,
        token_hash: [91; 32],
        state: DeviceState::Pending,
        created_at: 100,
        last_seen_at: 101,
    }
}

#[test]
fn legacy_device_without_kind_defaults_to_phone() {
    let json = r#"{
        "id": "11111111111111111111111111111111",
        "name": "Sentetik eski telefon",
        "platform": "ios",
        "token_hash": [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
                       0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],
        "state": "active",
        "created_at": 100,
        "last_seen_at": 101
    }"#;
    let device: LinkDevice = serde_json::from_str(json).unwrap();
    assert_eq!(device.kind, DeviceKind::Phone);
}

#[test]
fn seat_kind_persists_when_store_is_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    let mut seat = device(DEVICE);
    seat.kind = DeviceKind::Seat;
    seat.platform = DevicePlatform::Windows;
    store.insert_device(&seat).unwrap();
    drop(store);

    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    let restored = store.device(DEVICE).unwrap().unwrap();
    assert_eq!(restored.kind, DeviceKind::Seat);
    assert_eq!(restored, seat);
}

fn upload(id: &str) -> LinkUpload {
    LinkUpload {
        id: id.into(),
        device_id: DEVICE.into(),
        capture_id: "sentetik-cekim-isareti".into(),
        kind: MediaKind::Photo,
        view: Some(ViewLabel::Front),
        size: 123,
        sha256: [92; 32],
        offset: 50,
        chunk_file_ids: vec!["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()],
        pending_file_ids: Vec::new(),
        state: UploadState::Active,
        file_id: None,
        created_at: 100,
        updated_at: 102,
    }
}

#[test]
fn records_persist_and_payloads_are_not_plaintext() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("yeni/telefon");
    let store = LinkStore::open_with_key(&dir, &KEY).unwrap();
    let server = identity();
    let device = device(DEVICE);
    let mut upload = upload(UPLOAD);
    upload.kind = MediaKind::Video;
    upload.view = None;
    store.set_server_identity(&server).unwrap();
    store.insert_device(&device).unwrap();
    store.insert_upload(&upload).unwrap();
    drop(store);

    let store = LinkStore::open_with_key(&dir, &KEY).unwrap();
    assert_eq!(store.server_identity().unwrap(), Some(server.clone()));
    assert_eq!(store.device(DEVICE).unwrap(), Some(device.clone()));
    assert_eq!(store.upload(UPLOAD).unwrap(), Some(upload.clone()));
    assert_eq!(store.devices().unwrap(), vec![device.clone()]);
    assert_eq!(store.uploads().unwrap(), vec![upload.clone()]);
    drop(store);

    let bytes = std::fs::read(dir.join("link.sqlite3")).unwrap();
    for marker in [
        server.server_id.as_bytes(),
        server.cert_der.as_slice(),
        server.key_der.as_slice(),
        device.name.as_bytes(),
        device.token_hash.as_slice(),
        upload.capture_id.as_bytes(),
        upload.sha256.as_slice(),
        upload.chunk_file_ids[0].as_bytes(),
    ] {
        assert!(!bytes.windows(marker.len()).any(|window| window == marker));
    }
    let debug = format!("{server:?}");
    assert!(debug.contains("[gizli]"));
    assert!(!debug.contains(&format!("{:?}", server.key_der)));
    assert!(matches!(
        LinkStore::open_with_key(&dir, &[62; 32]),
        Err(StoreError::Authentication)
    ));
    // Yanlış anahtarlı açılış hiçbir kaydı değiştirmemeli.
    let store = LinkStore::open_with_key(&dir, &KEY).unwrap();
    assert_eq!(store.server_identity().unwrap(), Some(server));
    assert_eq!(store.upload(UPLOAD).unwrap(), Some(upload));
}

#[test]
fn devices_support_queries_updates_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.device(DEVICE).unwrap().is_none());
    assert!(
        store
            .find_device_by_token_hash(&[91; 32])
            .unwrap()
            .is_none()
    );
    let mut first = device(DEVICE);
    let mut second = device(OTHER);
    second.token_hash = [93; 32];
    second.platform = DevicePlatform::Android;
    store.insert_device(&second).unwrap();
    store.insert_device(&first).unwrap();
    assert!(store.insert_device(&first).is_err());
    assert_eq!(
        store.devices().unwrap(),
        vec![first.clone(), second.clone()]
    );
    assert_eq!(
        store.find_device_by_token_hash(&first.token_hash).unwrap(),
        Some(first.clone())
    );
    first.name = "ğ".repeat(64);
    first.state = DeviceState::Active;
    first.token_hash = [94; 32];
    first.last_seen_at = 200;
    store.update_device(&first).unwrap();
    assert_eq!(store.device(DEVICE).unwrap(), Some(first.clone()));
    assert!(
        store
            .find_device_by_token_hash(&[91; 32])
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.find_device_by_token_hash(&[94; 32]).unwrap(),
        Some(first)
    );
    assert!(store.delete_device(DEVICE).unwrap());
    assert!(!store.delete_device(DEVICE).unwrap());
    assert_eq!(store.devices().unwrap(), vec![second]);
    assert!(matches!(
        store.update_device(&device(DEVICE)),
        Err(StoreError::NotFound)
    ));
    drop(store);
    assert!(
        LinkStore::open_with_key(dir.path(), &KEY)
            .unwrap()
            .device(DEVICE)
            .unwrap()
            .is_none()
    );
}

#[test]
fn uploads_support_resume_queries_updates_and_reserved_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.uploads().unwrap().is_empty());
    assert!(store.upload(UPLOAD).unwrap().is_none());
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    let mut first = upload(UPLOAD);
    let mut second = upload(OTHER);
    second.device_id = OTHER.into();
    second.state = UploadState::Complete;
    second.size = 456;
    second.offset = 456;
    second.file_id = Some("cccccccccccccccccccccccccccccccc".into());
    let mut failed = upload(DEVICE);
    failed.state = UploadState::Failed;
    failed.size = u64::MAX;
    store.insert_upload(&first).unwrap();
    store.insert_upload(&second).unwrap();
    store.insert_upload(&failed).unwrap();
    assert!(store.insert_upload(&first).is_err());
    assert_eq!(store.reserved_bytes().unwrap(), 579);
    assert_eq!(
        store.device_uploads(DEVICE).unwrap(),
        vec![failed.clone(), first.clone()]
    );
    assert_eq!(store.device_uploads(OTHER).unwrap(), vec![second]);
    assert_eq!(
        store
            .find_upload(DEVICE, &failed.capture_id, &failed.sha256, failed.size)
            .unwrap(),
        Some(failed.clone())
    );
    // Başarısız kayıt da aynı anahtarla bulunabilir; çağıran durumunu değerlendirir.
    failed.capture_id = "baska-cekim".into();
    store.update_upload(&failed).unwrap();
    assert_eq!(
        store
            .find_upload(DEVICE, &first.capture_id, &first.sha256, first.size)
            .unwrap(),
        Some(first.clone())
    );
    for (id, capture, hash, size) in [
        (OTHER, first.capture_id.as_str(), first.sha256, first.size),
        (DEVICE, "yok", first.sha256, first.size),
        (DEVICE, first.capture_id.as_str(), [0; 32], first.size),
        (
            DEVICE,
            first.capture_id.as_str(),
            first.sha256,
            first.size + 1,
        ),
    ] {
        assert!(
            store
                .find_upload(id, capture, &hash, size)
                .unwrap()
                .is_none()
        );
    }
    first.offset = first.size;
    first.chunk_file_ids.clear();
    first.file_id = Some("dddddddddddddddddddddddddddddddd".into());
    first.state = UploadState::Complete;
    first.updated_at = 300;
    store.update_upload(&first).unwrap();
    assert_eq!(store.upload(UPLOAD).unwrap(), Some(first.clone()));
    assert_eq!(store.reserved_bytes().unwrap(), 579);
    first.state = UploadState::Failed;
    store.update_upload(&first).unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), 456);
    assert!(store.delete_upload(UPLOAD).unwrap());
    assert!(!store.delete_upload(UPLOAD).unwrap());
    assert!(matches!(
        store.update_upload(&first),
        Err(StoreError::NotFound)
    ));
    assert!(store.upload(UPLOAD).unwrap().is_none());
}

#[test]
fn reserved_byte_sum_rejects_overflow_without_sqlite_integer_limits() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    let mut first = upload(UPLOAD);
    first.size = u64::MAX;
    store.insert_upload(&first).unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), u64::MAX);
    store.insert_upload(&upload(OTHER)).unwrap();
    assert!(matches!(
        store.reserved_bytes(),
        Err(StoreError::InvalidRecord)
    ));
}

#[test]
fn validation_rejects_invalid_fields_before_insert_or_update() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    let mut invalid_devices = Vec::new();
    for id in [
        "",
        "../dizin",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        "111111111111111111111111111111111",
    ] {
        let mut record = device(DEVICE);
        record.id = id.into();
        invalid_devices.push(record);
        assert!(matches!(store.device(id), Err(StoreError::InvalidRecord)));
        assert!(matches!(
            store.delete_device(id),
            Err(StoreError::InvalidRecord)
        ));
    }
    for name in [
        String::new(),
        "a".repeat(65),
        "ğ".repeat(65),
        "satır\nsonu".into(),
    ] {
        let mut record = device(DEVICE);
        record.name = name;
        invalid_devices.push(record);
    }
    store.insert_device(&device(DEVICE)).unwrap();
    for record in invalid_devices {
        assert!(matches!(
            store.insert_device(&record),
            Err(StoreError::InvalidRecord)
        ));
        assert!(matches!(
            store.update_device(&record),
            Err(StoreError::InvalidRecord)
        ));
    }
    let mut invalid_uploads = Vec::new();
    let mut record = upload(UPLOAD);
    record.offset = record.size + 1;
    invalid_uploads.push(record);
    let mut record = upload(UPLOAD);
    record.id = "kisa".into();
    invalid_uploads.push(record);
    let mut record = upload(UPLOAD);
    record.device_id = "kisa".into();
    invalid_uploads.push(record);
    let mut record = upload(UPLOAD);
    record.file_id = Some("../dosya".into());
    invalid_uploads.push(record);
    let mut record = upload(UPLOAD);
    record.chunk_file_ids.push("kisa".into());
    invalid_uploads.push(record);
    for capture in [String::new(), "a".repeat(65), "cek\0im".into()] {
        let mut record = upload(UPLOAD);
        record.capture_id = capture;
        invalid_uploads.push(record);
    }
    store.insert_upload(&upload(UPLOAD)).unwrap();
    for record in invalid_uploads {
        assert!(matches!(
            store.insert_upload(&record),
            Err(StoreError::InvalidRecord)
        ));
        assert!(matches!(
            store.update_upload(&record),
            Err(StoreError::InvalidRecord)
        ));
    }
    assert_eq!(store.device(DEVICE).unwrap(), Some(device(DEVICE)));
    assert_eq!(store.upload(UPLOAD).unwrap(), Some(upload(UPLOAD)));
    let mut valid = upload(OTHER);
    valid.capture_id = "ğ".repeat(64);
    store.insert_upload(&valid).unwrap();
    for server in [
        LinkServerIdentity {
            server_id: "x".into(),
            ..identity()
        },
        LinkServerIdentity {
            cert_der: vec![],
            ..identity()
        },
        LinkServerIdentity {
            key_der: vec![],
            ..identity()
        },
    ] {
        assert!(matches!(
            store.set_server_identity(&server),
            Err(StoreError::InvalidRecord)
        ));
    }
    assert!(store.server_identity().unwrap().is_none());
}

#[test]
fn ciphertext_cannot_move_between_rows_or_record_types() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    store.insert_device(&device(DEVICE)).unwrap();
    store.insert_device(&device(OTHER)).unwrap();
    store.insert_upload(&upload(DEVICE)).unwrap();
    store.insert_upload(&upload(OTHER)).unwrap();
    store.set_server_identity(&identity()).unwrap();
    drop(store);
    let conn = Connection::open(dir.path().join("link.sqlite3")).unwrap();
    conn.execute(
        "UPDATE devices SET payload = (SELECT payload FROM devices WHERE id = ?1) WHERE id = ?2",
        params![DEVICE, OTHER],
    )
    .unwrap();
    conn.execute(
        "UPDATE uploads SET payload = (SELECT payload FROM uploads WHERE id = ?1) WHERE id = ?2",
        params![DEVICE, OTHER],
    )
    .unwrap();
    // Aynı kimlikte farklı türler de birbirinin yerine geçemez.
    conn.execute(
        "UPDATE uploads SET payload = (SELECT payload FROM devices WHERE id = ?1) WHERE id = ?1",
        [DEVICE],
    )
    .unwrap();
    conn.execute(
        "UPDATE server_identity SET payload = (SELECT payload FROM devices WHERE id = ?1)",
        [DEVICE],
    )
    .unwrap();
    drop(conn);
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.device(DEVICE).unwrap().is_some());
    assert!(matches!(
        store.device(OTHER),
        Err(StoreError::Authentication)
    ));
    assert!(matches!(store.devices(), Err(StoreError::Authentication)));
    assert!(matches!(
        store.upload(DEVICE),
        Err(StoreError::Authentication)
    ));
    assert!(matches!(
        store.upload(OTHER),
        Err(StoreError::Authentication)
    ));
    assert!(matches!(
        store.reserved_bytes(),
        Err(StoreError::Authentication)
    ));
    assert!(matches!(
        store.server_identity(),
        Err(StoreError::Authentication)
    ));
}

#[test]
fn opening_is_exclusive_but_other_stores_can_coexist() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    let _jobs = JobStore::open_with_key(dir.path(), &KEY).unwrap();
    let _files = FileStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(matches!(
        LinkStore::open_with_key(dir.path(), &KEY),
        Err(StoreError::InUse)
    ));
    drop(store);
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.devices().unwrap().is_empty());
}

#[test]
fn legacy_directory_and_empty_database_get_independent_schema() {
    let dir = tempfile::tempdir().unwrap();
    let _jobs = JobStore::open_with_key(dir.path(), &KEY).unwrap();
    let _files = FileStore::open_with_key(dir.path(), &KEY).unwrap();
    std::fs::write(dir.path().join("yabanci.txt"), b"sentetik").unwrap();
    std::fs::write(dir.path().join("link.sqlite3"), []).unwrap();
    let store = LinkStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.server_identity().unwrap().is_none());
    assert!(store.devices().unwrap().is_empty());
    assert!(store.uploads().unwrap().is_empty());
    let mut first = identity();
    store.set_server_identity(&first).unwrap();
    first.server_id = OTHER.into();
    first.key_der = b"baska-sentetik-anahtar".to_vec();
    store.set_server_identity(&first).unwrap();
    assert_eq!(store.server_identity().unwrap(), Some(first));
    drop(store);
    let conn = Connection::open(dir.path().join("link.sqlite3")).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 1);
    let count: u32 = conn
        .query_row("SELECT count(*) FROM server_identity", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        std::fs::read(dir.path().join("yabanci.txt")).unwrap(),
        b"sentetik"
    );
}

#[test]
fn unknown_schemas_and_unversioned_nonempty_databases_are_rejected() {
    for version in [0_u32, 2] {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("link.sqlite3")).unwrap();
        conn.execute_batch("CREATE TABLE legacy (id INTEGER);")
            .unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        drop(conn);
        let result = LinkStore::open_with_key(dir.path(), &KEY);
        if version == 0 {
            assert!(matches!(result, Err(StoreError::InvalidRecord)));
        } else {
            assert!(matches!(result, Err(StoreError::SchemaVersion(2))));
        }
        let conn = Connection::open(dir.path().join("link.sqlite3")).unwrap();
        assert!(conn.prepare("SELECT id FROM legacy").is_ok());
    }
}

#[test]
fn backup_and_restore_do_not_resurrect_link_records() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("kaynak");
    let backups = root.path().join("yedekler");
    std::fs::create_dir(&backups).unwrap();
    let files = FileStore::open_with_key(&source, &KEY).unwrap();
    let _jobs = JobStore::open_with_key(&source, &KEY).unwrap();
    let link = LinkStore::open_with_key(&source, &KEY).unwrap();
    link.set_server_identity(&identity()).unwrap();
    link.insert_device(&device(DEVICE)).unwrap();
    link.insert_upload(&upload(UPLOAD)).unwrap();
    let recovery = files.create_recovery_key().unwrap();
    let backup = files.backup(&backups).unwrap();
    for entry in std::fs::read_dir(&backup.directory).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("link")
        );
    }
    // Yedekten sonra iptal edilmiş cihaz geri yüklemede yeniden etkinleşmemeli.
    link.delete_device(DEVICE).unwrap();
    let target = root.path().join("geri-yuklenen");
    restore_with(&backup.directory, &target, &recovery, |_, key| {
        assert_eq!(key, &KEY);
        Ok(())
    })
    .unwrap();
    assert!(!target.join("link.sqlite3").exists());
    let restored = LinkStore::open_with_key(&target, &KEY).unwrap();
    assert!(restored.server_identity().unwrap().is_none());
    assert!(restored.devices().unwrap().is_empty());
    assert!(restored.uploads().unwrap().is_empty());
    assert_eq!(restored.reserved_bytes().unwrap(), 0);
    // Yedekleme kaynak yüklemeye dokunmaz.
    assert!(link.upload(UPLOAD).unwrap().is_some());
}

#[test]
fn enum_wire_values_match_protocol() {
    assert_eq!(
        serde_json::to_string(&DevicePlatform::Ios).unwrap(),
        "\"ios\""
    );
    assert_eq!(
        serde_json::to_string(&DevicePlatform::Android).unwrap(),
        "\"android\""
    );
    assert_eq!(
        serde_json::to_string(&DeviceState::Pending).unwrap(),
        "\"pending\""
    );
    assert_eq!(
        serde_json::to_string(&DeviceState::Active).unwrap(),
        "\"active\""
    );
    assert_eq!(
        serde_json::to_string(&UploadState::Active).unwrap(),
        "\"active\""
    );
    assert_eq!(
        serde_json::to_string(&UploadState::Complete).unwrap(),
        "\"complete\""
    );
    assert_eq!(
        serde_json::to_string(&UploadState::Failed).unwrap(),
        "\"failed\""
    );
    assert_eq!(
        serde_json::to_string(&DeviceKind::Phone).unwrap(),
        "\"phone\""
    );
    assert_eq!(
        serde_json::to_string(&DeviceKind::Seat).unwrap(),
        "\"seat\""
    );
    assert_eq!(
        serde_json::to_string(&DevicePlatform::Windows).unwrap(),
        "\"windows\""
    );
    assert_eq!(
        serde_json::to_string(&DevicePlatform::Macos).unwrap(),
        "\"macos\""
    );
    assert!(serde_json::from_str::<DeviceState>("\"revoked\"").is_err());
    assert!(serde_json::from_str::<UploadState>("\"pending\"").is_err());
}
