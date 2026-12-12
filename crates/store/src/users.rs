//! Ayrı anahtarlı yerel kullanıcı deposu; yedekleme kapsamına girmez.

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions, TryLockError},
    path::Path,
    sync::{Mutex, MutexGuard},
};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::{StoreError, crypto::RecordCipher, keys};

const VERSION: u32 = 1;
const CHECK_AAD: &[u8] = b"nasoframe/users/v1/key/1";
const KEY_CHECK: &[u8] = b"NasoFrame users store v1";

/// Şifreli kullanıcı kaydı; parola, ikinci faktör ve kilit bilgileri düz sütun değildir.
#[derive(Clone, Serialize, Deserialize)]
pub struct UserRecord {
    /// Kayıt biçiminin sürümü; şu anda 1.
    pub schema_version: u32,
    /// Rastgele 32 onaltılık karakterli kullanıcı kimliği.
    pub id: String,
    /// Görünen kullanıcı adı; benzersizlik [`normalize_username`] biçimi üzerindedir.
    pub username: String,
    /// Arayüzde gösterilen ad.
    pub display_name: String,
    /// `admin`, `doctor` veya `assistant` rolü.
    pub role: String,
    /// Argon2id PHC parola özeti.
    pub password_hash: String,
    /// Ham TOTP sırrı; diskte yalnız şifreli kaydın içindedir.
    pub totp_secret: Option<Vec<u8>>,
    /// TOTP onayı tamamlanmışsa doğru.
    pub totp_enabled: bool,
    /// Kullanılmamış kurtarma kodlarının özetleri.
    pub recovery_hashes: Vec<String>,
    /// Tekrar kullanımını önleyen son kabul edilmiş TOTP adımı.
    pub last_totp_step: Option<u64>,
    /// Girişi kapatılan hesap için doğru.
    pub disabled: bool,
    /// Ardışık hatalı giriş sayısı.
    pub failed_attempts: u32,
    /// Kalıcı kilidin biteceği Unix saniyesi; kilit yokken sıfır.
    pub lock_until: i64,
    /// Artan kilit süresinin basamağı.
    pub lock_level: u32,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: i64,
    /// Son değişiklik zamanı, Unix saniyesi.
    pub updated_at: i64,
}

impl std::fmt::Debug for UserRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserRecord")
            .field("id", &self.id)
            .field("role", &self.role)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl Drop for UserRecord {
    fn drop(&mut self) {
        self.password_hash.zeroize();
        if let Some(secret) = &mut self.totp_secret {
            secret.zeroize();
        }
        self.recovery_hashes.zeroize();
    }
}

/// Kullanıcı adını kırpar ve küçük harfe dönüştürür; boş/kontrol adını reddeder.
///
/// Türkçe i harfleri (İ, I, ı, i) tek harf sayılır: "İbrahim", "IBRAHIM" ve
/// "ıbrahim" aynı addır. Bunun dışında Unicode uyumluluk normalizasyonu
/// uygulanmaz; görsel olarak benzer harfler ayrı addır.
pub fn normalize_username(username: &str) -> Result<String, StoreError> {
    let lowercase = username.trim().replace(['İ', 'I', 'ı'], "i").to_lowercase();
    // Ayrışık yazılmış İ (I + U+0307) i üzerinde birleşik nokta bırakır.
    let mut normalized = String::with_capacity(lowercase.len());
    for character in lowercase.chars() {
        if character != '\u{307}' || !normalized.ends_with('i') {
            normalized.push(character);
        }
    }
    if normalized.is_empty()
        || normalized.chars().count() > 64
        || normalized.chars().any(char::is_control)
    {
        return Err(StoreError::InvalidRecord);
    }
    Ok(normalized)
}

/// `users.sqlite3`, `users.lock` ve bağımsız işletim sistemi anahtarına sahip depo.
///
/// `users-key/` dizini anahtar deposunda ayrı hesap ad alanı sağlar; anahtar dosyaya
/// yazılmaz. Yalnız kimlik ve anahtarlı ad özeti açık saklanır. İç mutex ve SQLite
/// işlemi, [`Self::modify`] kapanışını da kapsayarak ilk admin gibi işlemleri sıralar.
pub struct UserStore {
    conn: Mutex<Connection>,
    cipher: RecordCipher,
    index_key: Zeroizing<[u8; 32]>,
    _lock: File,
}

impl UserStore {
    /// Depoyu bağımsız işletim sistemi anahtar deposu kaydıyla açar.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }

