//! SAM-7 için yalnız sentetik, çalışma anında oluşturulan ONNX paketleri.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use naso_contracts::{ErrorCode, ErrorInfo, ModelManifest};
use naso_license::{SigningKey, TrustedKeys, generate_key_file, sign_manifest, sign_package};
use naso_perceive::{
    Error, ModelPackage, ModelSession, Provider, Tensor, TensorData, init_runtime_from_env,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    key: SigningKey,
    keys: TrustedKeys,
    manifest: ModelManifest,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let key = SigningKey::from_hex(&"31".repeat(32)).unwrap();
        let keys = TrustedKeys::from_hex(&[&key.public_key_hex()]).unwrap();
        let bytes = model();
        let manifest: ModelManifest = serde_json::from_value(json!({
            "schema_version": 1, "name": "sentetik", "version": "1.0",
            "file": {"path": "model.onnx", "sha256": checksum(&bytes), "size_bytes": bytes.len()},
            "inputs": [{"name": "x", "dtype": "f32", "shape": [null, 2]}],
            "outputs": [{"name": "y", "dtype": "f32", "shape": [null, 2]}],
            "preprocess": {"width": 2, "height": 2, "color": "rgb", "layout": "nchw", "pixel_scale": 1.0,
                "mean": [0.0, 0.0, 0.0], "std": [1.0, 1.0, 1.0]},
            "license": {"code": "MIT", "weights": "CC0", "training_data": "sentetik", "attribution": null},
            "encrypted": false
        })).unwrap();
        fs::write(directory.path().join("model.onnx"), bytes).unwrap();
        let fixture = Self {
            directory,
            key,
            keys,
            manifest,
        };
        fixture.write_manifest();
        fixture
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }

    fn write_manifest(&self) {
        let bytes = serde_json::to_vec(&self.manifest).unwrap();
        self.write_signed(&bytes);
    }

    fn write_signed(&self, bytes: &[u8]) {
        fs::write(self.path().join("manifest.json"), bytes).unwrap();
        fs::write(
            self.path().join("manifest.sig"),
            sign_manifest(bytes, &self.key),
        )
        .unwrap();
    }

    fn load(&self) -> Result<ModelPackage, Error> {
        ModelPackage::load(self.path(), &self.keys)
    }
}

// Küçük protobuf yazıcısı: .onnx fikstürü diskte veya Git'te tutulmaz.
fn varint(mut value: u64) -> Vec<u8> {
    let mut result = Vec::new();
    while value >= 128 {
        result.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    result.push(value as u8);
    result
}

fn integer(field: u64, value: u64) -> Vec<u8> {
    [varint(field << 3), varint(value)].concat()
}

fn message(field: u64, value: &[u8]) -> Vec<u8> {
    [
        varint((field << 3) | 2),
        varint(value.len() as u64),
        value.to_vec(),
    ]
    .concat()
}

fn value_info(name: &str) -> Vec<u8> {
    let dimensions = [
        message(1, &message(2, b"batch")),
        message(1, &integer(1, 2)),
    ]
    .concat();
    let tensor_type = [integer(1, 1), message(2, &dimensions)].concat();
    [
        message(1, name.as_bytes()),
        message(2, &message(1, &tensor_type)),
    ]
    .concat()
}

fn model() -> Vec<u8> {
    let node = [
        message(1, b"x"),
        message(1, b"x"),
        message(2, b"y"),
        message(4, b"Add"),
    ]
    .concat();
    let graph = [
        message(1, &node),
        message(2, b"sentetik"),
        message(11, &value_info("x")),
        message(12, &value_info("y")),
    ]
    .concat();
    [
        integer(1, 8),
        message(7, &graph),
        message(8, &integer(2, 17)),
    ]
    .concat()
}

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn runtime() -> bool {
    if std::env::var_os("ORT_DYLIB_PATH").is_none_or(|value| value.is_empty()) {
        assert_ne!(
            std::env::var("NASO_REQUIRE_ORT").as_deref(),
            Ok("1"),
            "ORT_DYLIB_PATH zorunlu fakat tanımlı değil"
        );
        eprintln!("ORT_DYLIB_PATH yok; ONNX Runtime testi atlandı");
        return false;
    }
    init_runtime_from_env().expect("Belirtilen ONNX Runtime yüklenemedi");
    true
}

#[test]
fn gecerli_paket_runtime_olmadan_yuklenir() {
    let fixture = Fixture::new();
    assert_eq!(fixture.load().unwrap().manifest(), &fixture.manifest);
}

#[test]
fn imzasiz_yanlis_anahtar_ve_kurcalanmis_manifest_reddedilir() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.path().join("manifest.sig")).unwrap();
    assert!(fixture.load().is_err());
    fixture.write_manifest();
    let other = SigningKey::from_hex(&"42".repeat(32)).unwrap();
    let keys = TrustedKeys::from_hex(&[&other.public_key_hex()]).unwrap();
    assert!(matches!(
        ModelPackage::load(fixture.path(), &keys),
        Err(Error::Signature)
    ));
    fs::write(fixture.path().join("manifest.json"), b"gecersiz JSON").unwrap();
    assert!(
        matches!(fixture.load(), Err(Error::Signature)),
        "JSON ayrıştırılmadan imza reddedilmeli"
    );
}

