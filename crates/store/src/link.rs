//! Telefon kimliği, eşleşmiş cihazlar ve devam ettirilebilir yüklemeler.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::Path,
};

use naso_contracts::{MediaKind, ViewLabel};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zeroize::Zeroizing;

use crate::{StoreError, crypto::RecordCipher, keys};

const SCHEMA_VERSION: u32 = 1;
const KEY_CHECK: &[u8] = b"NasoFrame link store v1";
const CHECK_AAD: &[u8] = b"nasoframe/link/v1/key/1";

/// Yerel HTTPS sunucusunun kalıcı kimliği ve TLS malzemesi.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkServerIdentity {
    /// Sunucunun 32 onaltılık karakterden oluşan kimliği.
    pub server_id: String,
    /// DER biçimindeki sertifika.
    pub cert_der: Vec<u8>,
    /// DER biçimindeki özel anahtar; diskte yalnız şifreli tutulur.
    pub key_der: Vec<u8>,
}

impl std::fmt::Debug for LinkServerIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkServerIdentity")
            .field("server_id", &self.server_id)
            .field("cert_der", &self.cert_der)
            .field("key_der", &"[gizli]")
            .finish()
    }
}

/// Eşleşen cihazın türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    /// Telefon; yalnız yükleme yapar.
    #[default]
    Phone,
    /// İkinci klinik bilgisayarı.
    Seat,
}

/// Eşleşen cihazın işletim sistemi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicePlatform {
    /// Apple iOS.
    Ios,
    /// Android.
    Android,
    /// Microsoft Windows.
    Windows,
    /// Apple macOS.
    Macos,
}

/// Masaüstü onayının durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    /// Personel onayı bekleniyor.
    Pending,
    /// Cihaz onaylanmış.
    Active,
}

/// Şifreli cihaz kaydı; ham erişim belirteci içermez.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkDevice {
    /// Cihazın 32 onaltılık karakterden oluşan kimliği.
    pub id: String,
    /// En çok 64 karakterlik cihaz adı.
    pub name: String,
    /// Cihazın işletim sistemi.
    pub platform: DevicePlatform,
    /// Cihazın türü; eski kayıtlar telefon kabul edilir.
    #[serde(default)]
    pub kind: DeviceKind,
    /// Erişim belirtecinin SHA-256 özeti.
    pub token_hash: [u8; 32],
    /// Cihazın onay durumu.
    pub state: DeviceState,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: u64,
    /// Son görülme zamanı, Unix saniyesi.
    pub last_seen_at: u64,
}

/// Devam ettirilebilir yüklemenin durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadState {
    /// Parçaları alınan yükleme.
    Active,
    /// Tamamlanmış, henüz bir işe bağlanmamış yükleme.
    Complete,
    /// Başarısız yükleme; ayrılmış kotaya katılmaz.
    Failed,
    /// Dosyası bir işe bağlanmış yükleme; kotaya ve süre temizliğine girmez.
    Bound,
}

/// Şifreli yükleme kaydı; dosya içerikleri dosya deposunda tutulur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkUpload {
    /// Yüklemenin 32 onaltılık karakterden oluşan kimliği.
    pub id: String,
    /// Yüklemeyi açan cihazın kimliği.
    pub device_id: String,
    /// Telefonun en çok 64 karakterlik çekim kimliği.
    pub capture_id: String,
    /// Sözleşmedeki ortam türü.
    pub kind: MediaKind,
    /// Sözleşmedeki isteğe bağlı çekim görünümü.
    pub view: Option<ViewLabel>,
    /// Ayrılan toplam dosya boyutu, bayt.
    pub size: u64,
    /// Tam dosyanın SHA-256 özeti.
    pub sha256: [u8; 32],
    /// Kalıcı olarak alınan bayt sayısı; boyutu aşamaz.
    pub offset: u64,
    /// Sırayla birleştirilecek şifreli parça dosyalarının kimlikleri.
    pub chunk_file_ids: Vec<String>,
    /// Dosya yazımından önce kalıcı kaydedilen, henüz sahiplenilmemiş kimlikler.
    #[serde(default)]
    pub pending_file_ids: Vec<String>,
    /// Yükleme durumu.
    pub state: UploadState,
    /// Tamamlanan dosyanın dosya deposundaki isteğe bağlı kimliği.
    pub file_id: Option<String>,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: u64,
    /// Son güncelleme zamanı, Unix saniyesi.
    pub updated_at: u64,
}

