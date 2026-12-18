use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use naso_contracts::{CrashReport, UPDATE_SCHEMA_VERSION};

const RUNNING: &str = "running.json";
const PENDING: &str = "pending.json";
const LOG: &str = "updates.log";
const REPORT_LIMIT: usize = 256;
const LOG_LIMIT: usize = 32 * 1024;

/// Serbest metin veya kullanıcı verisi taşımayan yerel güncelleme olayı.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    /// Masaüstü süreci başlatıldı.
    Startup,
    /// Uygulamanın yeni bir sürümü bulundu.
    UpdateAvailable,
    /// Uygulama paketi kuruldu.
    AppInstalled,
    /// İmzalı model çifti hazırlandı.
    ModelsStaged,
    /// Önceki model çifti yeniden seçildi.
    ModelsRolledBack,
    /// Güncelleme tamamlanamadı.
    UpdateFailed,
    /// Kullanıcının açıkça gönderdiği bildirim kabul edildi.
    CrashSent,
}

impl UpdateEvent {
    const ALL: [Self; 7] = [
        Self::Startup,
        Self::UpdateAvailable,
        Self::AppInstalled,
        Self::ModelsStaged,
        Self::ModelsRolledBack,
        Self::UpdateFailed,
        Self::CrashSent,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::UpdateAvailable => "update_available",
            Self::AppInstalled => "app_installed",
            Self::ModelsStaged => "models_staged",
            Self::ModelsRolledBack => "models_rolled_back",
            Self::UpdateFailed => "update_failed",
            Self::CrashSent => "crash_sent",
        }
    }
}

/// Sınırlı güncelleme kaydı ve beklenmeyen kapanış işaretinin yerel sahibi.
/// Bu bileşen ağ bağlantısı kurmaz.
pub struct UpdateJournal {
    directory: PathBuf,
    _file_lock: File,
    access: Mutex<()>,
}