    /// Depoyu verilen anahtarla açar; sentetik testlerde işletim sistemi deposu gerekmez.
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
            .open(directory.join("users.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let key_directory = directory.join("users-key");
        fs::create_dir_all(&key_directory)?;
        let key_directory = key_directory.canonicalize()?;
        let path = directory.join("users.sqlite3");
        let exists = path.try_exists()?;
        let key = load_key(&key_directory, exists)?;
        let cipher = RecordCipher::new(&key);
        let index_key = Zeroizing::new(keyed_digest(&key, b"nasoframe/users/v1/name-index-key"));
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
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            VERSION => {}
            0 => {
                let tx = conn.transaction()?;
                let has_schema: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
                        row.get(0)
                    })?;
                if has_schema {
                    return Err(StoreError::InvalidRecord);
                }
                tx.execute_batch(
                    "CREATE TABLE store_metadata (id INTEGER PRIMARY KEY CHECK (id = 1), key_check BLOB NOT NULL) STRICT;
                     CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL CHECK (length(id) = 32), username_hash BLOB UNIQUE NOT NULL CHECK (length(username_hash) = 32), payload BLOB NOT NULL) STRICT;",
                )?;
                tx.execute(
                    "INSERT INTO store_metadata VALUES (1, ?1)",
                    [cipher.seal_aad(CHECK_AAD, KEY_CHECK)?],
                )?;
                tx.pragma_update(None, "user_version", VERSION)?;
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
        Ok(Self {
            conn: Mutex::new(conn),
            cipher,
            index_key,
            _lock: lock,
        })
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::InvalidRecord)
    }

    /// Kayıt sayısını, devre dışı hesaplar dahil verir.
    pub fn count(&self) -> Result<u64, StoreError> {
        let count: i64 = self
            .connection()?
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
        u64::try_from(count).map_err(|_| StoreError::InvalidRecord)
    }

    /// Kimliğin kaydını okur; şifreli içerik ile kimlik ve ad özetini doğrular.
    pub fn get(&self, id: &str) -> Result<Option<UserRecord>, StoreError> {
        validate_id(id)?;
        Ok(self.list()?.into_iter().find(|record| record.id == id))
    }

    /// Normalize edilmiş kullanıcı adıyla kaydı arar.
    pub fn find_by_username(&self, username: &str) -> Result<Option<UserRecord>, StoreError> {
        let name = normalize_username(username)?;
        Ok(self.list()?.into_iter().find(|record| {
            // Okuma sırasında kayıtlar zaten doğrulanmıştır.
            normalize_username(&record.username).is_ok_and(|stored| stored == name)
        }))
    }

    /// Tüm kayıtları kimlik sırasıyla doğrulayarak döndürür.
    pub fn list(&self) -> Result<Vec<UserRecord>, StoreError> {
        let conn = self.connection()?;
        self.read_records(&conn)
    }

    /// Yeni kayıt ekler; yinelenen kimlik veya normalize edilmiş ad reddedilir.
    pub fn insert(&self, record: &UserRecord) -> Result<(), StoreError> {
        self.modify(|records| {
            if records.iter().any(|existing| existing.id == record.id) {
                return Err(StoreError::InvalidRecord);
            }
            records.push(record.clone());
            Ok(())
        })
    }

    /// Mevcut kaydı tüm alanlarıyla değiştirir; yoksa `NotFound` döner.
    pub fn update(&self, record: &UserRecord) -> Result<(), StoreError> {
        self.modify(|records| {
            let existing = records
                .iter_mut()
                .find(|existing| existing.id == record.id)
                .ok_or(StoreError::NotFound)?;
            *existing = record.clone();
            Ok(())
        })
    }

    /// Kaydı siler; bulunmadığında yanlış döner.
    pub fn delete(&self, id: &str) -> Result<bool, StoreError> {
        validate_id(id)?;
        self.modify(|records| {
            let before = records.len();
            records.retain(|record| record.id != id);
            Ok(records.len() != before)
        })
    }

    /// Tüm kullanıcılar üzerinde tek, atomik değişiklik uygular; hata durumunda geri alır.
    ///
    /// Kapanış çalışırken depo kilitlidir; kapanış aynı depoya yeniden girmemelidir.
    /// İlk admin kontrolü ve son admin korunması bu kapanış içinde yapılabilir.
    /// Kapanışın hata türü `StoreError` dönüşümünü desteklemelidir. İşlenmesi gereken
    /// hatalı giriş sayaçlarında kapanış `Ok(Err(...))` döndürerek değişikliği saklayabilir.
    pub fn modify<R, E>(
        &self,
        change: impl FnOnce(&mut Vec<UserRecord>) -> Result<R, E>,
    ) -> Result<R, E>
    where
        E: From<StoreError>,
    {
        let mut conn = self.connection().map_err(E::from)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)
            .map_err(E::from)?;
        let mut records = self.read_records(&tx).map_err(E::from)?;
        let result = change(&mut records)?;
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for record in &records {
            validate_record(record).map_err(E::from)?;
            if !ids.insert(&record.id)
                || !names.insert(normalize_username(&record.username).map_err(E::from)?)
            {
                return Err(E::from(StoreError::InvalidRecord));
            }
        }
        tx.execute("DELETE FROM users", [])
            .map_err(StoreError::from)
            .map_err(E::from)?;
        for record in &records {
            let plaintext = Zeroizing::new(
                serde_json::to_vec(record)
                    .map_err(StoreError::from)
                    .map_err(E::from)?,
            );
            let payload = self
                .cipher
                .seal_aad(&aad(&record.id), &plaintext)
                .map_err(E::from)?;
            let name = normalize_username(&record.username).map_err(E::from)?;
            let hash = keyed_digest(&self.index_key, name.as_bytes());
            tx.execute(
                "INSERT INTO users (id, username_hash, payload) VALUES (?1, ?2, ?3)",
                params![record.id, hash.as_slice(), payload],
            )
            .map_err(StoreError::from)
            .map_err(E::from)?;
        }
        tx.commit().map_err(StoreError::from).map_err(E::from)?;
        crate::checkpoint(&conn);
        Ok(result)
    }

    fn read_records(&self, conn: &Connection) -> Result<Vec<UserRecord>, StoreError> {
        let mut statement =
            conn.prepare("SELECT id, username_hash, payload FROM users ORDER BY id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (id, hash, payload) = row?;
            let plaintext = Zeroizing::new(self.cipher.open_aad(&aad(&id), &payload)?);
            let record: UserRecord = serde_json::from_slice(&plaintext)?;
            validate_record(&record)?;
            let name = normalize_username(&record.username)?;
            if record.id != id || hash != keyed_digest(&self.index_key, name.as_bytes()) {
                return Err(StoreError::InvalidRecord);
            }
            Ok(record)
        })
        .collect()
    }
}

