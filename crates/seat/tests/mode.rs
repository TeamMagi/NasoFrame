//! Kip işaretinin ve ana bilgisayar verisi algılamasının bütünleşme testleri.

use std::fs;

use naso_seat::{AppMode, host_data_exists, read_mode, write_mode};

#[test]
fn host_locks_are_detected_individually() {
    let directory = tempfile::tempdir().unwrap();
    for name in [
        "jobs.lock",
        "clinic.lock",
        "files.lock",
        "users.lock",
        "link.lock",
    ] {
        let path = directory.path().join(name);
        fs::write(&path, []).unwrap();
        assert!(host_data_exists(directory.path()), "{name}");
        fs::remove_file(path).unwrap();
        assert!(!host_data_exists(directory.path()));
    }
}

#[test]
fn profiles_other_files_and_directories_are_not_host_data() {
    let directory = tempfile::tempdir().unwrap();
    assert!(!host_data_exists(directory.path()));
    assert!(!host_data_exists(&directory.path().join("yok")));
    fs::create_dir(directory.path().join("WebView2")).unwrap();
    fs::write(directory.path().join("seat.bin"), []).unwrap();
    write_mode(directory.path(), AppMode::Seat).unwrap();
    for name in [
        "jobs.lock",
        "clinic.lock",
        "files.lock",
        "users.lock",
        "link.lock",
    ] {
        fs::create_dir(directory.path().join(name)).unwrap();
    }
    assert!(!host_data_exists(directory.path()));
}

#[test]
fn absent_mode_defaults_to_host() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(read_mode(directory.path()).unwrap(), AppMode::Host);
}

#[test]
fn mode_round_trip() {
    let directory = tempfile::tempdir().unwrap();
    for mode in [AppMode::Seat, AppMode::Host] {
        write_mode(directory.path(), mode).unwrap();
        assert_eq!(read_mode(directory.path()).unwrap(), mode);
    }
}

#[test]
fn malformed_mode_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("mode.json"), b"{").unwrap();
    assert!(read_mode(directory.path()).is_err());
}
