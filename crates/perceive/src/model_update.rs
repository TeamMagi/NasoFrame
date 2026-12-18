use std::{
    cmp::Ordering,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use naso_contracts::{ModelVersions, UPDATE_SCHEMA_VERSION};
use naso_license::{TrustedKeys, verify_manifest};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{
    Error, ModelKeyAccess, ModelPackage, PerceiveStage, Provider,
    stage::{BUNDLED_MODEL_VERSION, validate_manifest},
};

const STATE_FILE: &str = "active.json";
const PAIR_PREFIX: &str = "pair-";
const STATE_LIMIT: u64 = 4096;
const MANIFEST_LIMIT: usize = 1024 * 1024;
const SIGNATURE_LIMIT: usize = 130;

/// Sunucudan alınan bir imzalı ONNX model paketinin üç dosyası.
pub struct DownloadedModel {
    /// İmzanın kapsadığı özgün JSON baytları.
    pub manifest: Vec<u8>,
    /// `manifest.sig` dosyasındaki Ed25519 imzası.
    pub signature: Vec<u8>,
    /// İmzalı manifestin özetiyle denetlenecek ONNX baytları.
    pub payload: Vec<u8>,
}

/// İki bağımlı algılama paketinin yerel etkin sürümü ve önceki sürümü.
pub struct ModelUpdateCache {
    root: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    directory: String,
    versions: ModelVersions,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema_version: u32,
    active: Option<Pair>,
    previous: Option<Pair>,
    rolled_back: Option<ModelVersions>,
}

impl ModelUpdateCache {
    /// Uygulamanın yerel veri dizini altında ayrılmış model deposunu seçer.
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
        }
    }

    /// Son başarılı etkinleştirmedeki sürümleri okur. İlk kurulumda `None` döner.
    pub fn active_versions(&self) -> Result<Option<ModelVersions>, Error> {
        Ok(self.state()?.active.map(|pair| pair.versions))
    }

    /// İki imzayı, ONNX dosya bütünlüğünü ve algılama sözleşmesini doğruladıktan
    /// sonra çifti tek bir işlemde etkinleştirir. Geçerli sürümü veya geri alınan
    /// aynı çifti yeniden kurduğunda `false` döner.
    pub fn install(
        &self,
        versions: ModelVersions,
        detector: DownloadedModel,
        landmarker: DownloadedModel,
        keys: &TrustedKeys,
    ) -> Result<bool, Error> {
        self.install_inner(versions, detector, landmarker, keys, None)
    }

    /// Şifreli çifti bellekte çözerek doğrular ve yalnız indirilen baytları saklar.
    pub fn install_protected(
        &self,
        versions: ModelVersions,
        detector: DownloadedModel,
        landmarker: DownloadedModel,
        keys: &TrustedKeys,
        access: &dyn ModelKeyAccess,
    ) -> Result<bool, Error> {
        self.install_inner(versions, detector, landmarker, keys, Some(access))
    }

    fn install_inner(
        &self,
        versions: ModelVersions,
        detector: DownloadedModel,
        landmarker: DownloadedModel,
        keys: &TrustedKeys,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<bool, Error> {
        let target = parse_versions(&versions)?;
        let _lock = self.lock()?;
        let mut state = self.state()?;
        let bundled = Version::parse(BUNDLED_MODEL_VERSION).map_err(|_| Error::Internal)?;
        let baseline = [bundled.clone(), bundled];
        let active = state
            .active
            .as_ref()
            .map(|pair| parse_versions(&pair.versions))
            .transpose()?;
        let relation = version_order(&target, active.as_ref().unwrap_or(&baseline));
        if relation.contains(&Ordering::Less) {
            return Err(Error::Incompatible);
        }
        if active.is_some() && relation == [Ordering::Equal; 2] {
            return Ok(false);
        }
        if let Some(rolled_back) = &state.rolled_back
            && version_order(&target, &parse_versions(rolled_back)?) == [Ordering::Equal; 2]
        {
            return Ok(false);
        }

        let directory = tempfile::Builder::new()
            .prefix(PAIR_PREFIX)
            .tempdir_in(&self.root)
            .map_err(|_| Error::Package)?;
        let name = directory
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::Package)?
            .to_owned();
        let pair = Pair {
            directory: name,
            versions,
        };
        write_model(directory.path(), true, detector, keys)?;
        write_model(directory.path(), false, landmarker, keys)?;
        self.validate_pair(&pair, keys, access)?;
        let obsolete = state.previous.take();
        state.previous = state.active.replace(pair);
        state.rolled_back = None;
        self.write_state(&state)?;
        let _saved = directory.keep();
        if let Some(obsolete) = obsolete {
            self.remove_pair(&obsolete);
        }
        Ok(true)
    }

    /// Önceki imzalı çifti yeniden doğrulayıp etkinleştirir. Önceki çift yoksa
    /// `false` döner. Açık oturumlar yeniden başlatılana kadar eski modeli kullanır.
    pub fn rollback(&self, keys: &TrustedKeys) -> Result<bool, Error> {
        self.rollback_inner(keys, None)
    }

    /// Önceki çifti güncel anahtar yetkisiyle doğrulayıp geri alır.
    pub fn rollback_protected(
        &self,
        keys: &TrustedKeys,
        access: &dyn ModelKeyAccess,
    ) -> Result<bool, Error> {
        self.rollback_inner(keys, Some(access))
    }

    fn rollback_inner(
        &self,
        keys: &TrustedKeys,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<bool, Error> {
        let _lock = self.lock()?;
        let mut state = self.state()?;
        let Some(previous) = state.previous.take() else {
            return Ok(false);
        };
        // State yalnız yerel kopyadır; doğrulama hatası kalıcı durumu değiştirmez.
        self.validate_pair(&previous, keys, access)?;
        let current = state.active.replace(previous).ok_or(Error::Package)?;
        state.rolled_back = Some(current.versions.clone());
        self.write_state(&state)?;
        self.remove_pair(&current);
        Ok(true)
    }

    /// Etkin çifti güncel güven anahtarlarıyla doğrular ve algılama oturumlarını açar.
    pub fn load_active(
        &self,
        keys: &TrustedKeys,
        provider: Provider,
    ) -> Result<Option<PerceiveStage>, Error> {
        self.load_active_inner(keys, provider, None)
    }

    /// Etkin çifti güncel anahtarla bellekte çözüp korumalı oturumları açar.
    pub fn load_active_protected(
        &self,
        keys: &TrustedKeys,
        provider: Provider,
        access: &dyn ModelKeyAccess,
    ) -> Result<Option<PerceiveStage>, Error> {
        self.load_active_inner(keys, provider, Some(access))
    }

    fn load_active_inner(
        &self,
        keys: &TrustedKeys,
        provider: Provider,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<Option<PerceiveStage>, Error> {
        let _lock = self.lock()?;
        let Some(pair) = self.state()?.active else {
            return Ok(None);
        };
        let location = self.pair_path(&pair)?;
        let detector = load_model(&location, true, &pair.versions.detector, keys, access)?;
        let landmarker = load_model(&location, false, &pair.versions.landmarker, keys, access)?;
        PerceiveStage::from_packages(&detector, &landmarker, provider).map(Some)
    }

    fn lock(&self) -> Result<File, Error> {
        fs::create_dir_all(&self.root).map_err(|_| Error::Package)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("cache.lock"))
            .map_err(|_| Error::Package)?;
        lock.lock().map_err(|_| Error::Package)?;
        Ok(lock)
    }

    fn state(&self) -> Result<State, Error> {
        let file = match File::open(self.root.join(STATE_FILE)) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(State {
                    schema_version: UPDATE_SCHEMA_VERSION,
                    active: None,
                    previous: None,
                    rolled_back: None,
                });
            }
            Err(_) => return Err(Error::Package),
        };
        if !file.metadata().map_err(|_| Error::Package)?.is_file() {
            return Err(Error::Package);
        }
        let mut bytes = Vec::new();
        file.take(STATE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Package)?;
        if bytes.len() as u64 > STATE_LIMIT {
            return Err(Error::Package);
        }
        let state: State = serde_json::from_slice(&bytes).map_err(|_| Error::Package)?;
        if state.schema_version != UPDATE_SCHEMA_VERSION
            || (state.active.is_none() && state.previous.is_some())
            || (state.active.as_ref().zip(state.previous.as_ref()))
                .is_some_and(|(active, previous)| active.directory == previous.directory)
        {
            return Err(Error::Package);
        }
        for pair in state.active.iter().chain(state.previous.iter()) {
            if !safe_pair_name(&pair.directory) {
                return Err(Error::Package);
            }
            parse_versions(&pair.versions)?;
        }
        if let Some(rolled_back) = &state.rolled_back {
            parse_versions(rolled_back)?;
        }
        Ok(state)
    }

    fn write_state(&self, state: &State) -> Result<(), Error> {
        let bytes = serde_json::to_vec(state).map_err(|_| Error::Package)?;
        if bytes.len() as u64 > STATE_LIMIT {
            return Err(Error::Package);
        }
        let mut temporary =
            tempfile::NamedTempFile::new_in(&self.root).map_err(|_| Error::Package)?;
        temporary.write_all(&bytes).map_err(|_| Error::Package)?;
        temporary.as_file().sync_all().map_err(|_| Error::Package)?;
        // Okuyucular ya eski çifti ya da tamamen doğrulanmış yeni çifti görür.
        temporary
            .persist(self.root.join(STATE_FILE))
            .map_err(|_| Error::Package)?;
        Ok(())
    }

    fn pair_path(&self, pair: &Pair) -> Result<PathBuf, Error> {
        if !safe_pair_name(&pair.directory) {
            return Err(Error::Package);
        }
        let expected = self
            .root
            .canonicalize()
            .map_err(|_| Error::Package)?
            .join(&pair.directory);
        let actual = expected.canonicalize().map_err(|_| Error::Package)?;
        if actual != expected || !actual.is_dir() {
            return Err(Error::Package);
        }
        Ok(actual)
    }

    fn remove_pair(&self, pair: &Pair) {
        if let Ok(directory) = self.pair_path(pair) {
            // Yalnız kendi deposunun doğrulanmış doğrudan alt dizini temizlenir.
            let _ = fs::remove_dir_all(directory);
        }
    }

    fn validate_pair(
        &self,
        pair: &Pair,
        keys: &TrustedKeys,
        access: Option<&dyn ModelKeyAccess>,
    ) -> Result<(), Error> {
        let location = self.pair_path(pair)?;
        for (detector, version) in [
            (true, &pair.versions.detector),
            (false, &pair.versions.landmarker),
        ] {
            let package = load_model(&location, detector, version, keys, access)?;
            validate_manifest(package.manifest(), detector)?;
        }
        Ok(())
    }
}

