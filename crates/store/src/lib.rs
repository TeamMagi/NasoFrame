//! Şifreli yerel depolar, taşınabilir kurtarma yedekleri ve seçici toplu imha.

mod backup;
mod clinic;
mod crypto;
mod error;
mod files;
mod jobs;
mod keys;
mod license;
mod link;
mod seat;
mod users;

pub use backup::{
    BackupReport, RecoveryKey, RestoreReport, destroy, destroy_with, restore, restore_with,
};
pub use clinic::{Cleanup, ClinicStore};
pub use error::StoreError;
pub use files::{FileReader, FileStore};
pub use jobs::{JobStore, StoredJobStatus};
pub use license::LicenseStore;
pub use link::{
    DeviceKind, DevicePlatform, DeviceState, LinkDevice, LinkServerIdentity, LinkStore, LinkUpload,
    UploadState,
};
pub use seat::SeatStore;
pub use users::{UserRecord, UserStore, normalize_username};

// SQLite ayarları tüm depoların dayanıklı yazım ve silme politikasını korur.
fn configure(conn: &rusqlite::Connection) -> Result<(), StoreError> {
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    }
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    Ok(())
}

// Silinen satırın WAL'daki eski sayfaları da boşaltılır. Silme bu noktada işlenmiştir;
// bir yedek okuyucusu WAL'ı tutuyorsa boşaltma sonraki kontrol noktasında tamamlanır.
fn checkpoint(conn: &rusqlite::Connection) {
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
}
