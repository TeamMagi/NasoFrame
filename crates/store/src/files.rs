use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use zeroize::Zeroizing;

use crate::{StoreError, crypto::RecordCipher, keys};

const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const KEY_CHECK: &[u8] = b"NasoFrame file store v1";
const CHECK_AAD: &[u8] = b"nasoframe/files/v1/key/";

/// Ayrı veri anahtarlarıyla şifrelenen, akış tabanlı yerel dosya deposu.
pub struct FileStore {
    pub(super) conn: Mutex<Connection>,
    pub(super) cipher: RecordCipher,
    pub(super) master_key: Zeroizing<[u8; 32]>,
    pub(super) recovery_lock: Mutex<()>,
    pub(super) blobs: PathBuf,
    _lock: File,
}

impl FileStore {
    /// Depoyu işletim sistemi anahtarını kullanarak açar ve artık dosyaları temizler.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }

    /// Depoyu çağıranın anahtarıyla açar; sentetik platformlar arası testleri destekler.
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
            .open(directory.join("files.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let path = directory.join("files.sqlite3");
        let exists = path.try_exists()?;
        let key = load_key(
            &directory,
            exists
                || directory.join("jobs.sqlite3").try_exists()?
                || directory.join("clinic.sqlite3").try_exists()?
                || directory.join("link.sqlite3").try_exists()?,
        )?;
        let blobs = directory.join("blobs");
        fs::create_dir_all(&blobs)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut conn = Connection::open_with_flags(
            path,
            if exists {
                flags
            } else {
                flags | OpenFlags::SQLITE_OPEN_CREATE
            },
        )?;
        crate::configure(&conn)?;
        let cipher = RecordCipher::new(&key);
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            1 => {}
            0 => {
                // İndeks kaybolduysa hiçbir blob veya kısmi dosya silinmez.
                if fs::read_dir(&blobs)?.next().transpose()?.is_some() {
                    return Err(StoreError::InvalidRecord);
                }
                let tx = conn.transaction()?;
                let has_schema: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
                        row.get(0)
                    })?;
                if has_schema {
                    return Err(StoreError::InvalidRecord);
                }
                tx.execute_batch(include_str!("../migrations/files_0001.sql"))?;
                tx.execute(
                    "INSERT INTO store_metadata VALUES (1, ?1)",
                    [cipher.seal_aad(CHECK_AAD, KEY_CHECK)?],
                )?;
                tx.pragma_update(None, "user_version", 1)?;
                tx.commit()?;
            }
            other => return Err(StoreError::SchemaVersion(other)),
        }
        let check: Vec<u8> = conn.query_row(
            "SELECT key_check FROM store_metadata WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        if cipher.open_aad(CHECK_AAD, &check)? != KEY_CHECK {
            return Err(StoreError::Authentication);
        }
        let store = Self {
            conn: Mutex::new(conn),
            cipher,
            master_key: key,
            recovery_lock: Mutex::new(()),
            blobs,
            _lock: lock,
        };
        store.cleanup()?;
        Ok(store)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::InvalidRecord)
    }

    fn cleanup(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        for entry in fs::read_dir(&self.blobs)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let partial = name.ends_with(".partial");
            if partial
                || (valid_id(name)
                    && !conn.query_row(
                        "SELECT EXISTS (SELECT 1 FROM files WHERE file_id = ?1)",
                        [name],
                        |row| row.get::<_, bool>(0),
                    )?)
            {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    /// Yazmadan önce yükleme kaydında saklanabilecek rastgele dosya kimliği ayırır.
    pub fn allocate_id(&self) -> Result<String, StoreError> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| StoreError::RandomKey)?;
        Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// Girdiyi yeni bir kimlikle şifreleyip kalıcı yazar.
    pub fn put(&self, reader: impl Read) -> Result<String, StoreError> {
        let id = self.allocate_id()?;
        self.put_with_id(&id, reader)?;
        Ok(id)
    }

    /// Önceden ayrılmış kimlikle yazar; çağıran kimliği yazmadan önce kalıcı kaydetmelidir.
    /// Kimlik yalnız bir yazma için kullanılmalıdır; mevcut dosya değiştirilmez.
    pub fn put_with_id(&self, id: &str, mut reader: impl Read) -> Result<(), StoreError> {
        require_id(id)?;
        if self.blobs.join(id).try_exists()? {
            return Err(StoreError::InvalidRecord);
        }
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut key[..]).map_err(|_| StoreError::RandomKey)?;
        let cipher = XChaCha20Poly1305::new((&*key).into());
        let aad = format!("nasoframe/files/v1/blob/{id}");
        let partial = self.blobs.join(format!("{id}.partial"));
        let final_path = self.blobs.join(id);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        let mut renamed = false;
        let result = (|| {
            let mut input = Zeroizing::new(vec![0; CHUNK + 1]);
            let mut pending = 0;
            let mut size = 0_u64;
            let mut counter = 0_u64;
            loop {
                let count = fill(&mut reader, &mut input[pending..])? + pending;
                let last = count <= CHUNK;
                let len = count.min(CHUNK);
                let ciphertext = cipher
                    .encrypt(
                        &nonce(counter, last).into(),
                        Payload {
                            msg: &input[..len],
                            aad: aad.as_bytes(),
                        },
                    )
                    .map_err(|_| StoreError::Encryption)?;
                file.write_all(&ciphertext)?;
                size = size
                    .checked_add(len as u64)
                    .ok_or(StoreError::InvalidRecord)?;
                if last {
                    break;
                }
                input[0] = input[CHUNK];
                pending = 1;
                counter = counter.checked_add(1).ok_or(StoreError::InvalidRecord)?;
            }
            file.sync_all()?;
            // Windows'ta yeniden adlandırmadan önce dosya tanıtıcısı kapanır.
            drop(file);
            if final_path.try_exists()? {
                return Err(StoreError::InvalidRecord);
            }
            fs::rename(&partial, &final_path)?;
            renamed = true;
            // Elektrik kesintisinde indeks satırı dosya adından önce kalıcı olmasın.
            #[cfg(unix)]
            File::open(&self.blobs)?.sync_all()?;
            let wrapped = self
                .cipher
                .seal_aad(format!("nasoframe/files/v1/key/{id}").as_bytes(), &key[..])?;
            let created = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| StoreError::InvalidRecord)?
                .as_millis();
            self.lock()?.execute(
                "INSERT INTO files VALUES (?1, ?2, ?3, ?4)",
                params![
                    id,
                    i64::try_from(size).map_err(|_| StoreError::InvalidRecord)?,
                    wrapped,
                    i64::try_from(created).map_err(|_| StoreError::InvalidRecord)?
                ],
            )?;
            Ok(())
        })();
        if let Err(error) = result {
            // Yeniden adlandırma sonrası başarısız indeks yazımı da artık bırakmaz.
            let _ = fs::remove_file(&partial);
            if renamed {
                let _ = fs::remove_file(&final_path);
            }
            return Err(error);
        }
        Ok(())
    }

    /// Kimliğin doğrulanmış düz metnini parça parça okuyan okuyucu açar.
    pub fn open_reader(&self, id: &str) -> Result<FileReader, StoreError> {
        require_id(id)?;
        let (size, wrapped): (i64, Vec<u8>) = self
            .lock()?
            .query_row(
                "SELECT size, wrapped_key FROM files WHERE file_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::NotFound)?;
        let size = u64::try_from(size).map_err(|_| StoreError::InvalidRecord)?;
        let key = Zeroizing::new(
            self.cipher
                .open_aad(format!("nasoframe/files/v1/key/{id}").as_bytes(), &wrapped)?,
        );
        let key: &[u8; 32] = key
            .as_slice()
            .try_into()
            .map_err(|_| StoreError::Authentication)?;
        Ok(FileReader {
            file: File::open(self.blobs.join(id))?,
            cipher: XChaCha20Poly1305::new(key.into()),
            aad: format!("nasoframe/files/v1/blob/{id}").into_bytes(),
            remaining: size,
            counter: 0,
            buffer: Zeroizing::new(Vec::new()),
            position: 0,
            done: false,
            failed: None,
        })
    }

    /// Dosyanın tamamını çözer; doğrulama veya kesilme hatasını bildirir.
    pub fn read(&self, id: &str) -> Result<Vec<u8>, StoreError> {
        let mut output = Vec::new();
        self.open_reader(id)?
            .read_to_end(&mut output)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidData {
                    StoreError::Authentication
                } else {
                    error.into()
                }
            })?;
        Ok(output)
    }

    /// İndeksteki düz metin uzunluğunu bayt cinsinden verir.
    pub fn size(&self, id: &str) -> Result<u64, StoreError> {
        require_id(id)?;
        let size: i64 = self
            .lock()?
            .query_row("SELECT size FROM files WHERE file_id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or(StoreError::NotFound)?;
        u64::try_from(size).map_err(|_| StoreError::InvalidRecord)
    }

    /// Önce sarılı veri anahtarını ve WAL'ı, ardından şifreli dosyayı siler.
    pub fn delete(&self, id: &str) -> Result<bool, StoreError> {
        require_id(id)?;
        let conn = self.lock()?;
        let existed = conn.execute("DELETE FROM files WHERE file_id = ?1", [id])? != 0;
        crate::checkpoint(&conn);
        match fs::remove_file(self.blobs.join(id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        match fs::remove_file(self.blobs.join(format!("{id}.partial"))) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(existed)
    }
}

/// Doğrulanan parçaları sırayla çözen okuyucu; hata sonrası okumalar da hata verir.
pub struct FileReader {
    file: File,
    cipher: XChaCha20Poly1305,
    aad: Vec<u8>,
    remaining: u64,
    counter: u64,
    buffer: Zeroizing<Vec<u8>>,
    position: usize,
    done: bool,
    failed: Option<io::ErrorKind>,
}

impl FileReader {
    fn next_chunk(&mut self) -> io::Result<()> {
        let len = self.remaining.min(CHUNK as u64) as usize;
        let last = self.remaining <= CHUNK as u64;
        let mut encrypted = vec![0; len + TAG];
        self.file.read_exact(&mut encrypted).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                invalid_data()
            } else {
                error
            }
        })?;
        let plaintext = self
            .cipher
            .decrypt(
                &nonce(self.counter, last).into(),
                Payload {
                    msg: &encrypted,
                    aad: &self.aad,
                },
            )
            .map_err(|_| invalid_data())?;
        let plaintext = Zeroizing::new(plaintext);
        if last {
            let mut trailing = [0];
            if fill(&mut self.file, &mut trailing)? != 0 {
                return Err(invalid_data());
            }
            self.done = true;
        }
        self.remaining -= len as u64;
        self.counter = self.counter.checked_add(1).ok_or_else(invalid_data)?;
        self.buffer = plaintext;
        self.position = 0;
        Ok(())
    }
}