fn aad(id: &str) -> Vec<u8> {
    format!("nasoframe/users/v1/user/{id}").into_bytes()
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_record(record: &UserRecord) -> Result<(), StoreError> {
    validate_id(&record.id)?;
    normalize_username(&record.username)?;
    if record.schema_version != VERSION
        || !matches!(record.role.as_str(), "admin" | "doctor" | "assistant")
        || record.display_name.trim().is_empty()
        || record.display_name.chars().count() > 128
        || record.display_name.chars().any(char::is_control)
        || record.password_hash.is_empty()
        || (record.totp_enabled && record.totp_secret.as_ref().is_none_or(Vec::is_empty))
        || record.recovery_hashes.len() > 8
    {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

// HMAC-SHA256, sabit 32 bayt anahtar. Ayrı türetilmiş anahtar ad indeksini ayırır.
fn keyed_digest(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut inner_pad = Zeroizing::new([0x36_u8; 64]);
    let mut outer_pad = Zeroizing::new([0x5c_u8; 64]);
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(&inner_pad[..]);
    inner.update(message);
    let inner_hash = Zeroizing::new(<[u8; 32]>::from(inner.finalize()));
    let mut outer = Sha256::new();
    outer.update(&outer_pad[..]);
    outer.update(&inner_hash[..]);
    outer.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, username: &str) -> UserRecord {
        UserRecord {
            schema_version: 1,
            id: id.into(),
            username: username.into(),
            display_name: "Sentetik Kullanıcı".into(),
            role: "admin".into(),
            password_hash: "sentetik-parola-ozeti".into(),
            totp_secret: Some(vec![42; 20]),
            totp_enabled: true,
            recovery_hashes: vec!["sentetik-kurtarma-ozeti".into()],
            last_totp_step: Some(123),
            disabled: false,
            failed_attempts: 5,
            lock_until: 180,
            lock_level: 2,
            created_at: 1,
            updated_at: 120,
        }
    }

    const ID: &str = "11111111111111111111111111111111";
    const SECOND: &str = "22222222222222222222222222222222";

    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        // İlk RFC 4231 vektörünün 20 bayt anahtarı sıfırlarla 32 bayta uzatılır;
        // HMAC blok dolgusu nedeniyle sonuç aynı kalır.
        let mut key = [0_u8; 32];
        key[..20].fill(0x0b);
        assert_eq!(
            keyed_digest(&key, b"Hi There"),
            [
                0xb0, 0x34, 0x4c, 0x61, 0xd8, 0xdb, 0x38, 0x53, 0x5c, 0xa8, 0xaf, 0xce, 0xaf, 0x0b,
                0xf1, 0x2b, 0x88, 0x1d, 0xc2, 0x00, 0xc9, 0x83, 0x3d, 0xa7, 0x26, 0xe9, 0x37, 0x6c,
                0x2e, 0x32, 0xcf, 0xf7,
            ]
        );
    }

    #[test]
    fn encrypted_crud_unique_names_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        assert_eq!(store.count().unwrap(), 0);
        let mut user = record(ID, " Alice ");
        store.insert(&user).unwrap();
        assert!(store.insert(&record(SECOND, "ALICE")).is_err());
        assert_eq!(store.find_by_username("alice").unwrap().unwrap().id, ID);
        user.display_name = "Yeni Ad".into();
        store.update(&user).unwrap();
        let conn = store.connection().unwrap();
        let payload: Vec<u8> = conn
            .query_row("SELECT payload FROM users", [], |row| row.get(0))
            .unwrap();
        assert!(!payload.windows(5).any(|window| window == b"Alice"));
        assert!(!format!("{user:?}").contains("sentetik-parola"));
        drop(conn);
        assert!(matches!(
            UserStore::open_with_key(dir.path(), &[42; 32]),
            Err(StoreError::InUse)
        ));
        drop(store);
        assert!(matches!(
            UserStore::open_with_key(dir.path(), &[43; 32]),
            Err(StoreError::Authentication)
        ));
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        let loaded = store.get(ID).unwrap().unwrap();
        assert_eq!(loaded.display_name, "Yeni Ad");
        assert_eq!(loaded.failed_attempts, 5);
        assert_eq!(loaded.lock_until, 180);
        assert_eq!(loaded.last_totp_step, Some(123));
        assert!(store.delete(ID).unwrap());
        assert!(!store.delete(ID).unwrap());
    }

    #[test]
    fn modify_rolls_back_and_authenticates_record_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        store.insert(&record(ID, "alice")).unwrap();
        let result: Result<(), StoreError> = store.modify(|records| {
            records.clear();
            Err(StoreError::InvalidRecord)
        });
        assert!(result.is_err());
        assert_eq!(store.count().unwrap(), 1);
        store
            .connection()
            .unwrap()
            .execute(
                "UPDATE users SET id = ?1 WHERE id = ?2",
                params![SECOND, ID],
            )
            .unwrap();
        assert!(matches!(store.list(), Err(StoreError::Authentication)));
    }

    #[test]
    fn concurrent_first_user_creation_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        let created: usize = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|index| {
                    let store = &store;
                    scope.spawn(move || {
                        store.modify(|users| -> Result<bool, StoreError> {
                            if !users.is_empty() {
                                return Ok(false);
                            }
                            users.push(record(&format!("{index:032x}"), &format!("user{index}")));
                            Ok(true)
                        })
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| usize::from(thread.join().unwrap().unwrap()))
                .sum()
        });
        assert_eq!(created, 1);
        assert_eq!(store.count().unwrap(), 1);
    }

    #[test]
    fn turkish_i_letters_share_one_username() {
        for variant in [
            "İbrahim",
            "ibrahim",
            "IBRAHIM",
            "ıbrahim",
            " İBRAHİM ",
            // Ayrışık yazım: i harfi ve ardından birleşik nokta.
            "I\u{307}brahim",
            "i\u{307}\u{307}brahim",
        ] {
            let name = normalize_username(variant).unwrap();
            assert_eq!(name, "ibrahim", "{variant:?}");
        }
        assert_eq!(normalize_username("ŞÜKRÜ IŞIK").unwrap(), "şükrü işik");
        // Başka harfin üzerindeki birleşik nokta korunur.
        assert_eq!(normalize_username("Z\u{307}").unwrap(), "z\u{307}");

        let dir = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        store.insert(&record(ID, "İbrahim")).unwrap();
        assert!(store.insert(&record(SECOND, "IBRAHIM")).is_err());
        assert_eq!(store.find_by_username("ıbrahim").unwrap().unwrap().id, ID);
    }

    #[test]
    fn username_index_is_keyed_and_validated() {
        let dir = tempfile::tempdir().unwrap();
        let store = UserStore::open_with_key(dir.path(), &[42; 32]).unwrap();
        store.insert(&record(ID, "alice")).unwrap();
        let hash: Vec<u8> = store
            .connection()
            .unwrap()
            .query_row("SELECT username_hash FROM users", [], |row| row.get(0))
            .unwrap();
        assert_ne!(hash, Sha256::digest(b"alice").as_slice());
        store
            .connection()
            .unwrap()
            .execute(
                "UPDATE users SET username_hash = ?1",
                [[0_u8; 32].as_slice()],
            )
            .unwrap();
        assert!(matches!(store.list(), Err(StoreError::InvalidRecord)));
    }
}
