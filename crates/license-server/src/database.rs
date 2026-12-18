use std::{path::Path, sync::Mutex, time::Duration};

use naso_license::{LicenseClaims, LicenseKey, LicenseToken, SigningKey, sign_license};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::{Error, ModelVault};
use naso_contracts::{MODEL_KEYS_SCHEMA_VERSION, PackageIdentity};
use naso_license::{
    ModelKeyGrant, ModelKeysPayload, ModelKeysRequest, ModelKeysResponse, seal_model_keys_response,
};
use zeroize::Zeroizing;

const SCHEMA: &str = "
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS licenses (
    id TEXT PRIMARY KEY,
    key_digest BLOB NOT NULL UNIQUE CHECK(length(key_digest) = 32),
    clinic_name TEXT NOT NULL,
    seats INTEGER NOT NULL CHECK(seats > 0),
    expires_at INTEGER NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0, 1))
);
CREATE TABLE IF NOT EXISTS activations (
    license_id TEXT NOT NULL REFERENCES licenses(id),
    install_public_key TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    active INTEGER NOT NULL CHECK(active IN (0, 1)),
    PRIMARY KEY(license_id, install_public_key)
);
CREATE TABLE IF NOT EXISTS request_receipts (
    signature TEXT PRIMARY KEY,
    expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS model_keys (
 name TEXT NOT NULL, version TEXT NOT NULL, key_id TEXT NOT NULL,
 cipher_sha256 TEXT NOT NULL, wrapped BLOB NOT NULL CHECK(length(wrapped) = 72),
 created_at INTEGER NOT NULL, PRIMARY KEY(name, version)
);
CREATE INDEX IF NOT EXISTS receipts_expiry ON request_receipts(expires_at);
";

/// Anahtarın kendisini içermeyen yönetim özeti.
#[derive(Debug)]
pub struct LicenseSummary {
    /// Rastgele lisans kimliği.
    pub id: String,
    /// Anahtarın SHA-256 özeti, onaltılık metin olarak.
    pub key_digest: String,
    /// Klinik adı.
    pub clinic_name: String,
    /// İzin verilen kurulum sayısı.
    pub seats: u32,
    /// Lisans bitişi, UTC Unix saniyesi.
    pub expires_at: i64,
    /// Yönetici tarafından iptal edilmiş olma durumu.
    pub revoked: bool,
    /// Etkin kurulum sayısı.
    pub active_seats: u32,
}

/// Etkin bir kurulumun yönetim özeti; açık anahtarın kendisini içermez.
#[derive(Debug)]
pub struct Installation {
    /// Kurulum açık anahtarının onaltılık metninin SHA-256 özetinin ilk 16 karakteri.
    pub id: String,
    /// İlk etkinleştirme, UTC Unix saniyesi.
    pub first_seen: i64,
    /// Son etkinleştirme ya da yenileme, UTC Unix saniyesi.
    pub last_seen: i64,
}

fn short_id(public_key: &str) -> String {
    Sha256::digest(public_key.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Koltuk değişikliklerini transaction ile koruyan SQLite deposu.
pub struct Database {
    connection: Mutex<Connection>,
}

#[derive(Clone, Copy)]
pub(crate) enum Operation<'a> {
    Activate(&'a LicenseKey),
    Refresh(&'a str),
    Deactivate(&'a str),
}

pub(crate) struct VerifiedRequest<'a> {
    pub operation: Operation<'a>,
    pub install: &'a str,
    pub signature: &'a str,
    pub timestamp: i64,
    pub now: i64,
}

impl Database {
    /// Veritabanını açar ve yalnız lisans alanları içeren şemayı kurar.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_connection(Connection::open(path)?)
    }

    /// Sentetik testler veya geçici sunucu için bellekte depo açar.
    pub fn in_memory() -> Result<Self, Error> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> Result<Self, Error> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(SCHEMA)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Lisans oluşturur; lisans sırrı yalnız bu dönüş değerinde verilir, depoya yazılmaz.
    pub fn create_license(
        &self,
        clinic: &str,
        seats: u32,
        expires_at: i64,
    ) -> Result<(String, LicenseKey), Error> {
        if clinic.trim().is_empty()
            || clinic.len() > 256
            || clinic.chars().any(char::is_control)
            || seats == 0
            || expires_at <= crate::now()?
        {
            return Err(Error::InvalidInput);
        }
        let key = LicenseKey::generate().map_err(|_| Error::Crypto)?;
        // Ayrı rastgele kimlik: lisans sırrı veya özeti HTTP kimliği olarak kullanılmaz.
        let id = SigningKey::generate()
            .map_err(|_| Error::Crypto)?
            .public_key_hex();
        self.connection.lock().map_err(|_| Error::Storage)?.execute(
            "INSERT INTO licenses(id, key_digest, clinic_name, seats, expires_at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![id, key.sha256_digest().as_slice(), clinic.trim(), seats, expires_at],
        )?;
        Ok((id, key))
    }

    /// Lisansı kalıcı olarak iptal eder; kimlik yoksa `false` döner.
    pub fn revoke(&self, id: &str) -> Result<bool, Error> {
        let count = self
            .connection
            .lock()
            .map_err(|_| Error::Storage)?
            .execute("UPDATE licenses SET revoked = 1 WHERE id = ?1", [id])?;
        Ok(count != 0)
    }

    /// Lisansları sırları açığa çıkarmadan özetler.
    pub fn list(&self) -> Result<Vec<LicenseSummary>, Error> {
        let connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let mut query = connection.prepare(
            "SELECT id, lower(hex(key_digest)), clinic_name, seats, expires_at, revoked,
             (SELECT count(*) FROM activations a WHERE a.license_id = l.id AND a.active = 1)
             FROM licenses l ORDER BY id",
        )?;
        let rows = query.query_map([], |row| {
            Ok(LicenseSummary {
                id: row.get(0)?,
                key_digest: row.get(1)?,
                clinic_name: row.get(2)?,
                seats: row.get(3)?,
                expires_at: row.get(4)?,
                revoked: row.get(5)?,
                active_seats: row.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Error::from)
    }

    /// Lisansın etkin kurulumlarını ilk görülme sırasıyla verir; lisans yoksa `None` döner.
    pub fn installations(&self, license_id: &str) -> Result<Option<Vec<Installation>>, Error> {
        let connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let known: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM licenses WHERE id = ?1)",
            [license_id],
            |row| row.get(0),
        )?;
        if !known {
            return Ok(None);
        }
        let mut query = connection.prepare(
            "SELECT install_public_key, first_seen, last_seen FROM activations
             WHERE license_id = ?1 AND active = 1 ORDER BY first_seen, install_public_key",
        )?;
        let rows = query.query_map([license_id], |row| {
            Ok(Installation {
                id: short_id(&row.get::<_, String>(0)?),
                first_seen: row.get(1)?,
                last_seen: row.get(2)?,
            })
        })?;
        Ok(Some(rows.collect::<Result<Vec<_>, _>>()?))
    }

    /// Kısa kimliği verilen etkin kurulumu bırakıp koltuğunu boşaltır; eşleşme yoksa
    /// `false` döner.
    ///
    /// Bırakılan kurulum yenileyemez; koltuk varsa lisans anahtarıyla yeniden etkinleşebilir.
    /// Elindeki belirteç, çevrimdışı süresi dolana kadar geçerli kalır.
    pub fn release(&self, license_id: &str, installation_id: &str) -> Result<bool, Error> {
        let connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let mut query = connection.prepare(
            "SELECT install_public_key FROM activations WHERE license_id = ?1 AND active = 1",
        )?;
        let keys = query
            .query_map([license_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let Some(key) = keys.iter().find(|key| short_id(key) == installation_id) else {
            return Ok(false);
        };
        let count = connection.execute(
            "UPDATE activations SET active = 0
             WHERE license_id = ?1 AND install_public_key = ?2 AND active = 1",
            params![license_id, key],
        )?;
        Ok(count != 0)
    }

    /// Paket sürümünü değiştirilemez biçimde, yalnız sarılı CEK ile kaydeder.
    pub fn register_model(
        &self,
        vault: &ModelVault,
        id: &PackageIdentity,
        cek: &Zeroizing<[u8; 32]>,
        now: i64,
    ) -> Result<(), Error> {
        id.validate().map_err(|_| Error::InvalidInput)?;
        let digest = id.cipher_sha256.as_deref().ok_or(Error::InvalidInput)?;
        let wrapped = vault.wrap(id, cek)?;
        let connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let count = connection.execute(
            "INSERT INTO model_keys(name, version, key_id, cipher_sha256, wrapped, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(name, version) DO NOTHING",
            params![id.name, id.version, id.key_id, digest, wrapped, now],
        )?;
        if count == 0 {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Tüm sarılı model anahtarlarını verilen kasayla doğrular; yalnız kayıt sayısını döndürür.
    /// Boş kasada sıfır döner; hiçbir kayıt değiştirilmez veya açık anahtar döndürülmez.
    pub fn verify_model_vault(&self, vault: &ModelVault) -> Result<usize, Error> {
        let connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let mut query = connection.prepare(
            "SELECT name, version, key_id, cipher_sha256, wrapped
             FROM model_keys ORDER BY name, version",
        )?;
        let mut rows = query.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            let id = PackageIdentity {
                name: row.get(0)?,
                version: row.get(1)?,
                key_id: row.get(2)?,
                cipher_sha256: Some(row.get(3)?),
            };
            let wrapped: Vec<u8> = row.get(4)?;
            vault.unwrap(&id, &wrapped)?;
            count += 1;
        }
        Ok(count)
    }

    /// Tüm CEK'leri tek atomik işlemle yeni kasaya taşır ve kayıt sayısını döndürür.
    /// Herhangi bir hata tüm değişiklikleri geri alır; kimlik ve oluşturma zamanı korunur.
    pub fn rewrap_model_vault(&self, old: &ModelVault, new: &ModelVault) -> Result<usize, Error> {
        let mut connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Sorgu ve satır ödünçleri güncelleme döngüsünden önce serbest bırakılır.
        let rows = {
            let mut query = transaction.prepare(
                "SELECT name, version, key_id, cipher_sha256, wrapped
                 FROM model_keys ORDER BY name, version",
            )?;
            let rows = query.query_map([], |row| {
                Ok((
                    PackageIdentity {
                        name: row.get(0)?,
                        version: row.get(1)?,
                        key_id: row.get(2)?,
                        cipher_sha256: Some(row.get(3)?),
                    },
                    row.get::<_, Vec<u8>>(4)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, wrapped) in &rows {
            let cek = old.unwrap(id, wrapped)?;
            let rewrapped = new.wrap(id, &cek)?;
            let verified = new.unwrap(id, &rewrapped)?;
            if verified.as_slice() != cek.as_slice() {
                return Err(Error::Crypto);
            }
            let count = transaction.execute(
                "UPDATE model_keys SET wrapped = ?1
                 WHERE name = ?2 AND version = ?3 AND key_id = ?4
                 AND cipher_sha256 = ?5 AND wrapped = ?6",
                params![
                    rewrapped,
                    id.name,
                    id.version,
                    id.key_id,
                    id.cipher_sha256,
                    wrapped,
                ],
            )?;
            if count != 1 {
                return Err(Error::Storage);
            }
        }
        transaction.commit()?;
        Ok(rows.len())
    }

    pub(crate) fn issue_model_keys(
        &self,
        vault: &ModelVault,
        request: &ModelKeysRequest,
        signing_key: &SigningKey,
        now: i64,
    ) -> Result<ModelKeysResponse, Error> {
        let mut connection = self.connection.lock().map_err(|_| Error::Storage)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        request.verify(now).map_err(|_| Error::Unauthorized)?;
        let (expires_at, revoked): (i64, bool) = transaction
            .query_row(
                "SELECT expires_at, revoked FROM licenses WHERE id = ?1",
                [&request.license_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let active = transaction
            .query_row(
                "SELECT active FROM activations WHERE license_id = ?1 AND install_public_key = ?2",
                params![request.license_id, request.install_public_key],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        if !active {
            return Err(Error::NotFound);
        }
        if revoked || expires_at <= now {
            return Err(Error::Forbidden);
        }
        transaction.execute("DELETE FROM request_receipts WHERE expires_at < ?1", [now])?;
        if transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM request_receipts WHERE signature = ?1)",
            [&request.signature],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::Replay);
        }
        let mut keys = Vec::with_capacity(request.packages.len());
        for id in &request.packages {
            let wrapped: Vec<u8> = transaction.query_row(
                "SELECT wrapped FROM model_keys WHERE name = ?1 AND version = ?2 AND key_id = ?3 AND cipher_sha256 = ?4",
                params![id.name, id.version, id.key_id, id.cipher_sha256], |row| row.get(0)
            ).optional()?.ok_or(Error::NotFound)?;
            let cek = vault.unwrap(id, &wrapped)?;
            // Tek ayırma: geçici anahtar metinleri bellekte bırakılmaz.
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            let mut key = String::with_capacity(64);
            for byte in cek.iter() {
                key.push(char::from(DIGITS[usize::from(byte >> 4)]));
                key.push(char::from(DIGITS[usize::from(byte & 15)]));
            }
            keys.push(ModelKeyGrant {
                identity: id.clone(),
                key,
            });
        }
        let payload = ModelKeysPayload {
            schema_version: MODEL_KEYS_SCHEMA_VERSION,
            license_id: request.license_id.clone(),
            install_public_key: request.install_public_key.clone(),
            request_nonce: request.request_nonce.clone(),
            token_sha256: request.token_sha256.clone(),
            issued_at: now,
            not_after: expires_at.min(now.saturating_add(30 * 86_400)),
            keys,
        };
        let response =
            seal_model_keys_response(&payload, signing_key).map_err(|_| Error::Crypto)?;
        transaction.execute(
            "INSERT INTO request_receipts(signature, expires_at) VALUES(?1, ?2)",
            params![request.signature, request.timestamp.saturating_add(600)],
        )?;
        transaction.commit()?;
        Ok(response)
    }

    pub(crate) fn apply(
        &self,
        request: VerifiedRequest<'_>,
        key: &SigningKey,
    ) -> Result<Option<LicenseToken>, Error> {
        let VerifiedRequest {
            operation,
            install,
            signature,
            timestamp,
            now,
        } = request;
        let mut connection = self.connection.lock().map_err(|_| Error::Storage)?;
        // IMMEDIATE ayrıca ayrı CLI/sunucu süreçleri arasında koltuk yarışını engeller.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<(String, String, u32, i64, bool)> {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        };
        let columns = "SELECT id, clinic_name, seats, expires_at, revoked FROM licenses WHERE ";
        let license = match &operation {
            Operation::Activate(license_key) => transaction
                .query_row(
                    &format!("{columns}key_digest = ?1"),
                    [license_key.sha256_digest().as_slice()],
                    row,
                )
                .optional()?,
            Operation::Refresh(id) | Operation::Deactivate(id) => transaction
                .query_row(&format!("{columns}id = ?1"), [id], row)
                .optional()?,
        };
        let (id, clinic, seats, expires_at, revoked) = license.ok_or(Error::NotFound)?;
        let active = transaction
            .query_row(
                "SELECT active FROM activations WHERE license_id = ?1 AND install_public_key = ?2",
                params![id, install],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
        // Yenileme ve devre dışı bırakma yalnız etkin kurulumundur: üye olmayan, lisansın iptal
        // ya da süre durumunu öğrenmeden bilinmeyen kimlikle aynı yanıtı alır.
        if !active && !matches!(operation, Operation::Activate(_)) {
            return Err(Error::NotFound);
        }
        if revoked || expires_at <= now {
            return Err(Error::Forbidden);
        }
        transaction.execute("DELETE FROM request_receipts WHERE expires_at < ?1", [now])?;
        if transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM request_receipts WHERE signature = ?1)",
            [signature],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::Replay);
        }
        match operation {
            Operation::Activate(_) => {
                if !active {
                    let count: u32 = transaction.query_row(
                        "SELECT count(*) FROM activations WHERE license_id = ?1 AND active = 1",
                        [&id],
                        |row| row.get(0),
                    )?;
                    if count >= seats {
                        return Err(Error::Conflict);
                    }
                }
                transaction.execute(
                    "INSERT INTO activations(license_id, install_public_key, first_seen, last_seen, active)
                     VALUES(?1, ?2, ?3, ?3, 1) ON CONFLICT(license_id, install_public_key)
                     DO UPDATE SET last_seen = max(last_seen, excluded.last_seen), active = 1",
                    params![id, install, now],
                )?;
            }
            Operation::Refresh(_) | Operation::Deactivate(_) => {
                transaction.execute(
                    "UPDATE activations SET last_seen = max(last_seen, ?3), active = ?4 WHERE license_id = ?1 AND install_public_key = ?2",
                    params![id, install, now, !matches!(operation, Operation::Deactivate(_))],
                )?;
            }
        }
        let token = if matches!(operation, Operation::Deactivate(_)) {
            None
        } else {
            Some(
                sign_license(
                    &LicenseClaims {
                        schema_version: 1,
                        license_id: id,
                        install_public_key: install.into(),
                        clinic_name: clinic,
                        seats,
                        issued_at: now,
                        expires_at,
                        offline_until: now.saturating_add(30 * 86_400).min(expires_at),
                    },
                    key,
                )
                .map_err(|_| Error::Crypto)?,
            )
        };
        transaction.execute(
            "INSERT INTO request_receipts(signature, expires_at) VALUES(?1, ?2)",
            params![signature, timestamp.saturating_add(600)],
        )?;
        transaction.commit()?;
        Ok(token)
    }
}