/// Tek süreç kilitli, yedeklere alınmayan şifreli telefon bağlantısı deposu.
///
/// Yalnız satır kimlikleri açıktır. Listeleme kimlik sırasındadır; token, devam
/// ettirme ve kota sorguları tüm ilgili kayıtları çözerek doğrular (doğrusal maliyet).
/// İş ve dosya deposuyla aynı dizin anahtarını kullanır, ayrı `link.sqlite3`
/// ve `link.lock` dosyalarında yaşar. Kota ayırma ve cihaz iptaliyle ilgili
/// çok adımlı işlemleri çağıran taraf kendi uygulama kilidiyle sıralamalıdır.
pub struct LinkStore {
    conn: Connection,
    cipher: RecordCipher,
    _lock: File,
}

impl LinkStore {
    /// Dizini ve şemayı oluşturur; işletim sistemi anahtar deposuyla açar.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with(directory.as_ref(), keys::load_key)
    }

    /// Depoyu verilen anahtarla açar; mevcut depoda anahtarı doğrular.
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
            .open(directory.join("link.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::InUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let path = directory.join("link.sqlite3");
        let exists = path.try_exists()?;
        let key = load_key(
            &directory,
            exists
                || directory.join("jobs.sqlite3").try_exists()?
                || directory.join("clinic.sqlite3").try_exists()?
                || directory.join("files.sqlite3").try_exists()?,
        )?;
        let cipher = RecordCipher::new(&key);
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
            SCHEMA_VERSION => {}
            0 => {
                let tx = conn.transaction()?;
                let has_schema: bool =
                    tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
                        row.get(0)
                    })?;
                if has_schema {
                    return Err(StoreError::InvalidRecord);
                }
                tx.execute_batch(include_str!("../migrations/link_0001.sql"))?;
                tx.execute(
                    "INSERT INTO store_metadata VALUES (1, ?1)",
                    [cipher.seal_aad(CHECK_AAD, KEY_CHECK)?],
                )?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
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
            conn,
            cipher,
            _lock: lock,
        })
    }

    /// Tek sunucu kimliğini okur; henüz oluşturulmamışsa boş döner.
    pub fn server_identity(&self) -> Result<Option<LinkServerIdentity>, StoreError> {
        self.get("identity")
    }

    /// Sunucu kimliğini atomik olarak oluşturur veya değiştirir.
    pub fn set_server_identity(&self, identity: &LinkServerIdentity) -> Result<(), StoreError> {
        let payload = self.encode(identity)?;
        self.conn.execute(
            "INSERT INTO server_identity (id, payload) VALUES ('identity', ?1) \
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
            [payload],
        )?;
        Ok(())
    }

    /// Yeni cihaz ekler; aynı kimlik varsa hata döner.
    pub fn insert_device(&self, device: &LinkDevice) -> Result<(), StoreError> {
        self.insert(device)
    }

    /// Cihazı kimliğiyle getirir ve şifreli içeriğini doğrular.
    pub fn device(&self, id: &str) -> Result<Option<LinkDevice>, StoreError> {
        validate_id(id)?;
        self.get(id)
    }

    /// Belirteç özetiyle cihazı bulur; özet düz sütunda saklanmaz.
    pub fn find_device_by_token_hash(
        &self,
        token_hash: &[u8; 32],
    ) -> Result<Option<LinkDevice>, StoreError> {
        Ok(self
            .devices()?
            .into_iter()
            .find(|device| &device.token_hash == token_hash))
    }

    /// Tüm cihazları kimlik sırasıyla listeler.
    pub fn devices(&self) -> Result<Vec<LinkDevice>, StoreError> {
        self.list()
    }

    /// Var olan cihazın tüm alanlarını değiştirir; yoksa `NotFound` döner.
    pub fn update_device(&self, device: &LinkDevice) -> Result<(), StoreError> {
        self.update(device)
    }

    /// Yalnız cihaz kaydını siler; yüklemeleri ve parça dosyalarını çağıran temizler.
    pub fn delete_device(&self, id: &str) -> Result<bool, StoreError> {
        validate_id(id)?;
        self.delete::<LinkDevice>(id)
    }

    /// Yeni yükleme ekler; aynı kimlik varsa hata döner.
    pub fn insert_upload(&self, upload: &LinkUpload) -> Result<(), StoreError> {
        self.insert(upload)
    }

    /// Yüklemeyi kimliğiyle getirir ve şifreli içeriğini doğrular.
    pub fn upload(&self, id: &str) -> Result<Option<LinkUpload>, StoreError> {
        validate_id(id)?;
        self.get(id)
    }

    /// Devam ettirme anahtarıyla yüklemeyi bulur; tür ve görünümü çağıran karşılaştırır.
    pub fn find_upload(
        &self,
        device_id: &str,
        capture_id: &str,
        sha256: &[u8; 32],
        size: u64,
    ) -> Result<Option<LinkUpload>, StoreError> {
        validate_id(device_id)?;
        validate_label(capture_id)?;
        Ok(self.uploads()?.into_iter().find(|upload| {
            upload.device_id == device_id
                && upload.capture_id == capture_id
                && &upload.sha256 == sha256
                && upload.size == size
        }))
    }

    /// Tüm yüklemeleri kimlik sırasıyla listeler.
    pub fn uploads(&self) -> Result<Vec<LinkUpload>, StoreError> {
        self.list()
    }

    /// Bir cihazın tüm durumlarda bulunan yüklemelerini listeler.
    pub fn device_uploads(&self, device_id: &str) -> Result<Vec<LinkUpload>, StoreError> {
        validate_id(device_id)?;
        Ok(self
            .uploads()?
            .into_iter()
            .filter(|upload| upload.device_id == device_id)
            .collect())
    }

    /// Var olan yüklemeyi değiştirir; yoksa `NotFound` döner.
    pub fn update_upload(&self, upload: &LinkUpload) -> Result<(), StoreError> {
        self.update(upload)
    }

    /// Yükleme kaydını siler; dosya deposundaki parçaları çağıran temizler.
    pub fn delete_upload(&self, id: &str) -> Result<bool, StoreError> {
        validate_id(id)?;
        self.delete::<LinkUpload>(id)
    }

    /// Yarım ve işe bağlanmamış tamamlanmış yüklemelerin toplam ayrılmış baytını verir;
    /// taşmayı reddeder.
    pub fn reserved_bytes(&self) -> Result<u64, StoreError> {
        self.uploads()?
            .into_iter()
            .filter(|upload| matches!(upload.state, UploadState::Active | UploadState::Complete))
            .try_fold(0_u64, |total, upload| {
                total
                    .checked_add(upload.size)
                    .ok_or(StoreError::InvalidRecord)
            })
    }

    fn encode<T: Record>(&self, record: &T) -> Result<Vec<u8>, StoreError> {
        record.validate()?;
        let plaintext = Zeroizing::new(serde_json::to_vec(record)?);
        self.cipher.seal_aad(&aad::<T>(record.id()), &plaintext)
    }

    fn decode<T: Record>(&self, id: &str, payload: &[u8]) -> Result<T, StoreError> {
        let plaintext = Zeroizing::new(self.cipher.open_aad(&aad::<T>(id), payload)?);
        let record: T = serde_json::from_slice(&plaintext)?;
        record.validate()?;
        if record.id() != id {
            return Err(StoreError::InvalidRecord);
        }
        Ok(record)
    }

    fn get<T: Record>(&self, id: &str) -> Result<Option<T>, StoreError> {
        let payload: Option<Vec<u8>> = self
            .conn
            .query_row(
                &format!("SELECT payload FROM {} WHERE id = ?1", T::TABLE),
                [id],
                |row| row.get(0),
            )
            .optional()?;
        payload.map(|bytes| self.decode(id, &bytes)).transpose()
    }

    fn list<T: Record>(&self) -> Result<Vec<T>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT id, payload FROM {} ORDER BY id", T::TABLE))?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        rows.map(|row| {
            let (id, payload) = row?;
            self.decode(&id, &payload)
        })
        .collect()
    }

    fn insert<T: Record>(&self, record: &T) -> Result<(), StoreError> {
        let payload = self.encode(record)?;
        self.conn.execute(
            &format!("INSERT INTO {} (id, payload) VALUES (?1, ?2)", T::TABLE),
            params![record.id(), payload],
        )?;
        Ok(())
    }

    fn update<T: Record>(&self, record: &T) -> Result<(), StoreError> {
        let payload = self.encode(record)?;
        let changed = self.conn.execute(
            &format!("UPDATE {} SET payload = ?2 WHERE id = ?1", T::TABLE),
            params![record.id(), payload],
        )?;
        if changed != 1 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    fn delete<T: Record>(&self, id: &str) -> Result<bool, StoreError> {
        let changed = self
            .conn
            .execute(&format!("DELETE FROM {} WHERE id = ?1", T::TABLE), [id])?;
        crate::checkpoint(&self.conn);
        Ok(changed != 0)
    }
}

