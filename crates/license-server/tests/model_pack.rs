//! Model üretim aracının yalnız sentetik veri kullanan disk ve süreç testleri.

use naso_contracts::{ModelManifest, PackageIdentity};
use naso_license::{TrustedKeys, open_model, verify_manifest};
use naso_license_server::{
    Database, ModelVault, key_file,
    pack::{
        OwnedModels, PackError, PackInput, PackOptions, PackReport, check_ownership, pack_model,
    },
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
    process::{Command, Stdio},
};
use zeroize::Zeroizing;

const MARKER: &[u8] =
    b"SENTETIK_TENSOR_0123456789_abcdefghijklmnopqrstuvwxyz_ABCDEFGHIJKLMNOPQRSTUVWXYZ_9876543210";

struct Fixture {
    dir: tempfile::TempDir,
    manifest: PathBuf,
    input: PathBuf,
    output: PathBuf,
    db: PathBuf,
    kek: PathBuf,
    signing: PathBuf,
    allow: PathBuf,
    public: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let manifest = root.join("metadata.json");
        let input = root.join("plain.bin");
        let output = root.join("package");
        let db = root.join("vault.sqlite");
        let kek = root.join("kek");
        let signing = root.join("signing");
        let allow = root.join("owned.json");
        key_file::generate_kek(&kek).unwrap();
        let public = key_file::generate(&signing).unwrap();
        fs::write(&input, MARKER.repeat(20)).unwrap();
        fs::write(&allow, br#"{"models":["synthetic"]}"#).unwrap();
        let metadata = serde_json::json!({
            "schema_version":1, "name":"synthetic", "version":"1.0",
            "file":{"path":"synthetic.onnx", "sha256":"", "size_bytes":0},
            "inputs":[], "outputs":[],
            "preprocess":{"width":1,"height":1,"color":"rgb","layout":"nchw","pixel_scale":1.0,"mean":[0.0,0.0,0.0],"std":[1.0,1.0,1.0]},
            "license":{"code":"proprietary","weights":"proprietary","training_data":"owned","attribution":null}, "encrypted":false
        });
        fs::write(&manifest, serde_json::to_vec(&metadata).unwrap()).unwrap();
        Self {
            dir,
            manifest,
            input,
            output,
            db,
            kek,
            signing,
            allow,
            public,
        }
    }
    fn options(&self, confirmed: bool, reader: bool) -> PackOptions<'_> {
        PackOptions {
            manifest_path: &self.manifest,
            input: if reader {
                PackInput::Reader(Box::new(Cursor::new(MARKER.repeat(20))))
            } else {
                PackInput::File(&self.input)
            },
            output: &self.output,
            db: &self.db,
            kek_file: &self.kek,
            signing_key_file: &self.signing,
            owned_models_path: &self.allow,
            confirm_owned_model: confirmed,
        }
    }
    fn pack(&self) -> PackReport {
        pack_model(self.options(true, false)).unwrap()
    }
    fn metadata(&self) -> ModelManifest {
        serde_json::from_slice(&fs::read(&self.manifest).unwrap()).unwrap()
    }
    fn save(&self, manifest: &ModelManifest) {
        fs::write(&self.manifest, serde_json::to_vec(manifest).unwrap()).unwrap();
    }
    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.db).unwrap()
    }
    fn count(&self) -> i64 {
        if !self.db.exists() {
            return 0;
        }
        self.sql()
            .query_row("SELECT count(*) FROM model_keys", [], |r| r.get(0))
            .unwrap()
    }
    fn no_staging(&self) {
        assert!(!fs::read_dir(self.dir.path()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".staging-")
        }));
    }
    fn rejected(&self) {
        assert!(matches!(
            pack_model(self.options(true, false)),
            Err(PackError::OwnershipRejected)
        ));
        assert!(!self.output.exists());
        assert_eq!(self.count(), 0);
        self.no_staging();
    }
    fn identity(report: &PackReport) -> PackageIdentity {
        PackageIdentity {
            name: report.name.clone(),
            version: report.version.clone(),
            key_id: report.key_id.clone(),
            cipher_sha256: Some(report.cipher_sha256.clone()),
        }
    }
    fn cek(&self, report: &PackReport) -> Zeroizing<[u8; 32]> {
        let wrapped: Vec<u8> = self
            .sql()
            .query_row("SELECT wrapped FROM model_keys", [], |r| r.get(0))
            .unwrap();
        ModelVault::new(key_file::read_kek(&self.kek).unwrap())
            .unwrap(&Self::identity(report), &wrapped)
            .unwrap()
    }
    fn files(&self) -> Vec<Vec<u8>> {
        ["manifest.json", "manifest.sig", "synthetic.onnx"]
            .iter()
            .map(|p| fs::read(self.output.join(p)).unwrap())
            .collect()
    }
    fn binary(&self, confirmed: bool) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_naso-model-pack"));
        for (flag, path) in [
            ("--manifest", &self.manifest),
            ("--output", &self.output),
            ("--db", &self.db),
            ("--kek-file", &self.kek),
            ("--signing-key", &self.signing),
            ("--owned-models", &self.allow),
        ] {
            command.arg(flag).arg(path);
        }
        command.arg("--input-stdin");
        if confirmed {
            command.arg("--confirm-owned-model");
        }
        command
    }
}

