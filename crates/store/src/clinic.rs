//! Şifreli hasta verileri ve eklemeli, anahtarlı denetim zinciri.
use crate::{StoreError, crypto::RecordCipher, keys};
use naso_contracts::{
    AuditAction, AuditEntry, AuditObject, AuditOutcome, Consent, JobId, PATIENT_SCHEMA_VERSION,
    Patient, Session,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions, TryLockError},
    path::Path,
    sync::{Mutex, MutexGuard},
};
use zeroize::Zeroizing;

/// Hasta silme sonrasında tamamlanmayı bekleyen şifreli temizlik işi.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cleanup {
    /// Silinen hastanın kimliği; yeniden kullanılamaz.
    pub id: String,
    /// Diğer hastaların paylaşmadığı dosya kimlikleri.
    pub files: Vec<String>,
    /// Silinecek iş kimlikleri.
    pub jobs: Vec<JobId>,
}
#[derive(Serialize, Deserialize, Default, PartialEq)]
struct Head {
    seq: u64,
    digest: [u8; 32],
}
#[derive(Serialize, Deserialize)]
struct Link {
    entry: AuditEntry,
    previous: [u8; 32],
    digest: [u8; 32],
}
/// `clinic.sqlite3` veritabanı ve süreç kilidi. Açık sütunlar yalnız kimlik ve sıradır.
pub struct ClinicStore {
    conn: Mutex<Connection>,
    cipher: RecordCipher,
    audit_key: Zeroizing<[u8; 32]>,
    _lock: File,
}
fn invalid(_: naso_contracts::ContractError) -> StoreError {
    StoreError::InvalidRecord
}
fn validate_id(id: &str) -> Result<(), StoreError> {
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(StoreError::InvalidRecord)
    }
}
fn aad(kind: &str, id: &str) -> Vec<u8> {
    format!("nasoframe/clinic/v1/{kind}/{id}").into_bytes()
}
// HMAC-SHA256; denetim anahtarı şifreleme anahtarından ayrı türetilir.
fn keyed_digest(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut inner_pad = Zeroizing::new([0x36; 64]);
    let mut outer_pad = Zeroizing::new([0x5c; 64]);
    for (i, b) in key.iter().enumerate() {
        inner_pad[i] ^= b;
        outer_pad[i] ^= b;
    }
    let mut inner = Sha256::new();
    inner.update(&inner_pad[..]);
    inner.update(message);
    let hash = Zeroizing::new(<[u8; 32]>::from(inner.finalize()));
    let mut outer = Sha256::new();
    outer.update(&outer_pad[..]);
    outer.update(&hash[..]);
    outer.finalize().into()
}
impl ClinicStore {
    /// Ortak veri dizini anahtarını işletim sistemi deposundan yükler.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }
    /// Verilen anahtarla açar; anahtarı işletim sistemi deposuna kaydetmez.
    pub fn open_with_key(directory: impl AsRef<Path>, key: &[u8; 32]) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), |_, _| Ok(Zeroizing::new(*key)))
    }
    fn open_with(
        directory: &Path,
        load: impl FnOnce(&Path, bool) -> Result<Zeroizing<[u8; 32]>, StoreError>,
    ) -> Result<Self, StoreError> {
        fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("clinic.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let mut exists = false;
        for name in [
            "clinic.sqlite3",
            "jobs.sqlite3",
            "files.sqlite3",
            "link.sqlite3",
            "license.bin",
            "seat.bin",
        ] {
            exists |= directory.join(name).try_exists()?;
        }
        let key = load(&directory, exists)?;
        let cipher = RecordCipher::new(&key);
        let audit_key = Zeroizing::new(keyed_digest(&key, b"nasoframe/clinic/v1/audit-key"));
        let mut conn = Connection::open(directory.join("clinic.sqlite3"))?;
        crate::configure(&conn)?;
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            1 => {}
            0 => {
                let tx = conn.transaction()?;
                let existing: bool =
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                        r.get(0)
                    })?;
                if existing {
                    return Err(StoreError::InvalidRecord);
                }
                tx.execute_batch("CREATE TABLE store_metadata (id INTEGER PRIMARY KEY, payload BLOB NOT NULL) STRICT;
                    CREATE TABLE patients (id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL) STRICT;
                    CREATE TABLE consents (id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL) STRICT;
                    CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL) STRICT;
                    CREATE TABLE cleanup (id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL) STRICT;
                    CREATE TABLE audit (seq INTEGER PRIMARY KEY, payload BLOB NOT NULL) STRICT;")?;
                tx.execute(
                    "INSERT INTO store_metadata VALUES (1, ?1)",
                    [cipher.seal_aad(&aad("key", "1"), b"NasoFrame clinic v1")?],
                )?;
                tx.execute(
                    "INSERT INTO store_metadata VALUES (2, ?1)",
                    [
                        cipher
                            .seal_aad(&aad("head", "2"), &serde_json::to_vec(&Head::default())?)?,
                    ],
                )?;
                tx.pragma_update(None, "user_version", 1)?;
                tx.commit()?;
            }
            other => return Err(StoreError::SchemaVersion(other)),
        }
        let payload: Vec<u8> =
            conn.query_row("SELECT payload FROM store_metadata WHERE id=1", [], |r| {
                r.get(0)
            })?;
        if cipher.open_aad(&aad("key", "1"), &payload)? != b"NasoFrame clinic v1" {
            return Err(StoreError::Authentication);
        }
        Ok(Self {
            conn: Mutex::new(conn),
            cipher,
            audit_key,
            _lock: lock,
        })
    }
    fn connection(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::InvalidRecord)
    }
    fn seal<T: Serialize>(&self, kind: &str, id: &str, value: &T) -> Result<Vec<u8>, StoreError> {
        let bytes = Zeroizing::new(serde_json::to_vec(value)?);
        self.cipher.seal_aad(&aad(kind, id), &bytes)
    }
    fn decode<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        payload: &[u8],
    ) -> Result<T, StoreError> {
        let bytes = Zeroizing::new(self.cipher.open_aad(&aad(kind, id), payload)?);
        Ok(serde_json::from_slice(&bytes)?)
    }
    fn read<T: DeserializeOwned>(
        &self,
        conn: &Connection,
        table: &str,
    ) -> Result<Vec<(String, T)>, StoreError> {
        let mut stmt = conn.prepare(&format!("SELECT id,payload FROM {table} ORDER BY id"))?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        rows.map(|r| {
            let (id, payload) = r?;
            let value = self.decode(table, &id, &payload)?;
            Ok((id, value))
        })
        .collect()
    }
    fn put<T: Serialize>(
        &self,
        conn: &Connection,
        table: &str,
        id: &str,
        value: &T,
        update: bool,
    ) -> Result<(), StoreError> {
        let payload = self.seal(table, id, value)?;
        let sql = if update {
            format!("UPDATE {table} SET payload=?2 WHERE id=?1")
        } else {
            format!("INSERT INTO {table}(id,payload) VALUES (?1,?2)")
        };
        if conn.execute(&sql, params![id, payload])? == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }
    // Tek kayıt, bütün tablo çözülmeden kimliğiyle okunur; AAD kimliğe bağlıdır.
    fn get<T: DeserializeOwned>(
        &self,
        conn: &Connection,
        table: &str,
        id: &str,
    ) -> Result<Option<T>, StoreError> {
        conn.query_row(
            &format!("SELECT payload FROM {table} WHERE id=?1"),
            [id],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
        .map(|payload| self.decode(table, id, &payload))
        .transpose()
    }
    fn find_patient(&self, conn: &Connection, id: &str) -> Result<Option<Patient>, StoreError> {
        let patient: Option<Patient> = self.get(conn, "patients", id)?;
        if let Some(p) = &patient {
            p.validate().map_err(invalid)?;
            if p.id != id {
                return Err(StoreError::Authentication);
            }
        }
        Ok(patient)
    }
    fn find_session(&self, conn: &Connection, id: &str) -> Result<Option<Session>, StoreError> {
        let session: Option<Session> = self.get(conn, "sessions", id)?;
        if let Some(s) = &session {
            s.validate().map_err(invalid)?;
            if s.id != id {
                return Err(StoreError::Authentication);
            }
        }
        Ok(session)
    }
    fn patient_exists(&self, conn: &Connection, id: &str) -> Result<(), StoreError> {
        self.find_patient(conn, id)?
            .map(drop)
            .ok_or(StoreError::NotFound)
    }
    fn read_patients(&self, conn: &Connection) -> Result<Vec<Patient>, StoreError> {
        self.read::<Patient>(conn, "patients")?
            .into_iter()
            .map(|(id, p)| {
                p.validate().map_err(invalid)?;
                if p.id != id {
                    return Err(StoreError::Authentication);
                }
                Ok(p)
            })
            .collect()
    }
    fn read_sessions(&self, conn: &Connection) -> Result<Vec<Session>, StoreError> {
        self.read::<Session>(conn, "sessions")?
            .into_iter()
            .map(|(id, s)| {
                s.validate().map_err(invalid)?;
                if s.id != id {
                    return Err(StoreError::Authentication);
                }
                Ok(s)
            })
            .collect()
    }
    fn read_consents(&self, conn: &Connection) -> Result<Vec<Consent>, StoreError> {
        self.read::<Consent>(conn, "consents")?
            .into_iter()
            .map(|(id, c)| {
                c.validate().map_err(invalid)?;
                if c.id != id {
                    return Err(StoreError::Authentication);
                }
                Ok(c)
            })
            .collect()
    }
    /// Yeni hasta ekler; bekleyen temizliğin kimliği yeniden kullanılamaz.
    pub fn insert_patient(&self, patient: &Patient) -> Result<(), StoreError> {
        patient.validate().map_err(invalid)?;
        let conn = self.connection()?;
        let pending: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM cleanup WHERE id=?1)",
            [&patient.id],
            |r| r.get(0),
        )?;
        if pending {
            return Err(StoreError::InvalidRecord);
        }
        self.put(&conn, "patients", &patient.id, patient, false)
    }
    /// Hastayı kimliğiyle getirir.
    pub fn patient(&self, id: &str) -> Result<Option<Patient>, StoreError> {
        validate_id(id)?;
        let conn = self.connection()?;
        self.find_patient(&conn, id)
    }
    /// Hastaları kimlik sırasıyla getirir.
    pub fn patients(&self) -> Result<Vec<Patient>, StoreError> {
        let conn = self.connection()?;
        self.read_patients(&conn)
    }
    /// Var olan hastayı günceller.
    pub fn update_patient(&self, patient: &Patient) -> Result<(), StoreError> {
        patient.validate().map_err(invalid)?;
        let conn = self.connection()?;
        self.put(&conn, "patients", &patient.id, patient, true)
    }
    /// Hastayı ve bağlı kayıtları tek işlemde siler; denetim kayıtlarını korur.
    pub fn delete_patient(&self, id: &str) -> Result<bool, StoreError> {
        self.delete_patient_inner(id, None)
    }

    /// Hasta kaydının silinmesini ve bekleyen temizliği denetimle aynı işlemde kaydeder.
    pub fn delete_patient_audited(
        &self,
        id: &str,
        at: i64,
        user_id: Option<&str>,
    ) -> Result<bool, StoreError> {
        self.delete_patient_inner(id, Some((at, user_id)))
    }

    fn delete_patient_inner(
        &self,
        id: &str,
        audit: Option<(i64, Option<&str>)>,
    ) -> Result<bool, StoreError> {
        validate_id(id)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if self.find_patient(&tx, id)?.is_none() {
            return Ok(false);
        }
        let sessions = self.read_sessions(&tx)?;
        let shared: BTreeSet<_> = sessions
            .iter()
            .filter(|s| s.patient_id != id)
            .flat_map(|s| s.media.iter().map(|m| m.file_id.clone()))
            .collect();
        let files: BTreeSet<_> = sessions
            .iter()
            .filter(|s| s.patient_id == id)
            .flat_map(|s| s.media.iter().map(|m| m.file_id.clone()))
            .filter(|f| !shared.contains(f))
            .collect();
        let jobs: BTreeSet<_> = sessions
            .iter()
            .filter(|s| s.patient_id == id)
            .flat_map(|s| s.jobs.iter().map(|j| j.0.clone()))
            .collect();
        self.put(
            &tx,
            "cleanup",
            id,
            &Cleanup {
                id: id.into(),
                files: files.into_iter().collect(),
                jobs: jobs.into_iter().map(JobId).collect(),
            },
            false,
        )?;
        for s in sessions.iter().filter(|s| s.patient_id == id) {
            tx.execute("DELETE FROM sessions WHERE id=?1", [&s.id])?;
        }
        for c in self
            .read_consents(&tx)?
            .iter()
            .filter(|c| c.patient_id == id)
        {
            tx.execute("DELETE FROM consents WHERE id=?1", [&c.id])?;
        }
        tx.execute("DELETE FROM patients WHERE id=?1", [id])?;
        if let Some((at, user_id)) = audit {
            self.write_audit(
                &tx,
                at,
                user_id,
                AuditAction::PatientDeleted,
                Some((AuditObject::Patient, id)),
                AuditOutcome::Success,
            )?;
        }
        tx.commit()?;
        crate::checkpoint(&conn);
        Ok(true)
    }
    /// Var olan hastaya rıza kaydı ekler.
    pub fn add_consent(&self, consent: &Consent) -> Result<(), StoreError> {
        consent.validate().map_err(invalid)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.patient_exists(&tx, &consent.patient_id)?;
        self.put(&tx, "consents", &consent.id, consent, false)?;
        tx.commit()?;
        Ok(())
    }
    /// Hastanın bütün etkin rızalarını geri alır.
    pub fn withdraw_consent(&self, patient_id: &str, at: i64) -> Result<bool, StoreError> {
        validate_id(patient_id)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = false;
        for mut c in self
            .read_consents(&tx)?
            .into_iter()
            .filter(|c| c.patient_id == patient_id && c.withdrawn_at.is_none())
        {
            c.withdrawn_at = Some(at);
            self.put(&tx, "consents", &c.id, &c, true)?;
            changed = true;
        }
        tx.commit()?;
        crate::checkpoint(&conn);
        Ok(changed)
    }
    /// Hastanın bütün rıza kayıtları.
    pub fn consents(&self, patient_id: &str) -> Result<Vec<Consent>, StoreError> {
        validate_id(patient_id)?;
        let conn = self.connection()?;
        Ok(self
            .read_consents(&conn)?
            .into_iter()
            .filter(|c| c.patient_id == patient_id)
            .collect())
    }
    /// Geri alınmamış rıza var mı?
    pub fn has_active_consent(&self, patient_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .consents(patient_id)?
            .iter()
            .any(|c| c.withdrawn_at.is_none()))
    }
    // Dış depoda silinmek üzere ayrılmış dosya ve işler yeniden bağlanamaz.
    fn check_cleanup_references(
        &self,
        conn: &Connection,
        session: &Session,
    ) -> Result<(), StoreError> {
        for (_, cleanup) in self.read::<Cleanup>(conn, "cleanup")? {
            if session
                .media
                .iter()
                .any(|m| cleanup.files.contains(&m.file_id))
                || session.jobs.iter().any(|j| cleanup.jobs.contains(j))
            {
                return Err(StoreError::InvalidRecord);
            }
        }
        Ok(())
    }
    /// Var olan hastaya seans ekler.
    pub fn insert_session(&self, session: &Session) -> Result<(), StoreError> {
        session.validate().map_err(invalid)?;
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.patient_exists(&tx, &session.patient_id)?;
        self.check_cleanup_references(&tx, session)?;
        self.put(&tx, "sessions", &session.id, session, false)?;
        tx.commit()?;
        Ok(())
    }
    /// Seansı kimliğiyle getirir.
    pub fn session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        validate_id(id)?;
        let conn = self.connection()?;
        self.find_session(&conn, id)
    }
    /// Hastaya bağlı seansları getirir.
    pub fn sessions(&self, patient_id: &str) -> Result<Vec<Session>, StoreError> {
        validate_id(patient_id)?;
        let conn = self.connection()?;
        Ok(self
            .read_sessions(&conn)?
            .into_iter()
            .filter(|s| s.patient_id == patient_id)
            .collect())
    }

    /// Kuyrukta bulunmayan iş bağlantılarını kaldırır (örneğin kabul sırasında süreç durduysa).
    /// Kapanış, bu depoyu yeniden çağırmamalıdır.
    pub fn reconcile_jobs<E>(
        &self,
        mut exists: impl FnMut(&JobId) -> Result<bool, E>,
    ) -> Result<(), E>
    where
        E: From<StoreError>,
    {
        let mut conn = self.connection().map_err(E::from)?;
        let tx = conn.transaction().map_err(StoreError::from)?;
        for mut session in self.read_sessions(&tx)? {
            let mut retained = Vec::with_capacity(session.jobs.len());
            for job in &session.jobs {
                if exists(job)? {
                    retained.push(job.clone());
                }
            }
            if retained.len() != session.jobs.len() {
                session.jobs = retained;
                self.put(&tx, "sessions", &session.id, &session, true)?;
            }
        }
        tx.commit().map_err(StoreError::from)?;
        Ok(())
    }
    /// Kapanışı kilit ve işlem altında çalıştırır; hata durumunda geri alır.
    pub fn modify_session<R, E>(
        &self,
        id: &str,
        change: impl FnOnce(&mut Session) -> Result<R, E>,
    ) -> Result<R, E>
    where
        E: From<StoreError>,
    {
        validate_id(id).map_err(E::from)?;
        let mut conn = self.connection().map_err(E::from)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)
            .map_err(E::from)?;
        let mut session = self
            .find_session(&tx, id)
            .map_err(E::from)?
            .ok_or_else(|| E::from(StoreError::NotFound))?;
        let original = (
            session.id.clone(),
            session.patient_id.clone(),
            session.created_at,
        );
        let result = change(&mut session)?;
        session.validate().map_err(invalid).map_err(E::from)?;
        if original
            != (
                session.id.clone(),
                session.patient_id.clone(),
                session.created_at,
            )
        {
            return Err(E::from(StoreError::InvalidRecord));
        }
        self.check_cleanup_references(&tx, &session)
            .map_err(E::from)?;
        self.put(&tx, "sessions", id, &session, true)
            .map_err(E::from)?;
        tx.commit().map_err(StoreError::from).map_err(E::from)?;
        crate::checkpoint(&conn);
        Ok(result)
    }
    /// Bekleyen kalıcı temizlik kayıtları.
    pub fn pending_cleanups(&self) -> Result<Vec<Cleanup>, StoreError> {
        let conn = self.connection()?;
        self.read::<Cleanup>(&conn, "cleanup")?
            .into_iter()
            .map(|(id, c)| {
                validate_id(&id)?;
                if c.id != id {
                    return Err(StoreError::Authentication);
                }
                for f in &c.files {
                    validate_id(f)?;
                }
                for j in &c.jobs {
                    validate_id(&j.0)?;
                }
                Ok(c)
            })
            .collect()
    }
    /// Dış depolardaki silme tamamlanınca temizlik kaydını kaldırır.
    pub fn finish_cleanup(&self, id: &str) -> Result<bool, StoreError> {
        validate_id(id)?;
        let conn = self.connection()?;
        let deleted = conn.execute("DELETE FROM cleanup WHERE id=?1", [id])? > 0;
        crate::checkpoint(&conn);
        Ok(deleted)
    }
    fn head(&self, conn: &Connection) -> Result<Head, StoreError> {
        let payload: Vec<u8> = conn
            .query_row("SELECT payload FROM store_metadata WHERE id=2", [], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(StoreError::Authentication)?;
        self.decode("head", "2", &payload)
    }
    fn verified(&self, conn: &Connection) -> Result<Vec<AuditEntry>, StoreError> {
        let head = self.head(conn)?;
        let mut current = Head::default();
        let mut entries = Vec::new();
        let mut stmt = conn.prepare("SELECT seq,payload FROM audit ORDER BY seq")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for row in rows {
            let (seq, payload) = row?;
            let seq = u64::try_from(seq).map_err(|_| StoreError::Authentication)?;
            let link: Link = self.decode("audit", &seq.to_string(), &payload)?;
            link.entry.validate().map_err(invalid)?;
            let expected = current
                .seq
                .checked_add(1)
                .ok_or(StoreError::Authentication)?;
            let message = Zeroizing::new(serde_json::to_vec(&(current.digest, &link.entry))?);
            let digest = keyed_digest(&self.audit_key, &message);
            if seq != expected
                || link.entry.seq != seq
                || link.previous != current.digest
                || link.digest != digest
            {
                return Err(StoreError::Authentication);
            }
            current = Head { seq, digest };
            entries.push(link.entry);
        }
        if current != head {
            return Err(StoreError::Authentication);
        }
        Ok(entries)
    }
    /// Şifreli zincir başını da kontrol ederek bütün denetim zincirini doğrular.
    pub fn verify_audit(&self) -> Result<(), StoreError> {
        let mut conn = self.connection()?;
        let tx = conn.transaction()?;
        self.verified(&tx)?;
        tx.commit()?;
        Ok(())
    }
    // Ekleme kayıt sayısından bağımsız kalsın diye yalnız son girdi baş ile karşılaştırılır:
    // sondan silme ve son girdinin değiştirilmesi burada yakalanır. Ortadaki kurcalamayı
    // `verify_audit` ve listeleme yakalar.
    fn tail_head(&self, conn: &Connection) -> Result<Head, StoreError> {
        let head = self.head(conn)?;
        let last = conn
            .query_row(
                "SELECT seq,payload FROM audit ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        let Some((seq, payload)) = last else {
            return if head == Head::default() {
                Ok(head)
            } else {
                Err(StoreError::Authentication)
            };
        };
        let seq = u64::try_from(seq).map_err(|_| StoreError::Authentication)?;
        let link: Link = self.decode("audit", &seq.to_string(), &payload)?;
        if seq != head.seq || link.entry.seq != seq || link.digest != head.digest {
            return Err(StoreError::Authentication);
        }
        Ok(head)
    }
    /// Denetime yalnız ekleme yapar; zincir başı aynı işlemde güncellenir.
    pub fn append_audit(
        &self,
        at: i64,
        user_id: Option<&str>,
        action: AuditAction,
        object: Option<(AuditObject, &str)>,
        outcome: AuditOutcome,
    ) -> Result<AuditEntry, StoreError> {
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let entry = self.write_audit(&tx, at, user_id, action, object, outcome)?;
        tx.commit()?;
        Ok(entry)
    }

    fn write_audit(
        &self,
        conn: &Connection,
        at: i64,
        user_id: Option<&str>,
        action: AuditAction,
        object: Option<(AuditObject, &str)>,
        outcome: AuditOutcome,
    ) -> Result<AuditEntry, StoreError> {
        let head = self.tail_head(conn)?;
        let seq = head
            .seq
            .checked_add(1)
            .filter(|s| *s <= i64::MAX as u64)
            .ok_or(StoreError::InvalidRecord)?;
        let entry = AuditEntry {
            schema_version: PATIENT_SCHEMA_VERSION,
            seq,
            at,
            user_id: user_id.map(str::to_owned),
            action,
            object: object.map(|o| o.0),
            object_id: object.map(|o| o.1.to_owned()),
            outcome,
        };
        entry.validate().map_err(invalid)?;
        let message = Zeroizing::new(serde_json::to_vec(&(head.digest, &entry))?);
        let digest = keyed_digest(&self.audit_key, &message);
        let payload = self.seal(
            "audit",
            &seq.to_string(),
            &Link {
                entry: entry.clone(),
                previous: head.digest,
                digest,
            },
        )?;
        conn.execute(
            "INSERT INTO audit(seq,payload) VALUES (?1,?2)",
            params![
                i64::try_from(seq).map_err(|_| StoreError::InvalidRecord)?,
                payload
            ],
        )?;
        conn.execute(
            "UPDATE store_metadata SET payload=?1 WHERE id=2",
            [self.seal("head", "2", &Head { seq, digest })?],
        )?;
        Ok(entry)
    }
    /// En yeniden eskiye sayfalar; en fazla 500 kayıt döndürür.
    pub fn audit(
        &self,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Result<Vec<AuditEntry>, StoreError> {
        let mut conn = self.connection()?;
        let tx = conn.transaction()?;
        let entries = self
            .verified(&tx)?
            .into_iter()
            .rev()
            .filter(|e| before_seq.is_none_or(|s| e.seq < s))
            .take(limit.min(500))
            .collect();
        tx.commit()?;
        Ok(entries)
    }
}
