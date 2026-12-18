//! Kendi modellerimiz için çevrimdışı, şifreli ve imzalı paket üretimi.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use naso_contracts::{MODEL_SCHEMA_VERSION, ModelManifest, PackageIdentity};
use naso_license::{
    ModelCryptoError, TrustedKeys, generate_content_key, generate_key_id, seal_model,
    sign_manifest, verify_manifest,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{Database, ModelVault, key_file};

const MODEL_LIMIT: u64 = 512 * 1024 * 1024;
// Lisans çekirdeğindeki özel MANIFEST_LIMIT ile aynı sözleşme sınırı.
const MANIFEST_LIMIT: usize = 1024 * 1024;
const OWNED_LIMIT: usize = 64 * 1024;

/// Operatörün repo dışında yönettiği, tam ad eşleşmeli izin listesi.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedModels {
    models: Vec<String>,
}

impl OwnedModels {
    /// Boyutu sınırlı UTF-8 JSON izin listesini ayrıştırır.
    pub fn from_json(bytes: &[u8]) -> Result<Self, PackError> {
        if bytes.len() > OWNED_LIMIT {
            return Err(PackError::InvalidInput);
        }
        serde_json::from_slice(bytes).map_err(|_| PackError::InvalidInput)
    }

    /// İzin listesini en fazla 64 KiB olarak dosyadan okur.
    pub fn from_file(path: &Path) -> Result<Self, PackError> {
        Self::from_json(&read_metadata(path, OWNED_LIMIT)?)
    }
}

