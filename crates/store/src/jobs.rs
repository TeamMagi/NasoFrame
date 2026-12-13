use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::Path,
};

use naso_contracts::{CaptureValidation, JobId, JobRequest, JobState, JobStatusResponse};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{StoreError, crypto::RecordCipher, keys};

const SCHEMA_VERSION: u32 = 1;
const KEY_CHECK: &[u8] = b"NasoFrame job store v1";

/// SQLite'da saklanan güncel iş durumu ve çalışana iletilmiş iptal isteği.
#[derive(Serialize, Deserialize)]
pub struct StoredJobStatus {
    /// Dış iş sözleşmesindeki durum.
    pub status: JobStatusResponse,
    /// Çalışan işi bitirmeden kapanırsa iptal isteğini korur.
    pub cancel_requested: bool,
    /// Şifreli iş kaydındaki çekim doğrulama sonucu; eski kayıtlarda bulunmayabilir.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<CaptureValidation>,
}

/// Tek süreç tarafından açılabilen, şifreli SQLite iş deposu.
pub struct JobStore {
    conn: Connection,
    cipher: RecordCipher,
    _lock: File,
}

impl JobStore {
    /// Dizindeki depoyu işletim sistemi anahtar deposunu kullanarak açar.
    /// Şemayı kurar ve önceki süreçten yarım kalan işleri kurtarır.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }

    /// Açılışı çağıranın sağladığı anahtarla yapar. Sentetik testler için kullanılabilir.
    /// Normal masaüstü açılışı işletim sistemi anahtarını kullanan [`Self::open`] ile yapılır.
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
            .open(directory.join("jobs.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }

        let path = directory.join("jobs.sqlite3");
        let exists = path.try_exists()?;
        let cipher = {
            let key = load_key(
                &directory,
                exists
                    || directory.join("files.sqlite3").try_exists()?
                    || directory.join("clinic.sqlite3").try_exists()?
                    || directory.join("link.sqlite3").try_exists()?,
            )?;
            RecordCipher::new(&key)
        };
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(
            path,
            if exists {
                flags
            } else {
                flags | OpenFlags::SQLITE_OPEN_CREATE
            },
        )?;
        crate::configure(&conn)?;
        let mut store = Self {
            conn,
            cipher,
            _lock: lock,
        };
        store.migrate()?;
        store.verify_key()?;
        store.recover_running()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<(), StoreError> {
        let version = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            SCHEMA_VERSION => Ok(()),
            0 => {
                let key_check = self.cipher.seal("key", "", KEY_CHECK)?;
                let tx = self.conn.transaction()?;
                let has_schema =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
                        row.get(0)
                    })?;
                if has_schema {
                    return Err(StoreError::InvalidRecord);
                }
                tx.execute_batch(include_str!("../migrations/0001_jobs.sql"))?;
                tx.execute("INSERT INTO store_metadata VALUES (1, ?1)", [key_check])?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                tx.commit()?;
                Ok(())
            }
            other => Err(StoreError::SchemaVersion(other)),
        }
    }

    fn verify_key(&self) -> Result<(), StoreError> {
        let key_check: Vec<u8> = self.conn.query_row(
            "SELECT key_check FROM store_metadata WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        if self.cipher.open("key", "", &key_check)? != KEY_CHECK {
            return Err(StoreError::Authentication);
        }
        Ok(())
    }

    fn recover_running(&mut self) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let interrupted = {
            let mut statement = tx.prepare("SELECT job_id, status FROM jobs WHERE state = 1")?;
            let rows = statement.query_map([], |row| {
                Ok((JobId(row.get(0)?), row.get::<_, Vec<u8>>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (job_id, ciphertext) in interrupted {
            let mut record = decode_status(
                &self.cipher,
                &job_id,
                state_code(JobState::Running),
                &ciphertext,
            )?;
            if record.cancel_requested {
                record.status.state = JobState::Cancelled;
                record.cancel_requested = false;
            } else {
                record.status.state = JobState::Queued;
                record.validation = None;
                record.status.stage = None;
                record.status.stage_progress = None;
            }
            save_status(&tx, &self.cipher, &record, None)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Yalnız terminal işi, isteğini ve GLB sonucunu siler; WAL kaydını boşaltır.
    pub fn delete(&self, job_id: &JobId) -> Result<bool, StoreError> {
        let Some(record) = self.status(job_id)? else {
            return Ok(false);
        };
        if matches!(record.status.state, JobState::Queued | JobState::Running) {
            return Err(StoreError::ActiveJob);
        }
        let deleted = self
            .conn
            .execute("DELETE FROM jobs WHERE job_id = ?1", [&job_id.0])?;
        crate::checkpoint(&self.conn);
        Ok(deleted != 0)
    }

    /// Bekleyen ve çalışan işlerin toplam sayısını verir.
    pub fn active_count(&self) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM jobs WHERE state = 0 OR state = 1",
            [],
            |row| row.get(0),
        )?;
        usize::try_from(count).map_err(|_| StoreError::InvalidRecord)
    }

    /// Yeni bir bekleyen işi, isteğiyle birlikte tek işlemde kaydeder.
    pub fn insert(
        &self,
        request: &JobRequest,
        status: JobStatusResponse,
    ) -> Result<(), StoreError> {
        let record = StoredJobStatus {
            status,
            cancel_requested: false,
            validation: None,
        };
        if record.status.state != JobState::Queued {
            return Err(StoreError::InvalidRecord);
        }
        let id = &record.status.job_id.0;
        let request = self
            .cipher
            .seal("request", id, &serde_json::to_vec(request)?)?;
        let status = self
            .cipher
            .seal("status", id, &serde_json::to_vec(&record)?)?;
        self.conn.execute(
            "INSERT INTO jobs (job_id, state, request, status) VALUES (?1, 0, ?2, ?3)",
            params![id, request, status],
        )?;
        Ok(())
    }

    /// Kayıt sırasına göre ilk bekleyen işi ve isteğini okur.
    pub fn oldest_queued(&self) -> Result<Option<(StoredJobStatus, JobRequest)>, StoreError> {
        let row = self.conn.query_row(
            "SELECT job_id, status, request FROM jobs WHERE state = 0 ORDER BY sequence LIMIT 1",
            [],
            |row| Ok((JobId(row.get(0)?), row.get::<_, Vec<u8>>(1)?, row.get::<_, Vec<u8>>(2)?)),
        ).optional()?;
        let Some((job_id, status, request)) = row else {
            return Ok(None);
        };
        let status = decode_status(&self.cipher, &job_id, state_code(JobState::Queued), &status)?;
        let request = self.cipher.open("request", &job_id.0, &request)?;
        Ok(Some((status, serde_json::from_slice(&request)?)))
    }

    /// İşin güncel durumunu GLB baytlarını yüklemeden okur.
    pub fn status(&self, job_id: &JobId) -> Result<Option<StoredJobStatus>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT state, status FROM jobs WHERE job_id = ?1",
                [&job_id.0],
                |row| Ok((row.get(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        row.map(|(state, status)| decode_status(&self.cipher, job_id, state, &status))
            .transpose()
    }

    /// Başarılı işin şifreli GLB kaydını çözer.
    pub fn glb(&self, job_id: &JobId) -> Result<Option<Vec<u8>>, StoreError> {
        let glb: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT glb FROM jobs WHERE job_id = ?1 AND state = 2",
                [&job_id.0],
                |row| row.get(0),
            )
            .optional()?;
        glb.map(|bytes| self.cipher.open("glb", &job_id.0, &bytes))
            .transpose()
    }

    /// Yeni durumu ve varsa başarılı sonucun GLB baytlarını atomik olarak yazar.
    pub fn save_status(
        &self,
        record: &StoredJobStatus,
        glb: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        save_status(&self.conn, &self.cipher, record, glb)
    }
}

fn decode_status(
    cipher: &RecordCipher,
    job_id: &JobId,
    state: i64,
    ciphertext: &[u8],
) -> Result<StoredJobStatus, StoreError> {
    let status = cipher.open("status", &job_id.0, ciphertext)?;
    let record: StoredJobStatus = serde_json::from_slice(&status)?;
    if &record.status.job_id != job_id || state_code(record.status.state) != state {
        return Err(StoreError::InvalidRecord);
    }
    Ok(record)
}

fn save_status(
    conn: &Connection,
    cipher: &RecordCipher,
    record: &StoredJobStatus,
    glb: Option<&[u8]>,
) -> Result<(), StoreError> {
    let id = &record.status.job_id.0;
    let status = cipher.seal("status", id, &serde_json::to_vec(record)?)?;
    let glb = glb.map(|bytes| cipher.seal("glb", id, bytes)).transpose()?;
    let updated = conn.execute(
        "UPDATE jobs SET state = ?2, status = ?3, glb = ?4 WHERE job_id = ?1",
        params![id, state_code(record.status.state), status, glb],
    )?;
    if updated != 1 {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

fn state_code(state: JobState) -> i64 {
    match state {
        JobState::Queued => 0,
        JobState::Running => 1,
        JobState::Succeeded => 2,
        JobState::Failed => 3,
        JobState::Cancelled => 4,
    }
}

#[cfg(test)]
mod clinic_key_tests {
    use super::*;

    #[test]
    fn clinic_database_marks_existing_encrypted_data() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("clinic.sqlite3"), b"synthetic").unwrap();
        let result = JobStore::open_with(dir.path(), |_, exists| {
            assert!(exists);
            Err(StoreError::MissingKey)
        });
        assert!(matches!(result, Err(StoreError::MissingKey)));
    }
}