fn absent(bytes: &[u8], secret: &[u8]) {
    assert!(!bytes.windows(secret.len()).any(|v| v == secret));
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn disk_package_is_not_plain_onnx() {
    let f = Fixture::new();
    let report = f.pack();
    let files = f.files();
    for file in &files {
        absent(file, MARKER);
    }
    assert!(files[2].starts_with(b"NASOMPK1"));
    let manifest: ModelManifest = serde_json::from_slice(&files[0]).unwrap();
    assert!(manifest.encrypted);
    manifest.validate().unwrap();
    assert_eq!(manifest.file.sha256, hex(&Sha256::digest(&files[2])));
    assert_eq!(manifest.file.size_bytes, files[2].len() as u64);
    verify_manifest(
        &files[0],
        &files[1],
        &TrustedKeys::from_hex(&[&f.public]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        open_model(&files[2], &Fixture::identity(&report), &f.cek(&report))
            .unwrap()
            .as_slice(),
        MARKER.repeat(20)
    );
    assert_eq!(fs::read_dir(&f.output).unwrap().count(), 3);
    f.no_staging();
}

#[test]
fn vault_never_persists_raw_cek() {
    let f = Fixture::new();
    let report = f.pack();
    let cek = f.cek(&report);
    let text = Zeroizing::new(hex(cek.as_slice()));
    for file in f.files() {
        absent(&file, cek.as_slice());
        absent(&file, text.as_bytes());
    }
    for suffix in ["", "-wal", "-journal", "-shm"] {
        let path = PathBuf::from(format!("{}{suffix}", f.db.display()));
        if path.exists() {
            let bytes = fs::read(path).unwrap();
            absent(&bytes, cek.as_slice());
            absent(&bytes, text.as_bytes());
        }
    }
}

#[test]
fn missing_confirmation_rejected() {
    let f = Fixture::new();
    assert!(matches!(
        pack_model(f.options(false, false)),
        Err(PackError::OwnershipRejected)
    ));
    assert!(!f.output.exists());
    assert_eq!(f.count(), 0);
    f.no_staging();
}

#[test]
fn flame_and_cc_by_rejected_despite_confirmation() {
    let blocked = [
        "FLAME",
        "CC-BY",
        "cc by",
        "ccby",
        "Creative Commons",
        "MICA",
        "BFM",
        "Basel Face",
        "non-commercial",
        "noncommercial",
        "research-only",
        "AGPL",
        "unknown",
        "belirsiz",
        "TBD",
    ];
    for field in [
        "code",
        "weights",
        "training_data",
        "attribution",
        "name",
        "path",
    ] {
        for word in blocked {
            let f = Fixture::new();
            let mut manifest = f.metadata();
            match field {
                "code" => manifest.license.code = word.into(),
                "weights" => manifest.license.weights = word.into(),
                "training_data" => manifest.license.training_data = word.into(),
                "attribution" => manifest.license.attribution = Some(word.into()),
                "name" => {
                    manifest.name = word.into();
                    fs::write(
                        &f.allow,
                        serde_json::to_vec(&serde_json::json!({"models":[word]})).unwrap(),
                    )
                    .unwrap();
                }
                _ => manifest.file.path = format!("{word}.onnx"),
            }
            f.save(&manifest);
            f.rejected();
        }
    }
    for field in ["code", "weights", "training_data", "attribution"] {
        let f = Fixture::new();
        let mut manifest = f.metadata();
        match field {
            "code" => manifest.license.code = " ".into(),
            "weights" => manifest.license.weights.clear(),
            "training_data" => manifest.license.training_data = "\t".into(),
            _ => manifest.license.attribution = Some("Üçüncü taraf".into()),
        }
        f.save(&manifest);
        f.rejected();
    }
}

#[test]
fn name_not_in_allowlist_rejected() {
    let f = Fixture::new();
    fs::write(&f.allow, br#"{"models":["Synthetic"]}"#).unwrap();
    f.rejected();
}

#[test]
fn empty_allowlist_rejects_all() {
    let f = Fixture::new();
    fs::write(&f.allow, br#"{"models":[]}"#).unwrap();
    f.rejected();
}

#[test]
fn ownership_gate_is_directly_testable() {
    let f = Fixture::new();
    let manifest = f.metadata();
    let allow = OwnedModels::from_json(br#"{"models":["synthetic"]}"#).unwrap();
    assert!(check_ownership(&manifest, &allow, true).is_ok());
    assert!(check_ownership(&manifest, &allow, false).is_err());
    assert!(OwnedModels::from_json(&vec![b' '; 65537]).is_err());
    assert!(OwnedModels::from_json(b"\xff").is_err());
}

#[test]
fn failed_registration_never_publishes() {
    let f = Fixture::new();
    let id = PackageIdentity {
        name: "synthetic".into(),
        version: "1.0".into(),
        key_id: "ab".repeat(16),
        cipher_sha256: Some("cd".repeat(32)),
    };
    let vault = ModelVault::new(key_file::read_kek(&f.kek).unwrap());
    Database::open(&f.db)
        .unwrap()
        .register_model(&vault, &id, &Zeroizing::new([7; 32]), 42)
        .unwrap();
    let before: Vec<u8> = f
        .sql()
        .query_row("SELECT wrapped FROM model_keys", [], |r| r.get(0))
        .unwrap();
    assert!(matches!(
        pack_model(f.options(true, false)),
        Err(PackError::Registration)
    ));
    assert!(!f.output.exists());
    f.no_staging();
    assert_eq!(f.count(), 1);
    let after: Vec<u8> = f
        .sql()
        .query_row("SELECT wrapped FROM model_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(*vault.unwrap(&id, &after).unwrap(), [7; 32]);
}

#[test]
fn existing_output_dir_rejected() {
    let f = Fixture::new();
    fs::create_dir(&f.output).unwrap();
    fs::write(f.output.join("keep"), b"koru").unwrap();
    assert!(matches!(
        pack_model(f.options(true, false)),
        Err(PackError::InvalidInput)
    ));
    assert_eq!(fs::read(f.output.join("keep")).unwrap(), b"koru");
    assert_eq!(f.count(), 0);
    f.no_staging();
}

#[test]
fn oversized_manifest_or_bad_schema_rejected() {
    for oversized in [false, true] {
        let f = Fixture::new();
        if oversized {
            fs::write(&f.manifest, vec![b' '; 1024 * 1024 + 1]).unwrap();
        } else {
            let mut manifest = f.metadata();
            manifest.schema_version = 2;
            f.save(&manifest);
        }
        assert!(matches!(
            pack_model(f.options(true, false)),
            Err(PackError::InvalidInput)
        ));
        assert!(!f.output.exists());
        assert_eq!(f.count(), 0);
        f.no_staging();
    }
}

#[test]
fn oversized_signed_manifest_leaves_only_orphan_vault_record() {
    let f = Fixture::new();
    let mut manifest = f.metadata();
    manifest.license.code.clear();
    let overhead = serde_json::to_vec(&manifest).unwrap().len();
    manifest.license.code = "x".repeat(1024 * 1024 - overhead);
    f.save(&manifest);
    assert!(matches!(
        pack_model(f.options(true, false)),
        Err(PackError::PublishIncomplete)
    ));
    assert!(!f.output.exists());
    assert_eq!(f.count(), 1);
    f.no_staging();
}

#[test]
fn binary_end_to_end_and_no_secret_in_output() {
    let f = Fixture::new();
    let mut child = f
        .binary(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&MARKER.repeat(20))
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    assert!(result.stderr.is_empty());
    let manifest: ModelManifest =
        serde_json::from_slice(&fs::read(f.output.join("manifest.json")).unwrap()).unwrap();
    let report = PackReport {
        output: f.output.clone(),
        name: manifest.name,
        version: manifest.version,
        key_id: String::from_utf8(result.stdout.clone())
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .strip_prefix("key_id: ")
            .unwrap()
            .into(),
        cipher_sha256: manifest.file.sha256,
    };
    let cek = f.cek(&report);
    for bytes in [&result.stdout, &result.stderr] {
        absent(bytes, hex(cek.as_slice()).as_bytes());
        absent(bytes, fs::read(&f.kek).unwrap().as_slice());
        absent(bytes, fs::read(&f.signing).unwrap().as_slice());
    }
    verify_manifest(
        &fs::read(f.output.join("manifest.json")).unwrap(),
        &fs::read(f.output.join("manifest.sig")).unwrap(),
        &TrustedKeys::from_hex(&[&f.public]).unwrap(),
    )
    .unwrap();
    let missing = Fixture::new();
    let result = missing.binary(false).output().unwrap();
    assert!(!result.status.success());
    assert!(!missing.output.exists());
    assert_eq!(missing.count(), 0);
}

#[test]
fn stdin_input_matches_file_input() {
    for reader in [false, true] {
        let f = Fixture::new();
        let report = pack_model(f.options(true, reader)).unwrap();
        let bytes = fs::read(f.output.join("synthetic.onnx")).unwrap();
        assert_eq!(
            open_model(&bytes, &Fixture::identity(&report), &f.cek(&report))
                .unwrap()
                .as_slice(),
            fs::read(&f.input).unwrap()
        );
    }
}

#[test]
fn binary_rejects_duplicate_unknown_and_conflicting_flags() {
    for extra in [
        vec!["--input-stdin"],
        vec!["--confirm-owned-model"],
        vec!["--unknown"],
        vec!["--input", "unused"],
    ] {
        let f = Fixture::new();
        let result = f.binary(true).args(extra).output().unwrap();
        assert!(!result.status.success());
        assert!(!f.output.exists());
        assert_eq!(f.count(), 0);
    }
}

#[test]
fn unsafe_model_paths_rejected_before_writing() {
    for path in [
        "../other.onnx",
        "nested/model.onnx",
        "manifest.json",
        "C:\\model.onnx",
        "/model.onnx",
    ] {
        let f = Fixture::new();
        let mut manifest = f.metadata();
        manifest.file.path = path.into();
        f.save(&manifest);
        assert!(matches!(
            pack_model(f.options(true, false)),
            Err(PackError::InvalidInput)
        ));
        assert!(!f.output.exists());
        assert_eq!(f.count(), 0);
        f.no_staging();
    }
}