/// Sır veya girdi ayrıntısı taşımayan paketleme hataları.
#[derive(Debug, thiserror::Error)]
pub enum PackError {
    /// Model kökeni onaylanmamıştır.
    #[error("Model sahipliği reddedildi")]
    OwnershipRejected,
    /// Metadata, yol veya model girdisi geçersizdir.
    #[error("Paket girdisi geçersiz")]
    InvalidInput,
    /// Dosya işlemi başarısızdır.
    #[error("Paket dosya işlemi başarısız")]
    Io,
    /// Şifreleme veya imza işlemi başarısızdır.
    #[error("Paket kriptografi işlemi başarısız")]
    Crypto(#[from] ModelCryptoError),
    /// Kasa kaydı yapılamamıştır; paket yayımlanmamıştır.
    #[error("Model kasa kaydı başarısız")]
    Registration,
    /// Kasa kaydından sonraki yayım tamamlanamamıştır.
    #[error("Paket yayımlanamadı; kasada yetim kayıt kalabilir, yeni sürüm gerekir")]
    PublishIncomplete,
}

/// Onay, tam ad izin listesi ve üçüncü taraf köken kapısını denetler.
pub fn check_ownership(
    manifest: &ModelManifest,
    allow: &OwnedModels,
    confirmed: bool,
) -> Result<(), PackError> {
    let license = &manifest.license;
    let blocked = [
        "flame",
        "cc-by",
        "cc by",
        "ccby",
        "creative commons",
        "mica",
        "bfm",
        "basel face",
        "non-commercial",
        "noncommercial",
        "research",
        "agpl",
        "unknown",
        "belirsiz",
        "tbd",
    ];
    let fields = [
        manifest.name.as_str(),
        manifest.file.path.as_str(),
        license.code.as_str(),
        license.weights.as_str(),
        license.training_data.as_str(),
        license.attribution.as_deref().unwrap_or(""),
    ];
    if !confirmed
        || !allow.models.contains(&manifest.name)
        || [&license.code, &license.weights, &license.training_data]
            .iter()
            .any(|v| v.trim().is_empty())
        || license
            .attribution
            .as_ref()
            .is_some_and(|v| !v.trim().is_empty())
        || fields.iter().any(|v| {
            let lower = v.to_lowercase();
            blocked.iter().any(|word| lower.contains(*word))
        })
    {
        return Err(PackError::OwnershipRejected);
    }
    Ok(())
}

/// Düz model yalnız dosyadan veya bellek/standart girdi okuyucusundan alınır.
pub enum PackInput<'a> {
    /// Düz model dosyası; araç bu dosyayı değiştirmez.
    File(&'a Path),
    /// Sahiplenilen okuyucu; düz geçici dosya üretilmez.
    Reader(Box<dyn Read + 'a>),
}

/// Çevrimdışı paket üretim girdileri; anahtarların yalnız dosya yollarını içerir.
pub struct PackOptions<'a> {
    /// ModelManifest biçimindeki metadata dosyası.
    pub manifest_path: &'a Path,
    /// Düz model kaynağı.
    pub input: PackInput<'a>,
    /// Henüz var olmayan çıktı dizini.
    pub output: &'a Path,
    /// Sunucu kasasının SQLite dosyası.
    pub db: &'a Path,
    /// İzin denetimli KEK dosyası.
    pub kek_file: &'a Path,
    /// İzin denetimli imza anahtarı dosyası.
    pub signing_key_file: &'a Path,
    /// Operatörün yönettiği izin listesi.
    pub owned_models_path: &'a Path,
    /// Açık sahiplik beyanı.
    pub confirm_owned_model: bool,
}

/// Yalnız açık paket kimliği taşıyan üretim sonucu.
#[derive(Debug)]
pub struct PackReport {
    /// Yayımlanan dizin.
    pub output: PathBuf,
    /// Model adı.
    pub name: String,
    /// Model sürümü.
    pub version: String,
    /// Opak anahtar kimliği; CEK değildir.
    pub key_id: String,
    /// Diskteki şifreli modelin özeti.
    pub cipher_sha256: String,
}

/// Modeli bellekte okuyup şifreler, CEK'yi sarılı kaydeder ve paketi atomik yayımlar.
pub fn pack_model(options: PackOptions<'_>) -> Result<PackReport, PackError> {
    if !options.confirm_owned_model {
        return Err(PackError::OwnershipRejected);
    }
    ensure_absent(options.output)?;
    let mut manifest: ModelManifest =
        serde_json::from_slice(&read_metadata(options.manifest_path, MANIFEST_LIMIT)?)
            .map_err(|_| PackError::InvalidInput)?;
    let allow = OwnedModels::from_file(options.owned_models_path)?;
    check_ownership(&manifest, &allow, options.confirm_owned_model)?;
    // İndirici yalnız kökteki tek ONNX dosyasını kabul eder; alt yol oluşturulmaz.
    if manifest.schema_version != MODEL_SCHEMA_VERSION || !safe_model_path(&manifest.file.path) {
        return Err(PackError::InvalidInput);
    }
    manifest.file.sha256 = "0".repeat(64);
    manifest.file.size_bytes = 0;
    manifest.encrypted = true;
    manifest.validate().map_err(|_| PackError::InvalidInput)?;
    let mut id = PackageIdentity {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        key_id: "0".repeat(32),
        cipher_sha256: None,
    };
    id.validate().map_err(|_| PackError::InvalidInput)?;
    let reader: Box<dyn Read + '_> = match options.input {
        PackInput::File(path) => Box::new(File::open(path).map_err(|_| PackError::Io)?),
        PackInput::Reader(reader) => reader,
    };
    let plain = read_plain(reader, MODEL_LIMIT)?;
    let signer = key_file::read(options.signing_key_file).map_err(|_| PackError::InvalidInput)?;
    let vault =
        ModelVault::new(key_file::read_kek(options.kek_file).map_err(|_| PackError::InvalidInput)?);
    let cek = generate_content_key()?;
    id.key_id = generate_key_id()?;
    let mut staging = Staging::create(options.output)?;
    let model_path = staging.0.join(&manifest.file.path);
    let mut file = File::create_new(&model_path).map_err(|_| PackError::Io)?;
    seal_model(plain.as_slice(), plain.len() as u64, &mut file, &id, &cek)?;
    file.sync_all().map_err(|_| PackError::Io)?;
    drop(file);
    drop(plain);
    let mut file = File::open(&model_path).map_err(|_| PackError::Io)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    let mut size = 0_u64;
    loop {
        let count = file.read(&mut buffer).map_err(|_| PackError::Io)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        size += count as u64;
    }
    drop(file);
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut digest = String::with_capacity(64);
    for byte in hash.finalize().iter() {
        digest.push(char::from(DIGITS[usize::from(byte >> 4)]));
        digest.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    manifest.file.sha256 = digest.clone();
    manifest.file.size_bytes = size;
    manifest.validate().map_err(|_| PackError::InvalidInput)?;
    id.cipher_sha256 = Some(digest.clone());
    let db = Database::open(options.db).map_err(|_| PackError::Registration)?;
    db.register_model(
        &vault,
        &id,
        &cek,
        crate::now().map_err(|_| PackError::Registration)?,
    )
    .map_err(|_| PackError::Registration)?;
    // Bu noktadan sonraki her hata, değiştirilemeyen yetim kasa satırı bırakabilir.
    let publish = || -> Result<(), PackError> {
        let mut bytes =
            serde_json::to_vec_pretty(&manifest).map_err(|_| PackError::PublishIncomplete)?;
        bytes.push(b'\n');
        if bytes.len() > MANIFEST_LIMIT {
            return Err(PackError::PublishIncomplete);
        }
        write_new(&staging.0.join("manifest.json"), &bytes)?;
        let signature = sign_manifest(&bytes, &signer);
        write_new(&staging.0.join("manifest.sig"), signature.as_bytes())?;
        let trusted = TrustedKeys::from_hex(&[&signer.public_key_hex()])
            .map_err(|_| PackError::PublishIncomplete)?;
        verify_manifest(&bytes, signature.as_bytes(), &trusted)
            .map_err(|_| PackError::PublishIncomplete)?;
        ensure_absent(options.output)?;
        fs::rename(&staging.0, options.output).map_err(|_| PackError::PublishIncomplete)
    };
    publish().map_err(|_| PackError::PublishIncomplete)?;
    staging.1 = false;
    Ok(PackReport {
        output: options.output.to_path_buf(),
        name: id.name,
        version: id.version,
        key_id: id.key_id,
        cipher_sha256: digest,
    })
}

fn read_plain(reader: impl Read, limit: u64) -> Result<Zeroizing<Vec<u8>>, PackError> {
    let mut bytes = Zeroizing::new(Vec::new());
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PackError::Io)?;
    if bytes.len() as u64 > limit {
        return Err(ModelCryptoError::Limit.into());
    }
    if bytes.is_empty() {
        return Err(PackError::InvalidInput);
    }
    Ok(bytes)
}