fn safe_pair_name(value: &str) -> bool {
    value.strip_prefix(PAIR_PREFIX).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 32
            && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn parse_versions(versions: &ModelVersions) -> Result<[Version; 2], Error> {
    Ok([
        Version::parse(&versions.detector).map_err(|_| Error::Incompatible)?,
        Version::parse(&versions.landmarker).map_err(|_| Error::Incompatible)?,
    ])
}

fn version_order(left: &[Version; 2], right: &[Version; 2]) -> [Ordering; 2] {
    [
        left[0].cmp_precedence(&right[0]),
        left[1].cmp_precedence(&right[1]),
    ]
}

fn names(detector: bool) -> (&'static str, &'static str) {
    if detector {
        ("face_detector", "face_detector.onnx")
    } else {
        ("face_landmarker", "face_landmarker.onnx")
    }
}

fn write_model(
    directory: &Path,
    detector: bool,
    download: DownloadedModel,
    keys: &TrustedKeys,
) -> Result<(), Error> {
    if download.manifest.len() > MANIFEST_LIMIT
        || download.signature.len() > SIGNATURE_LIMIT
        || download.payload.is_empty()
    {
        return Err(Error::Integrity);
    }
    verify_manifest(&download.manifest, &download.signature, keys).map_err(|_| Error::Signature)?;
    let (name, file_name) = names(detector);
    let directory = directory.join(name);
    fs::create_dir(&directory).map_err(|_| Error::Package)?;
    for (path, bytes) in [
        ("manifest.json", download.manifest),
        ("manifest.sig", download.signature),
        (file_name, download.payload),
    ] {
        let mut file = File::create_new(directory.join(path)).map_err(|_| Error::Package)?;
        file.write_all(&bytes).map_err(|_| Error::Package)?;
        file.sync_all().map_err(|_| Error::Package)?;
    }
    Ok(())
}

fn load_model(
    directory: &Path,
    detector: bool,
    version: &str,
    keys: &TrustedKeys,
    access: Option<&dyn ModelKeyAccess>,
) -> Result<ModelPackage, Error> {
    let (name, file_name) = names(detector);
    let directory = directory.join(name);
    if directory.canonicalize().map_err(|_| Error::Package)? != directory {
        return Err(Error::Package);
    }
    let model = match access {
        Some(access) => ModelPackage::load_protected(directory, keys, access)?,
        None => ModelPackage::load(directory, keys)?,
    };
    let manifest = model.manifest();
    if manifest.name != name
        || manifest.version != version
        || manifest.file.path != file_name
        || model.bytes.is_empty()
    {
        return Err(Error::Incompatible);
    }
    Ok(model)
}

#[cfg(test)]
#[path = "model_update_tests.rs"]
mod tests;
