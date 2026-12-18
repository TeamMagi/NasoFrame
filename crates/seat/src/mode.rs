use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};

use crate::SeatError;

const MAX_BYTES: u64 = 4096;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Uygulamanın ana bilgisayar veya koltuk rolü.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppMode {
    /// Hasta depolarını ve işlem sunucusunu çalıştırır.
    Host,
    /// Şifreli bağlantı üzerinden ana bilgisayarı kullanır.
    Seat,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModeFile {
    schema_version: u32,
    mode: AppMode,
}

/// Ana bilgisayar depolarından herhangi birinin kilit dosyası varsa bildirir.
///
/// WebView profilleri ve kilit adı taşıyan dizinler ana bilgisayar verisi sayılmaz.
pub fn host_data_exists(directory: &Path) -> bool {
    [
        "jobs.lock",
        "clinic.lock",
        "files.lock",
        "users.lock",
        "link.lock",
    ]
    .iter()
    .any(|name| directory.join(name).is_file())
}

/// Kip işaretini okur; yalnız dosya yoksa eski kurulumlar için ana bilgisayarı seçer.
pub fn read_mode(directory: &Path) -> Result<AppMode, SeatError> {
    let path = directory.join("mode.json");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() && metadata.len() <= MAX_BYTES => {}
        Ok(_) => return Err(SeatError::InvalidMode),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(AppMode::Host),
        Err(error) => return Err(error.into()),
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(SeatError::InvalidMode);
    }
    let marker: ModeFile = serde_json::from_slice(&bytes).map_err(|_| SeatError::InvalidMode)?;
    if marker.schema_version != 1 {
        return Err(SeatError::InvalidMode);
    }
    Ok(marker.mode)
}

/// İşareti aynı dizindeki geçici dosyayı senkronize edip atomik yeniden adlandırarak yazar.
pub fn write_mode(directory: &Path, mode: AppMode) -> Result<(), SeatError> {
    fs::create_dir_all(directory)?;
    let destination = directory.join("mode.json");
    match fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => return Err(SeatError::InvalidMode),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let bytes = serde_json::to_vec(&ModeFile {
        schema_version: 1,
        mode,
    })
    .map_err(|_| SeatError::InvalidMode)?;
    // create_new mevcut dosyaları ve sembolik bağlantıları izlemez.
    let (temporary, mut file) = loop {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "mode.json.{}.{sequence}.partial",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| -> Result<(), SeatError> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, destination)?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_and_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(read_mode(directory.path()).unwrap(), AppMode::Host);
        for mode in [AppMode::Seat, AppMode::Host] {
            write_mode(directory.path(), mode).unwrap();
            assert_eq!(read_mode(directory.path()).unwrap(), mode);
        }
    }

    #[test]
    fn malformed_never_falls_back() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mode.json");
        for bytes in [
            b"{".to_vec(),
            vec![b' '; 4097],
            br#"{"schema_version":2,"mode":"seat"}"#.to_vec(),
            br#"{"schema_version":1,"mode":"other"}"#.to_vec(),
            br#"{"schema_version":1,"mode":"host","extra":true}"#.to_vec(),
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(matches!(
                read_mode(directory.path()),
                Err(SeatError::InvalidMode)
            ));
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(matches!(
            read_mode(directory.path()),
            Err(SeatError::InvalidMode)
        ));
        assert!(matches!(
            write_mode(directory.path(), AppMode::Seat),
            Err(SeatError::InvalidMode)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target");
        fs::write(&target, br#"{"schema_version":1,"mode":"host"}"#).unwrap();
        std::os::unix::fs::symlink(target, directory.path().join("mode.json")).unwrap();
        assert!(matches!(
            read_mode(directory.path()),
            Err(SeatError::InvalidMode)
        ));
        assert!(matches!(
            write_mode(directory.path(), AppMode::Seat),
            Err(SeatError::InvalidMode)
        ));
    }
}