impl Read for FileReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if let Some(kind) = self.failed {
            return Err(io::Error::from(kind));
        }
        if output.is_empty() {
            return Ok(0);
        }
        if self.position == self.buffer.len() {
            if self.done {
                return Ok(0);
            }
            if let Err(error) = self.next_chunk() {
                self.failed = Some(error.kind());
                return Err(error);
            }
        }
        let len = output.len().min(self.buffer.len() - self.position);
        output[..len].copy_from_slice(&self.buffer[self.position..self.position + len]);
        self.position += len;
        Ok(len)
    }
}

fn nonce(counter: u64, last: bool) -> [u8; 24] {
    let mut nonce = [0; 24];
    nonce[15..23].copy_from_slice(&counter.to_be_bytes());
    nonce[23] = u8::from(last);
    nonce
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn require_id(id: &str) -> Result<(), StoreError> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(StoreError::NotFound)
    }
}

fn invalid_data() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Şifreli dosya doğrulanamadı.")
}

fn fill(reader: &mut impl Read, mut output: &mut [u8]) -> io::Result<usize> {
    let mut count = 0;
    while !output.is_empty() {
        match reader.read(output) {
            Ok(0) => break,
            Ok(len) => {
                count += len;
                output = &mut output[len..];
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}

#[cfg(test)]
mod clinic_key_tests {
    use super::*;

    #[test]
    fn clinic_database_marks_existing_encrypted_data() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("clinic.sqlite3"), b"synthetic").unwrap();
        let result = FileStore::open_with(dir.path(), |_, exists| {
            assert!(exists);
            Err(StoreError::MissingKey)
        });
        assert!(matches!(result, Err(StoreError::MissingKey)));
    }
}
