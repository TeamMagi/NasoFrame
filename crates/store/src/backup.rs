//! Kurtarma anahtarlı taşınabilir yedek ve seçici depo imhası.

use std::{
    collections::HashSet,
    fmt,
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{FileStore, StoreError, crypto::RecordCipher, keys};

const RECOVERY: &[u8] = b"NASOREC1";
const MANIFEST: &[u8] = b"NASOMAN1";
const RECOVERY_AAD: &[u8] = b"nasoframe/recovery/v1";
const MANIFEST_AAD: &[u8] = b"nasoframe/backup/v1/manifest";

/// Ana anahtarın başka bilgisayarda kurtarılmasını sağlayan gizli anahtar.
pub struct RecoveryKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey([gizli])")
    }
}

impl RecoveryKey {
    /// Anahtarı dört haneli büyük harfli onaltılık gruplarla verir.
    pub fn to_text(&self) -> Zeroizing<String> {
        use fmt::Write as _;
        let mut text = Zeroizing::new(String::with_capacity(79));
        for (i, byte) in self.0.iter().enumerate() {
            if i > 0 && i % 2 == 0 {
                text.push('-');
            }
            let _ = write!(text, "{byte:02X}");
        }
        text
    }

    /// Boşlukları ve tireleri yok sayarak kurtarma anahtarını ayrıştırır.
    pub fn parse(text: &str) -> Result<Self, StoreError> {
        let mut key = Zeroizing::new([0; 32]);
        let mut count = 0;
        for ch in text.chars().filter(|ch| !ch.is_whitespace() && *ch != '-') {
            let digit = ch.to_digit(16).ok_or(StoreError::InvalidRecoveryKey)? as u8;
            if count >= 64 {
                return Err(StoreError::InvalidRecoveryKey);
            }
            key[count / 2] = (key[count / 2] << 4) | digit;
            count += 1;
        }
        if count != 64 {
            return Err(StoreError::InvalidRecoveryKey);
        }
        Ok(Self(key))
    }
}

/// Tamamlanmış yedeğin konumu ve şifreli dosya toplamları.
#[derive(Debug)]
pub struct BackupReport {
    /// Atomik olarak yayımlanmış yedek dizini.
    pub directory: PathBuf,
    /// Manifestteki veri dosyalarının sayısı.
    pub file_count: usize,
    /// Manifestteki şifreli veri dosyalarının toplam boyutu.
    pub total_bytes: u64,
    /// Canlı indekste olup diskte bulunamayan blob kimlikleri.
    pub missing: Vec<String>,
}

/// Doğrulanarak geri yüklenmiş veri dosyalarının özeti.
#[derive(Debug)]
pub struct RestoreReport {
    /// Geri yüklenen veri dosyalarının sayısı.
    pub file_count: usize,
    /// Geri yüklenen şifreli veri dosyalarının toplam boyutu.
    pub total_bytes: u64,
    /// Yedek alınırken eksik bulunan blob kimlikleri.
    pub missing: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    created_unix_ms: u64,
    files: Vec<Entry>,
    missing: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
}

// Yalnız bu çağrının oluşturduğu dizinleri temizler.
struct Staging(PathBuf);
impl Staging {
    fn create(path: PathBuf) -> Result<Self, StoreError> {
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    fn keep(mut self) {
        self.0 = PathBuf::new();
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn random_suffix() -> Result<String, StoreError> {
    let mut bytes = [0; 4];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::RandomKey)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

// Windows'ta virüs tarayıcısı yeni yazılan dosyayı kısa süre açık tutabilir ve dizin
// taşıma geçici olarak reddedilir; bu yüzden birkaç kez yeniden denenir.
fn rename_directory(from: &Path, to: &Path) -> Result<(), StoreError> {
    for attempt in 1..=5 {
        match fs::rename(from, to) {
            Err(error) if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(Duration::from_millis(100 * attempt));
            }
            result => return Ok(result?),
        }
    }
    Ok(fs::rename(from, to)?)
}

// Kaynak dizinin dışına yönlendiren sembolik bağları kabul etmez.
fn regular_file(path: &Path) -> Result<File, StoreError> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(StoreError::InvalidBackup);
    }
    Ok(File::open(path)?)
}

