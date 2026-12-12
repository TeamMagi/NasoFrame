//! İmza anahtarını kısıtlı izinlerle dosyada tutan yardımcılar.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

use naso_license::{Error, SigningKey};
use zeroize::Zeroizing;

/// Yeni anahtarı kısıtlı izinlerle yazar ve yalnız açık anahtarı döndürür.
pub(crate) fn generate(path: &Path) -> Result<String, Error> {
    let key = SigningKey::generate()?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|_| Error::FileOperation)?;
    // Windows'ta dosya henüz boşken kalıtılan izinler kaldırılır. ACL başarısızsa
    // anahtar dosyaya hiç yazılmaz; mevcut dosyaların üzerine yazılmaz.
    #[cfg(windows)]
    restrict_windows(path)?;
    #[cfg(not(any(windows, unix)))]
    return Err(Error::FileOperation);
    file.write_all(key.to_hex().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| Error::FileOperation)?;
    Ok(key.public_key_hex())
}

/// Boyutu sınırlı dosyayı sıfırlanan bellekte okuyarak imza anahtarını açar.
pub(crate) fn read(path: &Path) -> Result<SigningKey, Error> {
    let file = File::open(path).map_err(|_| Error::FileOperation)?;
    let metadata = file.metadata().map_err(|_| Error::FileOperation)?;
    if !metadata.is_file() {
        return Err(Error::FileOperation);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(Error::FileOperation);
        }
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(66));
    file.take(66)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::FileOperation)?;
    let value = match bytes.strip_suffix(b"\n") {
        Some(value) => value,
        None => bytes.as_slice(),
    };
    SigningKey::from_hex(std::str::from_utf8(value).map_err(|_| Error::InvalidKey)?)
}

#[cfg(windows)]
fn restrict_windows(path: &Path) -> Result<(), Error> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let system_root = std::env::var_os("SystemRoot").ok_or(Error::FileOperation)?;
    let system = Path::new(&system_root).join("System32");
    let identity = Command::new(system.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| Error::FileOperation)?;
    if !identity.status.success() {
        return Err(Error::FileOperation);
    }
    // Hesap adı yerel kod sayfasında olabilir; yalnız ASCII SID alanı kullanılır.
    let output = String::from_utf8_lossy(&identity.stdout);
    let sid = output
        .split(',')
        .map(|field| field.trim().trim_matches('"'))
        .find(|field| {
            field.starts_with("S-1-")
                && field
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'S' || byte == b'-')
        })
        .ok_or(Error::FileOperation)?;
    let grant = format!("*{sid}:(F)");
    let status = Command::new(system.join("icacls.exe"))
        .arg(path)
        .args(["/inheritance:r", "/grant:r", &grant])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| Error::FileOperation)?;
    if !status.success() {
        return Err(Error::FileOperation);
    }
    Ok(())
}