#[test]
fn imzali_gecersiz_json_ve_asiri_buyuk_manifest_reddedilir() {
    let fixture = Fixture::new();
    fixture.write_signed(b"{");
    assert!(matches!(fixture.load(), Err(Error::Package)));
    fixture.write_signed(&vec![b' '; 1024 * 1024 + 1]);
    assert!(fixture.load().is_err());
}

#[test]
fn model_ozeti_ve_boyutu_dogrulanir() {
    let mut fixture = Fixture::new();
    let mut bytes = model();
    bytes[1] ^= 1;
    fs::write(fixture.path().join("model.onnx"), &bytes).unwrap();
    assert!(matches!(fixture.load(), Err(Error::Integrity)));
    fs::write(fixture.path().join("model.onnx"), model()).unwrap();
    fixture.manifest.file.size_bytes += 1;
    fixture.write_manifest();
    assert!(matches!(fixture.load(), Err(Error::Integrity)));
    fixture.manifest.file.size_bytes -= 2;
    fixture.write_manifest();
    assert!(matches!(fixture.load(), Err(Error::Integrity)));
}

#[test]
fn yol_kacisi_sifreli_ve_sozlesme_surumu_reddedilir() {
    let mut fixture = Fixture::new();
    for path in [
        "../model.onnx",
        "/model.onnx",
        "C:\\model.onnx",
        "..\\model.onnx",
    ] {
        fixture.manifest.file.path = path.into();
        fixture.write_manifest();
        assert!(fixture.load().is_err());
    }
    fixture.manifest.file.path = "model.onnx".into();
    fixture.manifest.encrypted = true;
    fixture.write_manifest();
    assert!(matches!(fixture.load(), Err(Error::Incompatible)));
    fixture.manifest.encrypted = false;
    fixture.manifest.schema_version = 999;
    fixture.write_manifest();
    assert!(matches!(fixture.load(), Err(Error::Incompatible)));
}

#[test]
fn dis_veri_initializer_nitelik_ve_alt_grafta_reddedilir() {
    let mut fixture = Fixture::new();
    let external = [integer(14, 1), message(13, &message(1, b"location"))].concat();
    let graph_initializer = message(5, &external);
    let attribute_tensor = message(1, &message(5, &message(5, &external)));
    let subgraph = message(1, &message(5, &message(6, &graph_initializer)));
    let sparse = message(15, &message(1, &external));
    for graph in [graph_initializer, attribute_tensor, subgraph, sparse] {
        let bytes = [integer(1, 8), message(7, &graph)].concat();
        fixture.manifest.file.sha256 = checksum(&bytes);
        fixture.manifest.file.size_bytes = bytes.len() as u64;
        fs::write(fixture.path().join("model.onnx"), bytes).unwrap();
        fixture.write_manifest();
        assert!(matches!(fixture.load(), Err(Error::Incompatible)));
    }
    let function = message(25, &message(11, &message(5, &external)));
    let training = message(20, &message(1, &message(5, &external)));
    for bytes in [function, training] {
        fixture.manifest.file.sha256 = checksum(&bytes);
        fixture.manifest.file.size_bytes = bytes.len() as u64;
        fs::write(fixture.path().join("model.onnx"), bytes).unwrap();
        fixture.write_manifest();
        assert!(matches!(fixture.load(), Err(Error::Incompatible)));
    }
}