impl UpdateJournal {
    /// Önceki kapanış işaretini inceler ve yeni açılışı kaydeder.
    pub fn start(data_dir: &Path, app_version: &str) -> io::Result<Self> {
        let current = CrashReport {
            schema_version: UPDATE_SCHEMA_VERSION,
            app_version: app_version.to_owned(),
            platform: std::env::consts::OS.to_owned(),
        };
        if !valid_report(&current) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Güncelleme kaydı için sürüm veya platform geçersiz.",
            ));
        }

        fs::create_dir_all(data_dir)?;
        let directory = data_dir.canonicalize()?.join("update-journal");
        fs::create_dir_all(&directory)?;
        if directory.canonicalize()? != directory || !fs::symlink_metadata(&directory)?.is_dir() {
            return Err(invalid_file());
        }

        let lock_path = directory.join("journal.lock");
        is_regular_or_missing(&lock_path)?;
        let file_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        match file_lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let journal = Self {
            directory,
            _file_lock: file_lock,
            access: Mutex::new(()),
        };
        if let Some(previous) = journal.read_report(RUNNING)?
            && journal.read_report(PENDING)?.is_none()
        {
            journal.write_report(PENDING, &previous)?;
        }
        journal.record(UpdateEvent::Startup)?;
        journal.write_report(RUNNING, &current)?;
        Ok(journal)
    }

    /// Sabit olay adını ve Unix saniyesini yerel kayda ekler.
    pub fn record(&self, event: UpdateEvent) -> io::Result<()> {
        let _access = self.lock()?;
        let path = self.directory.join(LOG);
        let previous = read_limited(&path, LOG_LIMIT)?.unwrap_or_default();
        let mut log = Vec::with_capacity(previous.len() + 64);
        for line in previous.split_inclusive(|&byte| byte == b'\n') {
            if valid_line(line) {
                log.extend_from_slice(line);
            }
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        writeln!(&mut log, "{timestamp}\t{}", event.name())?;
        let excess = log.len().saturating_sub(LOG_LIMIT);
        let start = if excess == 0 {
            0
        } else {
            excess
                + log[excess - 1..]
                    .iter()
                    .position(|&byte| byte == b'\n')
                    .unwrap_or(log.len() - excess)
        };
        self.replace(&path, &log[start..])
    }

    /// Kullanıcının inceleyip açıkça gönderebileceği bekleyen bildirimi okur.
    pub fn pending(&self) -> io::Result<Option<CrashReport>> {
        let _access = self.lock()?;
        self.read_report(PENDING)
    }

    /// Sunucunun kabul ettiği bildirimi, mevcut bekleyen kayıtla eşleşirse kaldırır.
    pub fn clear_report(&self, report: &CrashReport) -> io::Result<()> {
        let _access = self.lock()?;
        if self.read_report(PENDING)?.as_ref() == Some(report) {
            remove_if_present(&self.directory.join(PENDING))?;
        }
        Ok(())
    }

    /// Normal çıkışta yalnız geçerli sürecin çalışıyor işaretini kaldırır.
    pub fn finish(&self) -> io::Result<()> {
        let _access = self.lock()?;
        remove_if_present(&self.directory.join(RUNNING))
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, ()>> {
        self.access
            .lock()
            .map_err(|_| io::Error::other("Yerel güncelleme kaydı kullanılamıyor."))
    }

    fn read_report(&self, file: &str) -> io::Result<Option<CrashReport>> {
        let bytes = read_limited(&self.directory.join(file), REPORT_LIMIT)?;
        Ok(bytes
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .filter(valid_report))
    }

    fn write_report(&self, file: &str, report: &CrashReport) -> io::Result<()> {
        let bytes = serde_json::to_vec(report).map_err(io::Error::other)?;
        self.replace(&self.directory.join(file), &bytes)
    }

    fn replace(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        is_regular_or_missing(path)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.directory)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

fn is_regular_or_missing(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(invalid_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn invalid_file() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Yerel güncelleme kaydı geçersiz.",
    )
}

fn read_limited(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    if !is_regular_or_missing(path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= limit).then_some(bytes))
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn valid_report(report: &CrashReport) -> bool {
    report.schema_version == UPDATE_SCHEMA_VERSION
        && report.app_version.len() <= 64
        && semver::Version::parse(&report.app_version).is_ok()
        && matches!(report.platform.as_str(), "windows" | "macos" | "linux")
}

fn valid_line(line: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    let Some((stamp, event)) = text
        .strip_suffix('\n')
        .and_then(|text| text.split_once('\t'))
    else {
        return false;
    };
    !stamp.is_empty()
        && stamp.bytes().all(|byte| byte.is_ascii_digit())
        && stamp.parse::<u64>().is_ok()
        && UpdateEvent::ALL.iter().any(|known| known.name() == event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_exit_and_single_writer() {
        let data = tempfile::tempdir().unwrap();
        let first = UpdateJournal::start(data.path(), "0.1.0").unwrap();
        let second = UpdateJournal::start(data.path(), "0.1.0");
        assert_eq!(second.err().unwrap().kind(), io::ErrorKind::WouldBlock);
        first.finish().unwrap();
        drop(first);
        let next = UpdateJournal::start(data.path(), "0.1.1").unwrap();
        assert!(next.pending().unwrap().is_none());
    }

    #[test]
    fn unexpected_exit_reports_the_previous_version_until_matching_clear() {
        let data = tempfile::tempdir().unwrap();
        drop(UpdateJournal::start(data.path(), "0.1.0-beta.1").unwrap());

        let next = UpdateJournal::start(data.path(), "0.1.1").unwrap();
        let report = next.pending().unwrap().unwrap();
        assert_eq!(report.app_version, "0.1.0-beta.1");
        assert_eq!(report.platform, std::env::consts::OS);
        let mut different = report.clone();
        different.app_version = "0.1.1".into();
        next.clear_report(&different).unwrap();
        assert_eq!(next.pending().unwrap(), Some(report.clone()));
        next.clear_report(&report).unwrap();
        assert!(next.pending().unwrap().is_none());
        next.finish().unwrap();
    }

    #[test]
    fn malformed_markers_and_arbitrary_log_bytes_are_discarded() {
        let data = tempfile::tempdir().unwrap();
        let first = UpdateJournal::start(data.path(), "0.1.0").unwrap();
        let directory = first.directory.clone();
        drop(first);
        fs::write(directory.join(RUNNING), b"\xFF\n").unwrap();
        fs::write(directory.join(PENDING), vec![b'a'; REPORT_LIMIT + 1]).unwrap();
        fs::write(
            directory.join(LOG),
            b"9\tunknown\n\xFF\n1\tupdate_available\n",
        )
        .unwrap();

        let next = UpdateJournal::start(data.path(), "0.1.1").unwrap();
        assert!(next.pending().unwrap().is_none());
        let log = fs::read(directory.join(LOG)).unwrap();
        assert_eq!(log.split_inclusive(|&byte| byte == b'\n').count(), 2);
        assert!(log.split_inclusive(|&byte| byte == b'\n').all(valid_line));
        next.finish().unwrap();
    }

    #[test]
    fn log_drops_whole_old_entries_at_the_limit() {
        let data = tempfile::tempdir().unwrap();
        let journal = UpdateJournal::start(data.path(), "0.1.0").unwrap();
        let path = journal.directory.join(LOG);
        let line = b"1\tstartup\n";
        fs::write(&path, line.repeat(LOG_LIMIT / line.len())).unwrap();

        journal.record(UpdateEvent::ModelsStaged).unwrap();
        let log = fs::read(path).unwrap();
        assert!(log.len() <= LOG_LIMIT);
        assert!(log.ends_with(b"\tmodels_staged\n"));
        assert!(log.split_inclusive(|&byte| byte == b'\n').all(valid_line));
    }
}
