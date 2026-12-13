//! Sentetik dosyaların akışla şifrelenmesi, doğrulanması ve silinmesi.

use std::{
    fs,
    io::{self, Read},
    sync::Arc,
};

use naso_store::{FileStore, JobStore, StoreError};
use rusqlite::Connection;

const KEY: [u8; 32] = [71; 32];
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;

#[test]
fn allocated_id_can_be_written_once_and_missing_index_cleanup_is_retryable() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.allocate_id().unwrap();
    assert!(matches!(store.size(&id), Err(StoreError::NotFound)));
    store.put_with_id(&id, &b"synthetic"[..]).unwrap();
    assert!(store.put_with_id(&id, &b"replacement"[..]).is_err());
    assert_eq!(store.read(&id).unwrap(), b"synthetic");
    assert!(store.delete(&id).unwrap());
    // Simulate files left after index deletion, before filesystem removal.
    let blob = directory.path().join("blobs").join(&id);
    let partial = directory.path().join("blobs").join(format!("{id}.partial"));
    fs::write(&blob, b"encrypted synthetic").unwrap();
    fs::write(&partial, b"partial synthetic").unwrap();
    assert!(!store.delete(&id).unwrap());
    assert!(!blob.exists());
    assert!(!partial.exists());
}

fn synthetic(size: usize) -> Vec<u8> {
    (0..size).map(|index| (index % 251) as u8).collect()
}

fn assert_authentication(store: &FileStore, id: &str) {
    assert!(matches!(store.read(id), Err(StoreError::Authentication)));
    let mut reader = store.open_reader(id).unwrap();
    let mut bytes = Vec::new();
    assert_eq!(
        reader.read_to_end(&mut bytes).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    for _ in 0..2 {
        assert_eq!(
            reader.read(&mut [0; 7]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn round_trips_all_chunk_boundaries_with_small_reads() {
    fn require_send_sync<T: Send + Sync>() {}
    require_send_sync::<FileStore>();
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    for size in [0, 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 31] {
        let input = synthetic(size);
        let id = store.put(input.as_slice()).unwrap();
        assert_eq!(id.len(), 32);
        assert!(
            id.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_eq!(store.size(&id).unwrap(), size as u64);
        assert_eq!(store.read(&id).unwrap(), input);
        let mut reader = store.open_reader(&id).unwrap();
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        let mut output = Vec::new();
        let mut buffer = [0; 37];
        loop {
            let count = reader.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            output.extend_from_slice(&buffer[..count]);
        }
        assert_eq!(output, input);
        assert_eq!(reader.read(&mut buffer).unwrap(), 0);
    }
}

#[test]
fn plaintext_is_absent_from_blob_and_database() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let marker = b"sentetik-gizli-dosya-icerigi-yalniz-test";
    let id = store.put(marker.as_slice()).unwrap();
    drop(store);
    for path in [
        directory.path().join("blobs").join(id),
        directory.path().join("files.sqlite3"),
    ] {
        let bytes = fs::read(path).unwrap();
        assert!(!bytes.windows(marker.len()).any(|window| window == marker));
    }
}

#[test]
fn tampering_truncation_and_trailing_bytes_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let data = synthetic(2 * CHUNK + 19);
    for mode in 0..5 {
        let id = store.put(data.as_slice()).unwrap();
        let path = directory.path().join("blobs").join(&id);
        let mut bytes = fs::read(&path).unwrap();
        match mode {
            0 => bytes[5] ^= 1,
            1 => bytes.truncate(CHUNK + TAG),
            2 => {
                bytes.pop();
            }
            3 => bytes.extend_from_slice(b"ek-veri"),
            4 => {
                let (first, rest) = bytes.split_at_mut(CHUNK + TAG);
                first.swap_with_slice(&mut rest[..CHUNK + TAG]);
            }
            _ => unreachable!(),
        }
        fs::write(path, bytes).unwrap();
        assert_authentication(&store, &id);
    }
}

#[test]
fn empty_blob_and_exact_chunk_truncation_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    for size in [0, CHUNK, CHUNK + 1] {
        let id = store.put(synthetic(size).as_slice()).unwrap();
        fs::write(directory.path().join("blobs").join(&id), []).unwrap();
        assert_authentication(&store, &id);
    }
}

#[test]
fn swapping_blobs_between_ids_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let first = store.put(synthetic(CHUNK + 3).as_slice()).unwrap();
    let second = store.put(synthetic(CHUNK + 3).as_slice()).unwrap();
    let first_path = directory.path().join("blobs").join(&first);
    let second_path = directory.path().join("blobs").join(&second);
    let first_bytes = fs::read(&first_path).unwrap();
    let second_bytes = fs::read(&second_path).unwrap();
    fs::write(first_path, second_bytes).unwrap();
    fs::write(second_path, first_bytes).unwrap();
    assert_authentication(&store, &first);
    assert_authentication(&store, &second);
}

#[test]
fn invalid_ids_are_rejected_without_touching_paths() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let sentinel = directory.path().join("sentetik");
    fs::write(&sentinel, b"koru").unwrap();
    for id in [
        "",
        "../sentetik",
        "..\\sentetik",
        "/sentetik",
        "ABCDEF0123456789ABCDEF0123456789",
        "0000000000000000000000000000000g",
    ] {
        assert!(matches!(store.read(id), Err(StoreError::NotFound)));
        assert!(matches!(store.open_reader(id), Err(StoreError::NotFound)));
        assert!(matches!(store.size(id), Err(StoreError::NotFound)));
        assert!(matches!(store.delete(id), Err(StoreError::NotFound)));
    }
    assert_eq!(fs::read(sentinel).unwrap(), b"koru");
    let unknown = "00000000000000000000000000000000";
    assert!(matches!(store.read(unknown), Err(StoreError::NotFound)));
    assert!(!store.delete(unknown).unwrap());
}

#[test]
fn persistence_wrong_key_exclusivity_and_independent_job_lock() {
    let directory = tempfile::tempdir().unwrap();
    let jobs = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.put(b"sentetik-kalici".as_slice()).unwrap();
    assert!(matches!(
        FileStore::open_with_key(directory.path(), &KEY),
        Err(StoreError::InUse)
    ));
    drop(store);
    assert!(matches!(
        FileStore::open_with_key(directory.path(), &[72; 32]),
        Err(StoreError::Authentication)
    ));
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    assert_eq!(store.read(&id).unwrap(), b"sentetik-kalici");
    assert!(store.delete(&id).unwrap());
    assert!(!store.delete(&id).unwrap());
    assert!(matches!(store.size(&id), Err(StoreError::NotFound)));
    assert!(!directory.path().join("blobs").join(&id).exists());
    drop(store);
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(matches!(store.read(&id), Err(StoreError::NotFound)));
    drop(jobs);
}

#[test]
fn opening_cleans_only_recognized_orphans() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.put(b"sentetik-korunan".as_slice()).unwrap();
    drop(store);
    let blobs = directory.path().join("blobs");
    let orphan = blobs.join("00000000000000000000000000000000");
    let partial = blobs.join("11111111111111111111111111111111.partial");
    let unrelated = blobs.join("dokunma.txt");
    fs::write(&orphan, b"artik").unwrap();
    fs::write(&partial, b"yarim").unwrap();
    fs::write(&unrelated, b"koru").unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(!orphan.exists());
    assert!(!partial.exists());
    assert_eq!(fs::read(unrelated).unwrap(), b"koru");
    assert_eq!(store.read(&id).unwrap(), b"sentetik-korunan");
}