// Tablo ve AAD tür adları yalnız bu modüldeki kapalı uygulamalardan gelir.
trait Record: Serialize + DeserializeOwned {
    const TABLE: &'static str;
    const KIND: &'static str;
    fn id(&self) -> &str;
    fn validate(&self) -> Result<(), StoreError>;
}

fn aad<T: Record>(id: &str) -> Vec<u8> {
    format!("nasoframe/link/v1/{}/{id}", T::KIND).into_bytes()
}

fn validate_id(id: &str) -> Result<(), StoreError> {
    if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<(), StoreError> {
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

impl Record for LinkServerIdentity {
    const TABLE: &'static str = "server_identity";
    const KIND: &'static str = "server";
    fn id(&self) -> &str {
        "identity"
    }
    fn validate(&self) -> Result<(), StoreError> {
        validate_id(&self.server_id)?;
        if self.cert_der.is_empty() || self.key_der.is_empty() {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl Record for LinkDevice {
    const TABLE: &'static str = "devices";
    const KIND: &'static str = "device";
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self) -> Result<(), StoreError> {
        validate_id(&self.id)?;
        validate_label(&self.name)
    }
}

impl Record for LinkUpload {
    const TABLE: &'static str = "uploads";
    const KIND: &'static str = "upload";
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self) -> Result<(), StoreError> {
        validate_id(&self.id)?;
        validate_id(&self.device_id)?;
        validate_label(&self.capture_id)?;
        if self.offset > self.size {
            return Err(StoreError::InvalidRecord);
        }
        for id in self.chunk_file_ids.iter().chain(&self.pending_file_ids) {
            validate_id(id)?;
        }
        if let Some(id) = &self.file_id {
            validate_id(id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111111111111111111111111111";

    #[test]
    fn authenticated_payload_still_requires_matching_id_and_valid_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(dir.path(), &[71; 32]).unwrap();
        let valid = LinkDevice {
            id: ID.into(),
            name: "sentetik".into(),
            platform: DevicePlatform::Ios,
            kind: DeviceKind::Phone,
            token_hash: [1; 32],
            state: DeviceState::Active,
            created_at: 1,
            last_seen_at: 2,
        };
        let mut wrong_id = valid.clone();
        wrong_id.id = "22222222222222222222222222222222".into();
        let mut wrong_name = valid;
        wrong_name.name = "ğ".repeat(65);
        for record in [wrong_id, wrong_name] {
            let payload = store
                .cipher
                .seal_aad(
                    &aad::<LinkDevice>(ID),
                    &serde_json::to_vec(&record).unwrap(),
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT OR REPLACE INTO devices (id, payload) VALUES (?1, ?2)",
                    params![ID, payload],
                )
                .unwrap();
            assert!(matches!(store.device(ID), Err(StoreError::InvalidRecord)));
            assert!(matches!(
                store.find_device_by_token_hash(&[1; 32]),
                Err(StoreError::InvalidRecord)
            ));
        }
        let record = LinkUpload {
            id: ID.into(),
            device_id: ID.into(),
            capture_id: "sentetik".into(),
            kind: MediaKind::Photo,
            view: Some(ViewLabel::Front),
            size: 1,
            sha256: [2; 32],
            offset: 2,
            chunk_file_ids: vec![],
            pending_file_ids: Vec::new(),
            state: UploadState::Active,
            file_id: None,
            created_at: 1,
            updated_at: 2,
        };
        let payload = store
            .cipher
            .seal_aad(
                &aad::<LinkUpload>(ID),
                &serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO uploads (id, payload) VALUES (?1, ?2)",
                params![ID, payload],
            )
            .unwrap();
        assert!(matches!(store.upload(ID), Err(StoreError::InvalidRecord)));
        assert!(matches!(
            store.reserved_bytes(),
            Err(StoreError::InvalidRecord)
        ));
    }

    #[test]
    fn bound_uploads_leave_the_reserved_quota() {
        let dir = tempfile::tempdir().unwrap();
        let store = LinkStore::open_with_key(dir.path(), &[71; 32]).unwrap();
        let mut record = LinkUpload {
            id: ID.into(),
            device_id: ID.into(),
            capture_id: "sentetik".into(),
            kind: MediaKind::Photo,
            view: None,
            size: 5,
            sha256: [3; 32],
            offset: 5,
            chunk_file_ids: vec![],
            pending_file_ids: Vec::new(),
            state: UploadState::Complete,
            file_id: Some(ID.into()),
            created_at: 1,
            updated_at: 2,
        };
        store.insert_upload(&record).unwrap();
        let mut legacy = serde_json::to_value(&record).unwrap();
        legacy.as_object_mut().unwrap().remove("pending_file_ids");
        let decoded: LinkUpload = serde_json::from_value(legacy).unwrap();
        assert!(decoded.pending_file_ids.is_empty());
        assert_eq!(store.reserved_bytes().unwrap(), 5);
        record.state = UploadState::Bound;
        store.update_upload(&record).unwrap();
        assert_eq!(store.reserved_bytes().unwrap(), 0);
        assert_eq!(store.upload(ID).unwrap(), Some(record));
    }

    #[test]
    fn key_loader_is_told_about_all_existing_databases() {
        for name in [
            None,
            Some("jobs.sqlite3"),
            Some("clinic.sqlite3"),
            Some("files.sqlite3"),
            Some("link.sqlite3"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            if let Some(name) = name {
                fs::write(dir.path().join(name), []).unwrap();
            }
            let result = LinkStore::open_with(dir.path(), |_, exists| {
                assert_eq!(exists, name.is_some());
                Err(StoreError::MissingKey)
            });
            assert!(matches!(result, Err(StoreError::MissingKey)));
        }
    }
}