#[cfg(unix)]
#[test]
fn sembolik_bagla_model_ve_surum_kacisi_reddedilir() {
    let mut fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("model.onnx"), model()).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("model.onnx"),
        fixture.path().join("escape.onnx"),
    )
    .unwrap();
    fixture.manifest.file.path = "escape.onnx".into();
    fixture.write_manifest();
    assert!(fixture.load().is_err());
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("sentetik")).unwrap();
    std::os::unix::fs::symlink(fixture.path(), root.path().join("sentetik").join("1.0")).unwrap();
    assert!(ModelPackage::load_version(root.path(), "sentetik", "1.0", &fixture.keys).is_err());
}

#[test]
fn surum_kimligi_ve_guvenli_bilesenler_dogrulanir() {
    let mut fixture = Fixture::new();
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("sentetik").join("1.0");
    fs::create_dir_all(&destination).unwrap();
    for file in ["manifest.json", "manifest.sig", "model.onnx"] {
        fs::copy(fixture.path().join(file), destination.join(file)).unwrap();
    }
    assert!(ModelPackage::load_version(root.path(), "sentetik", "1.0", &fixture.keys).is_ok());
    for name in ["..", ".", "a/b", "a\\b", "a:", "ad.", "CON"] {
        assert!(ModelPackage::load_version(root.path(), name, "1.0", &fixture.keys).is_err());
    }
    fixture.manifest.name = "baska".into();
    fixture.write_manifest();
    fs::copy(
        fixture.path().join("manifest.json"),
        destination.join("manifest.json"),
    )
    .unwrap();
    fs::copy(
        fixture.path().join("manifest.sig"),
        destination.join("manifest.sig"),
    )
    .unwrap();
    assert!(matches!(
        ModelPackage::load_version(root.path(), "sentetik", "1.0", &fixture.keys),
        Err(Error::Incompatible)
    ));
}

#[test]
fn arac_fonksiyonlariyla_uretilen_imza_yuklenir() {
    let fixture = Fixture::new();
    let secrets = tempfile::tempdir().unwrap();
    let key_file = secrets.path().join("key");
    let public = generate_key_file(&key_file).unwrap();
    fs::remove_file(fixture.path().join("manifest.sig")).unwrap();
    sign_package(fixture.path(), &key_file).unwrap();
    let keys = TrustedKeys::from_hex(&[&public]).unwrap();
    assert!(ModelPackage::load(fixture.path(), &keys).is_ok());
}

#[test]
fn cpu_ve_auto_isinir_ve_toplama_sonucunu_verir() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ModelSession>();
    if !runtime() {
        return;
    }
    let fixture = Fixture::new();
    let package = fixture.load().unwrap();
    for provider in [Provider::Cpu, Provider::Auto] {
        let session = ModelSession::new(&package, provider).unwrap();
        if matches!(provider, Provider::Cpu) {
            assert_eq!(session.provider(), Provider::Cpu);
        }
        assert_ne!(session.provider(), Provider::Auto);
        session.warm_up().unwrap();
        session.warm_up().unwrap();
        let input = Tensor {
            shape: vec![2, 2],
            data: TensorData::F32(vec![1.0, -2.0, 0.5, 4.0]),
        };
        let outputs = session.run(BTreeMap::from([("x".into(), input)])).unwrap();
        assert_eq!(outputs["y"].shape, vec![2, 2]);
        assert!(
            matches!(&outputs["y"].data, TensorData::F32(values) if values == &[2.0, -4.0, 1.0, 8.0])
        );
    }
}