#[test]
fn missing_index_does_not_destroy_existing_blobs() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.put(b"sentetik-kayip-indeks".as_slice()).unwrap();
    drop(store);
    let blob = directory.path().join("blobs").join(id);
    let original = fs::read(&blob).unwrap();
    fs::remove_file(directory.path().join("files.sqlite3")).unwrap();
    assert!(FileStore::open_with_key(directory.path(), &KEY).is_err());
    assert_eq!(fs::read(blob).unwrap(), original);
}

struct FailingReader {
    first: bool,
}

impl Read for FailingReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.first {
            self.first = false;
            buffer.fill(19);
            Ok(buffer.len())
        } else {
            Err(io::Error::other("Sentetik okuma hatası."))
        }
    }
}

#[test]
fn failed_input_removes_partial_without_inserting_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    assert!(store.put(FailingReader { first: true }).is_err());
    assert_eq!(
        fs::read_dir(directory.path().join("blobs"))
            .unwrap()
            .count(),
        0
    );
    let conn = Connection::open(directory.path().join("files.sqlite3")).unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn independent_calls_can_share_store_across_threads() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(FileStore::open_with_key(directory.path(), &KEY).unwrap());
    let workers: Vec<_> = (0..4)
        .map(|index| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                let data = vec![index; CHUNK + 11];
                let id = store.put(data.as_slice()).unwrap();
                assert_eq!(store.read(&id).unwrap(), data);
                id
            })
        })
        .collect();
    let mut ids: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4);
}

#[test]
fn recorded_size_must_match_authenticated_plaintext() {
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.put(synthetic(CHUNK + 1).as_slice()).unwrap();
    let conn = Connection::open(directory.path().join("files.sqlite3")).unwrap();
    for size in [1, CHUNK as i64, CHUNK as i64 + 2] {
        conn.execute(
            "UPDATE files SET size = ?1 WHERE file_id = ?2",
            rusqlite::params![size, id],
        )
        .unwrap();
        assert_authentication(&store, &id);
    }
}

#[test]
fn databases_use_wal_and_file_delete_truncates_it() {
    let directory = tempfile::tempdir().unwrap();
    let jobs = JobStore::open_with_key(directory.path(), &KEY).unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    for name in ["files.sqlite3", "jobs.sqlite3"] {
        let conn = Connection::open(directory.path().join(name)).unwrap();
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 1);
    }
    let id = store.put(b"sentetik-wal".as_slice()).unwrap();
    assert!(store.delete(&id).unwrap());
    let wal = directory.path().join("files.sqlite3-wal");
    assert_eq!(fs::metadata(wal).unwrap().len(), 0);
    drop(jobs);
}

#[test]
fn delete_completes_while_a_reader_holds_the_wal() {
    // Yedek alınırken WAL meşguldür; silme yine tamamlanmalı ve blob gitmelidir.
    let directory = tempfile::tempdir().unwrap();
    let store = FileStore::open_with_key(directory.path(), &KEY).unwrap();
    let id = store.put(b"sentetik-kilitli-wal".as_slice()).unwrap();
    let conn = Connection::open(directory.path().join("files.sqlite3")).unwrap();
    conn.execute_batch("BEGIN; SELECT * FROM files;").unwrap();
    assert!(store.delete(&id).unwrap());
    assert!(!directory.path().join("blobs").join(&id).exists());
    assert!(matches!(store.read(&id), Err(StoreError::NotFound)));
    conn.execute_batch("ROLLBACK").unwrap();
}