fn transfer(source: &Path, destination: Option<&Path>) -> Result<(u64, String), StoreError> {
    let mut input = regular_file(source)?;
    let mut output = destination
        .map(|p| OpenOptions::new().write(true).create_new(true).open(p))
        .transpose()?;
    let mut digest = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        size = size
            .checked_add(count as u64)
            .ok_or(StoreError::InvalidBackup)?;
        if let Some(output) = &mut output {
            output.write_all(&buffer[..count])?;
        }
    }
    if let Some(output) = output {
        output.sync_all()?;
    }
    Ok((
        size,
        digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

impl FileStore {
    /// Yeni kurtarma anahtarını yalnız çağırana verir; diskte sadece sarılı ana anahtar kalır.
    pub fn create_recovery_key(&self) -> Result<RecoveryKey, StoreError> {
        let _lock = self
            .recovery_lock
            .lock()
            .map_err(|_| StoreError::InvalidRecord)?;
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut key[..]).map_err(|_| StoreError::RandomKey)?;
        let mut envelope = RECOVERY.to_vec();
        envelope.extend(RecordCipher::new(&key).seal_aad(RECOVERY_AAD, &self.master_key[..])?);
        let directory = self.blobs.parent().ok_or(StoreError::InvalidRecord)?;
        let partial = directory.join("recovery.bin.partial");
        let result = (|| {
            // Önceki kesintinin bıraktığı kısmi dosya yeni kayıt değildir.
            match fs::remove_file(&partial) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            write_synced(&partial, &envelope)?;
            fs::rename(&partial, directory.join("recovery.bin"))?;
            sync_directory(directory)
        })();
        if result.is_err() {
            let _ = fs::remove_file(partial);
        }
        result?;
        Ok(RecoveryKey(key))
    }

    /// Depoda kurtarma kaydı bulunup bulunmadığını verir.
    pub fn has_recovery_key(&self) -> bool {
        self.blobs
            .parent()
            .is_some_and(|p| p.join("recovery.bin").is_file())
    }

    /// Açık depoları kilitlemeden SQLite görüntülerini ve şifreli blobları yedekler.
    pub fn backup(&self, destination: impl AsRef<Path>) -> Result<BackupReport, StoreError> {
        let directory = self.blobs.parent().ok_or(StoreError::InvalidRecord)?;
        let recovery = {
            let _lock = self
                .recovery_lock
                .lock()
                .map_err(|_| StoreError::InvalidRecord)?;
            let mut bytes = Vec::new();
            match regular_file(&directory.join("recovery.bin")) {
                Ok(mut file) => {
                    file.read_to_end(&mut bytes)?;
                }
                Err(StoreError::Io(std::io::ErrorKind::NotFound)) => {
                    return Err(StoreError::NoRecoveryKey);
                }
                Err(e) => return Err(e),
            }
            bytes
        };
        // Var olmayan hedefin mevcut en yakın atasını da doğrula; içeriye dizin oluşturma.
        let destination = resolve_destination(destination.as_ref())?;
        if destination.starts_with(directory) {
            return Err(StoreError::InvalidDestination);
        }
        fs::create_dir_all(&destination)?;
        let destination = destination.canonicalize()?;
        if destination.starts_with(directory) {
            return Err(StoreError::InvalidDestination);
        }
        let created = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| StoreError::InvalidBackup)?
                .as_millis(),
        )
        .map_err(|_| StoreError::InvalidBackup)?;
        let name = format!("nasoframe-yedek-{created}-{}", random_suffix()?);
        let final_path = destination.join(&name);
        let mut stage = Staging::create(destination.join(format!("{name}.partial")))?;
        fs::create_dir(stage.0.join("blobs"))?;
        if !fs::symlink_metadata(&self.blobs)?.file_type().is_dir() {
            return Err(StoreError::InvalidBackup);
        }
        let mut manifest = Manifest {
            format: 2,
            created_unix_ms: created,
            files: Vec::new(),
            missing: Vec::new(),
        };
        // Sıra önemli: iş ve ardından klinik görüntüsü alınır; işlerin ve seansların
        // başvurduğu dosyalar sonra alınan dosya görüntüsünde de bulunur.
        for name in ["jobs.sqlite3", "clinic.sqlite3", "files.sqlite3"] {
            let source = directory.join(name);
            if name != "files.sqlite3" && !source.try_exists()? {
                continue;
            }
            drop(regular_file(&source)?);
            let conn = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.busy_timeout(Duration::from_secs(10))?;
            let path = stage.0.join(name);
            let path = path.to_str().ok_or(StoreError::InvalidDestination)?;
            conn.execute("VACUUM INTO ?1", [path])?;
        }
        let snapshot = Connection::open(stage.0.join("files.sqlite3"))?;
        let ids = snapshot
            .prepare("SELECT file_id FROM files ORDER BY file_id")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for id in ids {
            if !valid_id(&id) {
                return Err(StoreError::InvalidBackup);
            }
            let path = format!("blobs/{id}");
            match transfer(&directory.join(&path), Some(&stage.0.join(&path))) {
                Ok((size, sha256)) => manifest.files.push(Entry { path, size, sha256 }),
                Err(StoreError::Io(std::io::ErrorKind::NotFound)) => {
                    let exists: bool = self
                        .conn
                        .lock()
                        .map_err(|_| StoreError::InvalidRecord)?
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM files WHERE file_id = ?1)",
                            [&id],
                            |r| r.get(0),
                        )?;
                    if exists {
                        manifest.missing.push(id);
                    } else {
                        snapshot.execute("DELETE FROM files WHERE file_id = ?1", [&id])?;
                    }
                }
                Err(e) => return Err(e),
            }
        }
        drop(snapshot);
        for name in ["jobs.sqlite3", "clinic.sqlite3", "files.sqlite3"] {
            let path = stage.0.join(name);
            if !path.try_exists()? {
                continue;
            }
            File::options().write(true).open(&path)?.sync_all()?;
            let (size, sha256) = transfer(&path, None)?;
            manifest.files.push(Entry {
                path: name.into(),
                size,
                sha256,
            });
        }
        write_synced(&stage.0.join("recovery.bin"), &recovery)?;
        let plaintext = Zeroizing::new(serde_json::to_vec(&manifest)?);
        let mut envelope = MANIFEST.to_vec();
        envelope.extend(self.cipher.seal_aad(MANIFEST_AAD, &plaintext)?);
        write_synced(&stage.0.join("manifest.bin"), &envelope)?;
        sync_directory(&stage.0.join("blobs"))?;
        sync_directory(&stage.0)?;
        rename_directory(&stage.0, &final_path)?;
        stage.0 = final_path.clone();
        sync_directory(&destination)?;
        stage.keep();
        Ok(BackupReport {
            directory: final_path,
            file_count: manifest.files.len(),
            total_bytes: manifest.files.iter().map(|f| f.size).sum(),
            missing: manifest.missing,
        })
    }
}

