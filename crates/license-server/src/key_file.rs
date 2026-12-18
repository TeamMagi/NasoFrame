//! İmza anahtarı ve KEK dosyaları için kısıtlı izinli okuma/yazma yardımcıları.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

use naso_license::{Error, SigningKey};
use zeroize::Zeroizing;

/// Yeni anahtarı kısıtlı izinlerle yazar ve yalnız açık anahtarı döndürür.
pub fn generate(path: &Path) -> Result<String, Error> {
    let key = SigningKey::generate()?;
    write_secret(path, key.to_hex().as_bytes())?;
    Ok(key.public_key_hex())
}

/// Yeni KEK'i 64 hex karakterle, yalnız yeni ve kısıtlı izinli dosyaya yazar.
pub fn generate_kek(path: &Path) -> Result<(), Error> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(key.as_mut()).map_err(|_| Error::RandomUnavailable)?;
    let mut text = Zeroizing::new(String::with_capacity(64));
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in key.iter() {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    write_secret(path, text.as_bytes())
}

fn write_secret(path: &Path, bytes: &[u8]) -> Result<(), Error> {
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
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| Error::FileOperation)?;
    Ok(())
}

/// KEK dosyasını imza anahtarıyla aynı izin ve boyut denetimleriyle okur.
pub fn read_kek(path: &Path) -> Result<Zeroizing<[u8; 32]>, Error> {
    let bytes = read_secret(path)?;
    let value = bytes.strip_suffix(b"\n").unwrap_or(bytes.as_slice());
    if value.len() != 64 {
        return Err(Error::InvalidKey);
    }
    let mut key = Zeroizing::new([0; 32]);
    for (pair, target) in value.as_chunks::<2>().0.iter().zip(key.iter_mut()) {
        let digit = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        };
        *target = digit(pair[0]).ok_or(Error::InvalidKey)? * 16
            + digit(pair[1]).ok_or(Error::InvalidKey)?;
    }
    Ok(key)
}

/// Boyutu sınırlı dosyayı sıfırlanan bellekte okuyarak imza anahtarını açar.
pub fn read(path: &Path) -> Result<SigningKey, Error> {
    let bytes = read_secret(path)?;
    let value = match bytes.strip_suffix(b"\n") {
        Some(value) => value,
        None => bytes.as_slice(),
    };
    SigningKey::from_hex(std::str::from_utf8(value).map_err(|_| Error::InvalidKey)?)
}

fn read_secret(path: &Path) -> Result<Zeroizing<Vec<u8>>, Error> {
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
    Ok(bytes)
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
