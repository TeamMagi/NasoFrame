use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use naso_contracts::ModelManifest;
use naso_license::{TrustedKeys, verify_manifest};
use sha2::{Digest, Sha256};

use crate::Error;

const MAX_MANIFEST: u64 = 1024 * 1024;

/// İmzası ve bütünlüğü doğrulanmış, bellekte tutulan model paketi.
pub struct ModelPackage {
    pub(crate) manifest: ModelManifest,
    pub(crate) bytes: Vec<u8>,
}

impl ModelPackage {
    /// Manifesti önce imza ile, ardından sözleşme ve model özetiyle doğrular.
    pub fn load(directory: impl AsRef<Path>, keys: &TrustedKeys) -> Result<Self, Error> {
        let root = directory
            .as_ref()
            .canonicalize()
            .map_err(|_| Error::Package)?;
        let manifest_bytes = read_bounded(&root.join("manifest.json"), MAX_MANIFEST)?;
        let signature = read_bounded(&root.join("manifest.sig"), 130)?;
        verify_manifest(&manifest_bytes, &signature, keys).map_err(|_| Error::Signature)?;
        let manifest: ModelManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|_| Error::Package)?;
        manifest.validate().map_err(|_| Error::Incompatible)?;
        if manifest.encrypted {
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
        // Aynı açık tanıtıcıdan okunan baytlar hem doğrulanır hem oturuma verilir.
        let bytes = read_bounded(&path, manifest.file.size_bytes)?;
        if bytes.len() as u64 != manifest.file.size_bytes
            || Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                != manifest.file.sha256
        {
            return Err(Error::Integrity);
        }
        crate::onnx::check_self_contained(&bytes)?;
        Ok(Self { manifest, bytes })
    }

    /// Kök/ad/sürüm paketini açar ve imzalanmış kimliğin eşleşmesini denetler.
    pub fn load_version(
        root: impl AsRef<Path>,
        name: &str,
        version: &str,
        keys: &TrustedKeys,
    ) -> Result<Self, Error> {
        if !safe_component(name) || !safe_component(version) {
            return Err(Error::Package);
        }
        let root = root.as_ref().canonicalize().map_err(|_| Error::Package)?;
        let directory = root
            .join(name)
            .join(version)
            .canonicalize()
            .map_err(|_| Error::Package)?;
        if !directory.starts_with(&root) {
            return Err(Error::Package);
        }
        let package = Self::load(directory, keys)?;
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