fn resolve_destination(path: &Path) -> Result<PathBuf, StoreError> {
    if path.try_exists()? {
        return Ok(path.canonicalize()?);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().ok_or(StoreError::InvalidDestination)?;
    Ok(resolve_destination(parent)?.join(name))
}

/// Yedeği doğrular ve ana anahtarı işletim sistemi anahtar deposuna kurar.
pub fn restore(
    backup_dir: impl AsRef<Path>,
    target_dir: impl AsRef<Path>,
    key: &RecoveryKey,
) -> Result<RestoreReport, StoreError> {
    restore_with(backup_dir, target_dir, key, keys::install_key)
}

/// Anahtar kurma işlevi çağıran tarafından sağlanan doğrulanmış geri yükleme.
pub fn restore_with(
    backup_dir: impl AsRef<Path>,
    target_dir: impl AsRef<Path>,
    key: &RecoveryKey,
    install: impl FnOnce(&Path, &[u8; 32]) -> Result<(), StoreError>,
) -> Result<RestoreReport, StoreError> {
    let backup = backup_dir.as_ref().canonicalize()?;
    let target = target_dir.as_ref();
    let existed = match fs::symlink_metadata(target) {
        Ok(meta) => {
            if !meta.file_type().is_dir() || fs::read_dir(target)?.next().is_some() {
                return Err(StoreError::TargetNotEmpty);
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    let read = |name: &str| -> Result<Vec<u8>, StoreError> {
        let mut bytes = Vec::new();
        regular_file(&backup.join(name))
            .map_err(|_| StoreError::InvalidBackup)?
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let recovery = read("recovery.bin")?;
    let sealed = recovery
        .strip_prefix(RECOVERY)
        .ok_or(StoreError::Authentication)?;
    let master = Zeroizing::new(RecordCipher::new(&key.0).open_aad(RECOVERY_AAD, sealed)?);
    let master: &[u8; 32] = master
        .as_slice()
        .try_into()
        .map_err(|_| StoreError::Authentication)?;
    let bytes = read("manifest.bin")?;
    let sealed = bytes
        .strip_prefix(MANIFEST)
        .ok_or(StoreError::Authentication)?;
    let plaintext = Zeroizing::new(RecordCipher::new(master).open_aad(MANIFEST_AAD, sealed)?);
    let manifest: Manifest =
        serde_json::from_slice(&plaintext).map_err(|_| StoreError::InvalidBackup)?;
    let mut seen = HashSet::new();
    if !matches!(manifest.format, 1 | 2)
        || manifest.files.iter().any(|e| {
            !(e.path == "jobs.sqlite3"
                || e.path == "files.sqlite3"
                || (manifest.format == 2 && e.path == "clinic.sqlite3")
                || e.path.strip_prefix("blobs/").is_some_and(valid_id))
                || !seen.insert(e.path.as_str())
        })
        || !seen.contains("files.sqlite3")
        || manifest.missing.iter().any(|id| !valid_id(id))
    {
        return Err(StoreError::InvalidBackup);
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let target = parent.join(target.file_name().ok_or(StoreError::InvalidDestination)?);
    let mut stage =
        Staging::create(parent.join(format!(".nasoframe-restore-{}.partial", random_suffix()?)))?;
    fs::create_dir(stage.0.join("blobs"))?;
    if manifest.files.iter().any(|e| e.path.starts_with("blobs/"))
        && !fs::symlink_metadata(backup.join("blobs"))
            .map_err(|_| StoreError::InvalidBackup)?
            .file_type()
            .is_dir()
    {
        return Err(StoreError::InvalidBackup);
    }
    for entry in &manifest.files {
        let (size, hash) = transfer(&backup.join(&entry.path), Some(&stage.0.join(&entry.path)))
            .map_err(|_| StoreError::InvalidBackup)?;
        if size != entry.size || hash != entry.sha256 {
            return Err(StoreError::InvalidBackup);
        }
    }
    write_synced(&stage.0.join("recovery.bin"), &recovery)?;
    sync_directory(&stage.0.join("blobs"))?;
    sync_directory(&stage.0)?;
    if existed {
        fs::remove_dir(&target).map_err(|_| StoreError::TargetNotEmpty)?;
    } else if target.try_exists()? {
        return Err(StoreError::TargetNotEmpty);
    }
    rename_directory(&stage.0, &target)?;
    stage.0 = target.clone();
    // Kilitler taşımadan sonra alınır: Windows, içinde açık dosya olan dizini taşıtmaz.
    // Anahtar henüz kurulmadığı için aradaki sürede depo açılamaz. `stage`den sonra
    // tanımlandıkları için başarısızlıkta hedef silinmeden önce kapanırlar.
    let _jobs = lock(&target.join("jobs.lock"))?;
    let _clinic = lock(&target.join("clinic.lock"))?;
    let _files = lock(&target.join("files.lock"))?;
    sync_directory(&parent)?;
    install(&target.canonicalize()?, master)?;
    stage.keep();
    Ok(RestoreReport {
        file_count: manifest.files.len(),
        total_bytes: manifest.files.iter().map(|f| f.size).sum(),
        missing: manifest.missing,
    })
}

fn lock(path: &Path) -> Result<File, StoreError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(StoreError::InUse),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Anahtarları ve tanınan depo dosyalarını siler: iş, klinik, dosya, kullanıcı, lisans,
/// koltuk ve telefon bağlantısı depoları. Eski yedekler kurtarma anahtarıyla hâlâ açılabilir; klinik
/// bunları ayrıca imha etmelidir.
pub fn destroy(directory: impl AsRef<Path>) -> Result<(), StoreError> {
    destroy_with(directory, keys::delete_key)
}

/// Anahtar silme işlevi sağlanan seçici imha; yabancı dosyaları korur.
/// Depolardan biri açıksa hiçbir şey silinmeden [`StoreError::InUse`] döner.
/// `delete_key` veri dizini için, kullanıcı deposu varsa `users-key/` dizini için
/// ikinci kez çağrılır. Önceden alınmış yedekler ayrıca imha edilmelidir.
pub fn destroy_with(
    directory: impl AsRef<Path>,
    mut delete_key: impl FnMut(&Path) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let directory = directory.as_ref().canonicalize()?;
    let jobs = lock(&directory.join("jobs.lock"))?;
    let clinic = lock(&directory.join("clinic.lock"))?;
    let files = lock(&directory.join("files.lock"))?;
    let users = lock(&directory.join("users.lock"))?;
    let link = lock(&directory.join("link.lock"))?;
    let license = lock(&directory.join("license.lock"))?;
    let seat = lock(&directory.join("seat.lock"))?;
    // Silme başlamadan yabancı dizine yönlendiren blob ya da anahtar bağlantısını reddet.
    let blobs = directory.join("blobs");
    let user_key = directory.join("users-key");
    for path in [&blobs, &user_key] {
        if path.try_exists()? && !fs::symlink_metadata(path)?.file_type().is_dir() {
            return Err(StoreError::InvalidBackup);
        }
    }
    // Bütün anahtarlar dosyalardan önce silinir. Telefon bağlantısı deposu veri
    // dizininin anahtarını, kullanıcı deposu kendi dizin anahtarını kullanır.
    delete_key(&directory)?;
    let has_user_key = user_key.try_exists()?;
    if has_user_key {
        // `UserStore` anahtar hesabını bu dizinin gerçek yolundan türetir.
        delete_key(&user_key.canonicalize()?)?;
    }
    for name in [
        "jobs.sqlite3",
        "clinic.sqlite3",
        "files.sqlite3",
        "users.sqlite3",
        "link.sqlite3",
    ] {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            remove_if_exists(&directory.join(format!("{name}{suffix}")))?;
        }
    }
    if has_user_key {
        remove_if_exists(&user_key.join("key.lock"))?;
        if fs::read_dir(&user_key)?.next().is_none() {
            fs::remove_dir(&user_key)?;
        }
    }
    for name in [
        "recovery.bin",
        "recovery.bin.partial",
        "license.bin",
        "license.bin.partial",
        "seat.bin",
        "seat.bin.partial",
    ] {
        remove_if_exists(&directory.join(name))?;
    }
    if blobs.try_exists()? {
        for entry in fs::read_dir(&blobs)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && (valid_id(name) || name.ends_with(".partial"))
                && !entry.file_type()?.is_dir()
            {
                fs::remove_file(entry.path())?;
            }
        }
        if fs::read_dir(&blobs)?.next().is_none() {
            fs::remove_dir(&blobs)?;
        }
    }
    // Anahtar kilidi temizlenirken yeni bir depo anahtar oluşturamasın.
    remove_if_exists(&directory.join("key.lock"))?;
    sync_directory(&directory)?;
    // Kilit adları en son kaldırılır; bu noktadan sonra depo verisine dokunulmaz.
    // Tanıtıcılar açık kalır; eski kilit düğümünü açmış çağrılar imha bitene kadar engellenir.
    for name in [
        "jobs.lock",
        "files.lock",
        "users.lock",
        "link.lock",
        "license.lock",
        "seat.lock",
        "clinic.lock",
    ] {
        remove_if_exists(&directory.join(name))?;
    }
    drop((jobs, clinic, files, users, link, license, seat));
    Ok(())
}

fn remove_if_exists(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