fn read_metadata(path: &Path, limit: usize) -> Result<Vec<u8>, PackError> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| PackError::Io)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PackError::Io)?;
    if bytes.len() > limit {
        return Err(PackError::InvalidInput);
    }
    Ok(bytes)
}

fn safe_model_path(path: &str) -> bool {
    path.ends_with(".onnx")
        && !path.starts_with('.')
        && !path.contains(['/', '\\', ':'])
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn ensure_absent(path: &Path) -> Result<(), PackError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(PackError::InvalidInput),
        Err(_) => Err(PackError::Io),
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), PackError> {
    let mut file = File::create_new(path).map_err(|_| PackError::Io)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| PackError::Io)
}

struct Staging(PathBuf, bool);
impl Staging {
    fn create(output: &Path) -> Result<Self, PackError> {
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent = parent.canonicalize().map_err(|_| PackError::Io)?;
        let mut name = output
            .file_name()
            .ok_or(PackError::InvalidInput)?
            .to_os_string();
        name.push(format!(".staging-{}", generate_key_id()?));
        let path = parent.join(name);
        // create_dir atomik olarak yalnız yeni dizini oluşturur.
        fs::create_dir(&path).map_err(|_| PackError::Io)?;
        Ok(Self(path, true))
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        // Yol, oluşturulurken doğrulanmış üst dizinin doğrudan altındadır.
        if self.1 {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_plain_limit() {
        assert!(read_plain(&b"1234"[..], 4).is_ok());
        assert!(matches!(
            read_plain(&b"12345"[..], 4),
            Err(PackError::Crypto(ModelCryptoError::Limit))
        ));
    }
}