// `Auto`, CoreML kurulamazsa CPU'ya geçtiği için CoreML ayrıca açıkça seçilerek sınanır.
#[cfg(target_os = "macos")]
#[test]
fn coreml_acikca_secilince_kurulur_ve_calisir() {
    if !runtime() {
        return;
    }
    let fixture = Fixture::new();
    let package = fixture.load().unwrap();
    let session = ModelSession::new(&package, Provider::CoreMl).unwrap();
    assert_eq!(session.provider(), Provider::CoreMl);
    session.warm_up().unwrap();
    let input = Tensor {
        shape: vec![2, 2],
        data: TensorData::F32(vec![1.0, -2.0, 0.5, 4.0]),
    };
    let outputs = session.run(BTreeMap::from([("x".into(), input)])).unwrap();
    assert!(
        matches!(&outputs["y"].data, TensorData::F32(values) if values == &[2.0, -4.0, 1.0, 8.0])
    );
}

#[test]
fn giris_cikis_adi_turu_ve_boyutu_uyusmazligi_reddedilir() {
    if !runtime() {
        return;
    }
    for output in [false, true] {
        for change in 0..3 {
            let mut fixture = Fixture::new();
            let spec = if output {
                &mut fixture.manifest.outputs[0]
            } else {
                &mut fixture.manifest.inputs[0]
            };
            match change {
                0 => spec.name = "yanlis".into(),
                1 => spec.dtype = naso_contracts::TensorType::I64,
                _ => spec.shape = vec![None, Some(3)],
            }
            fixture.write_manifest();
            let package = fixture.load().unwrap();
            assert!(matches!(
                ModelSession::new(&package, Provider::Cpu),
                Err(Error::Incompatible)
            ));
        }
    }
}

#[test]
fn yanlis_girdi_tensörleri_kosmadan_reddedilir() {
    if !runtime() {
        return;
    }
    let fixture = Fixture::new();
    let package = fixture.load().unwrap();
    let session = ModelSession::new(&package, Provider::Cpu).unwrap();
    for (name, shape, data) in [
        ("x", vec![1, 3], TensorData::F32(vec![0.0; 3])),
        ("x", vec![1, 2], TensorData::U8(vec![0; 2])),
        ("x", vec![1, 2], TensorData::F32(vec![0.0])),
        ("yanlis", vec![1, 2], TensorData::F32(vec![0.0; 2])),
    ] {
        assert!(matches!(
            session.run(BTreeMap::from([(name.into(), Tensor { shape, data })])),
            Err(Error::Input)
        ));
    }
    assert!(matches!(session.run(BTreeMap::new()), Err(Error::Input)));
}

#[test]
fn f16_ve_kapali_gpu_saglayicilari_acik_hata_verir() {
    if !runtime() {
        return;
    }
    let mut fixture = Fixture::new();
    let package = fixture.load().unwrap();
    #[cfg(not(feature = "cuda"))]
    assert!(matches!(
        ModelSession::new(&package, Provider::Cuda),
        Err(Error::Gpu)
    ));
    #[cfg(not(feature = "directml"))]
    assert!(matches!(
        ModelSession::new(&package, Provider::DirectMl),
        Err(Error::Gpu)
    ));
    #[cfg(not(target_os = "macos"))]
    assert!(matches!(
        ModelSession::new(&package, Provider::CoreMl),
        Err(Error::Gpu)
    ));
    fixture.manifest.inputs[0].dtype = naso_contracts::TensorType::F16;
    fixture.write_manifest();
    let package = fixture.load().unwrap();
    assert!(matches!(
        ModelSession::new(&package, Provider::Cpu),
        Err(Error::UnsupportedType)
    ));
}

#[test]
fn hatalar_hassas_ayrinti_tasimayan_sozlesme_hatasina_donusur() {
    for error in [
        Error::Package,
        Error::Signature,
        Error::Integrity,
        Error::Incompatible,
        Error::Runtime,
    ] {
        let info: ErrorInfo = error.into();
        assert_eq!(info.code, ErrorCode::ModelUnavailable);
        assert!(!info.retryable);
        assert!(info.file_id.is_none());
    }
    let gpu: ErrorInfo = Error::Gpu.into();
    assert_eq!(gpu.code, ErrorCode::GpuUnavailable);
    assert!(gpu.retryable);
    for error in [Error::Input, Error::Internal] {
        let info: ErrorInfo = error.into();
        assert_eq!(info.code, ErrorCode::Internal);
        assert!(!info.retryable);
    }
}
