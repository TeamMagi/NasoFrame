use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use naso_contracts::{ModelManifest, PackageIdentity};
use naso_license::{ModelKeyError, TrustedKeys, parse_header, verify_manifest};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::protection::{enforce_policy, unix_now};
use crate::{Error, ModelKeyAccess, REQUIRE_ENCRYPTED_MODELS};

const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_ENVELOPE: u64 = 513 * 1024 * 1024;

/// İmzası ve bütünlüğü doğrulanmış, bellekte tutulan model paketi.
pub struct ModelPackage {
    pub(crate) manifest: ModelManifest,
    pub(crate) bytes: Zeroizing<Vec<u8>>,
    pub(crate) protected: bool,
}

impl ModelPackage {
    /// Manifesti önce imza ile, ardından sözleşme ve model özetiyle doğrular.
    pub fn load(directory: impl AsRef<Path>, keys: &TrustedKeys) -> Result<Self, Error> {
        Self::load_inner(directory.as_ref(), keys, None)
    }

    /// Paketi doğrular, lisans yetkisiyle yalnız bellekte çözer ve politikayı uygular.
    pub fn load_protected(
        directory: impl AsRef<Path>,
        keys: &TrustedKeys,
        access: &dyn ModelKeyAccess,
    ) -> Result<Self, Error> {
        Self::load_inner(directory.as_ref(), keys, Some(access))
    }

    fn load_inner(
        directory: &Path,
        keys: &TrustedKeys,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<Self, Error> {
        let root = directory.canonicalize().map_err(|_| Error::Package)?;
        let manifest_bytes = read_bounded(&root.join("manifest.json"), MAX_MANIFEST)?;
        let signature = read_bounded(&root.join("manifest.sig"), 130)?;
        verify_manifest(&manifest_bytes, &signature, keys).map_err(|_| Error::Signature)?;
        let manifest: ModelManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|_| Error::Package)?;
        manifest.validate().map_err(|_| Error::Incompatible)?;
        if manifest.encrypted && access.is_none() {
            return Err(Error::Incompatible);
        }
        let relative = Path::new(&manifest.file.path);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(Error::Package);
        }
        let path = root
            .join(relative)
            .canonicalize()
            .map_err(|_| Error::Package)?;
        if !path.starts_with(&root) {
            return Err(Error::Package);
        }
        if access.is_some() {
            enforce_policy(manifest.encrypted, REQUIRE_ENCRYPTED_MODELS)?;
        }
        if manifest.encrypted && manifest.file.size_bytes > MAX_ENVELOPE {
            return Err(Error::Integrity);
        }
        // Aynı açık tanıtıcıdan okunan baytlar hem doğrulanır hem oturuma verilir.
        let bytes = read_bounded(&path, manifest.file.size_bytes)?;
        let mut checksum = String::with_capacity(64);
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        for byte in Sha256::digest(&bytes) {
            checksum.push(char::from(DIGITS[usize::from(byte >> 4)]));
            checksum.push(char::from(DIGITS[usize::from(byte & 15)]));
        }
        if bytes.len() as u64 != manifest.file.size_bytes || checksum != manifest.file.sha256 {
            return Err(Error::Integrity);
        }
        let bytes = if manifest.encrypted {
            let header = parse_header(&bytes).map_err(|_| Error::Decryption)?;
            let identity = PackageIdentity {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                key_id: header.key_id,
                cipher_sha256: Some(manifest.file.sha256.clone()),
            };
            let lease = access.ok_or(Error::Incompatible)?.acquire(&identity)?;
            lease
                .decrypt_model(&bytes, &identity, unix_now()?)
                .map_err(|error| match error {
                    ModelKeyError::Expired => Error::LicenseDenied,
                    _ => Error::Decryption,
                })?
        } else {
            Zeroizing::new(bytes)
        };
        crate::onnx::check_self_contained(&bytes)?;
        if manifest.encrypted && bytes.is_empty() {
            return Err(Error::Incompatible);
        }
        Ok(Self {
            protected: manifest.encrypted,
            manifest,
            bytes,
        })
    }

    /// Kök/ad/sürüm paketini açar ve imzalanmış kimliğin eşleşmesini denetler.
    pub fn load_version(
        root: impl AsRef<Path>,
        name: &str,
        version: &str,
        keys: &TrustedKeys,
    ) -> Result<Self, Error> {
        Self::load_version_inner(root.as_ref(), name, version, keys, None)
    }

    /// Kök/ad/sürüm paketini korumalı yükler ve imzalanmış kimliği denetler.
    pub fn load_version_protected(
        root: impl AsRef<Path>,
        name: &str,
        version: &str,
        keys: &TrustedKeys,
        access: &dyn ModelKeyAccess,
    ) -> Result<Self, Error> {
        Self::load_version_inner(root.as_ref(), name, version, keys, Some(access))
    }

    fn load_version_inner(
        root: &Path,
        name: &str,
        version: &str,
        keys: &TrustedKeys,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<Self, Error> {
        if !safe_component(name) || !safe_component(version) {
            return Err(Error::Package);
        }
        let root = root.canonicalize().map_err(|_| Error::Package)?;
        let directory = root
            .join(name)
            .join(version)
            .canonicalize()
            .map_err(|_| Error::Package)?;
        if !directory.starts_with(&root) {
            return Err(Error::Package);
        }
        let package = Self::load_inner(&directory, keys, access)?;
        if package.manifest.name != name || package.manifest.version != version {
            return Err(Error::Incompatible);
        }
        Ok(package)
    }

    /// Doğrulanmış manifesti döndürür; değiştirilebilir erişim verilmez.
    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && !value.ends_with('.')
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        // Windows aygıt adları normal yol bileşeni değildir.
        && !matches!(value.split('.').next().unwrap_or("").to_ascii_uppercase().as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9" |
            "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9")
}

fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>, Error> {
    let file = File::open(path).map_err(|_| Error::Package)?;
    if !file.metadata().map_err(|_| Error::Package)?.is_file() {
        return Err(Error::Package);
    }
    let mut bytes = Vec::new();
    file.take(maximum.checked_add(1).ok_or(Error::Package)?)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Package)?;
    if bytes.len() as u64 > maximum {
        return Err(Error::Integrity);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use crate::protected_fixture::{Fixture, Missing, model, now};

    #[test]
    fn korumali_paket_baytlari_sentetik_modelle_eslesir() {
        let plain = zeroize::Zeroizing::new(model());
        let fixture = Fixture::new(&plain, true);
        assert!(matches!(
            fixture.load(&Missing),
            Err(super::Error::KeyUnavailable)
        ));
        let package = fixture.load(&fixture.access(now())).unwrap();
        assert!(package.manifest.encrypted);
        assert!(package.protected);
        assert_eq!(package.bytes.len(), plain.len());
        // Başarısızlık çıktısına düz model baytları yazılmaz.
        assert!(package.bytes.as_slice() == plain.as_slice());
        let fixture = Fixture::new(&plain, false);
        let package = super::ModelPackage::load(fixture.path(), &fixture.keys).unwrap();
        assert!(!package.protected);
    }
}
