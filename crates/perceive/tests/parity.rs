//! Harici sentetik parite verileriyle CPU ağ ve MediaPipe uçtan uca karşılaştırması.

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use naso_contracts::{
    Artifacts, CancelToken, ErrorCode, FrameSource, IngestedPhoto, IngestedPhotos, JobId,
    JobRequest, ModelManifest, PerceivedPhotos, PhotoInfo, QualityMode, Stage, StageContext,
};
use naso_license::{SigningKey, TrustedKeys, sign_manifest};
use naso_perceive::{
    ModelPackage, ModelSession, PerceiveStage, Provider, Tensor, TensorData, init_runtime_from_env,
};
use serde_json::Value;

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).expect("Parite JSON dosyası okunamadı"))
        .expect("Parite JSON geçersiz")
}

fn relative(root: &Path, value: &Value) -> PathBuf {
    let path = Path::new(value.as_str().expect("Göreli dosya adı metin olmalı"));
    assert!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "Parite dosya yolu kök altında olmalı"
    );
    let root = root.canonicalize().expect("Parite kökü bulunamadı");
    let result = root
        .join(path)
        .canonicalize()
        .expect("Parite dosyası bulunamadı");
    assert!(
        result.starts_with(root),
        "Parite dosyası kök dışına çıkamaz"
    );
    result
}

fn read_tensor(root: &Path, spec: &Value) -> Tensor {
    let shape: Vec<usize> = spec["shape"]
        .as_array()
        .expect("Tensör şekli eksik")
        .iter()
        .map(|v| usize::try_from(v.as_u64().expect("Boyut tamsayı olmalı")).expect("Boyut büyük"))
        .collect();
    let bytes = fs::read(relative(root, &spec["file"])).expect("Tensör okunamadı");
    let count = shape
        .iter()
        .try_fold(1usize, |n, &s| n.checked_mul(s))
        .expect("Tensör çok büyük");
    assert_eq!(
        Some(bytes.len()),
        count.checked_mul(4),
        "Tensör boyutu uyuşmuyor"
    );
    let values: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    assert!(
        values.iter().all(|v| v.is_finite()),
        "Referans tensör sonlu olmalı"
    );
    Tensor {
        shape,
        data: TensorData::F32(values),
    }
}

fn signed_packages(source: &Path, target: &Path) -> TrustedKeys {
    let key = SigningKey::generate().expect("Test anahtarı üretilemedi");
    let keys = TrustedKeys::from_hex(&[&key.public_key_hex()]).expect("Açık anahtar okunamadı");
    for name in ["face_detector", "face_landmarker"] {
        let src = source.join("packages").join(name).join("1.0.0");
        let dst = target.join(name).join("1.0.0");
        fs::create_dir_all(&dst).expect("Geçici paket dizini oluşturulamadı");
        let manifest_bytes = fs::read(src.join("manifest.json")).expect("Manifest okunamadı");
        let manifest: ModelManifest =
            serde_json::from_slice(&manifest_bytes).expect("Manifest geçersiz");
        manifest.validate().expect("Manifest sözleşmesi geçersiz");
        let model = relative(&src, &Value::String(manifest.file.path.clone()));
        let destination = dst.join(&manifest.file.path);
        fs::create_dir_all(destination.parent().expect("Model dizini yok"))
            .expect("Model dizini oluşturulamadı");
        fs::copy(model, destination).expect("Model kopyalanamadı");
        fs::write(dst.join("manifest.json"), &manifest_bytes).expect("Manifest yazılamadı");
        fs::write(
            dst.join("manifest.sig"),
            sign_manifest(&manifest_bytes, &key),
        )
        .expect("İmza yazılamadı");
    }
    keys
}

fn network_parity(source: &Path, packages: &Path, keys: &TrustedKeys) {
    for model in ["face_detector", "face_landmarker"] {
        let package =
            ModelPackage::load_version(packages, model, "1.0.0", keys).expect("Paket yüklenemedi");
        let session = ModelSession::new(&package, Provider::Cpu).expect("CPU oturumu açılamadı");
        let directory = source.join("parity/network").join(model);
        let index = json(&directory.join("index.json"));
        let input = &index["input"];
        let actual = session
            .run(BTreeMap::from([(
                input["name"].as_str().expect("Giriş adı eksik").into(),
                read_tensor(&directory, input),
            )]))
            .expect("CPU çıkarımı başarısız");
        let outputs = index["outputs"].as_array().expect("Çıkış listesi eksik");
        assert_eq!(actual.len(), outputs.len(), "Çıkış sayısı uyuşmuyor");
        for spec in outputs {
            let name = spec["name"].as_str().expect("Çıkış adı eksik");
            let expected = read_tensor(&directory, spec);
            let result = actual.get(name).expect("Beklenen çıkış yok");
            assert_eq!(result.shape, expected.shape, "Çıkış şekli uyuşmuyor");
            let (TensorData::F32(a), TensorData::F32(b)) = (&result.data, expected.data) else {
                panic!("Parite çıktısı f32 olmalı");
            };
            assert_eq!(a.len(), b.len());
            let mut maximum = 0.0_f32;
            for (&a, b) in a.iter().zip(b) {
                let error = (a - b).abs();
                assert!(
                    a.is_finite() && error <= 1e-3 * (1.0 + b.abs()),
                    "Ağ parite toleransı aşıldı"
                );
                maximum = maximum.max(error);
            }
            eprintln!("{model}/{name}: en büyük mutlak fark {maximum:.6}");
        }
    }
}

fn end_to_end(source: &Path, packages: &Path, keys: &TrustedKeys) {
    let directory = source.join("parity");
    let reference = json(&directory.join("reference.json"));
    assert_eq!(
        reference["schema"].as_u64(),
        Some(1),
        "Referans şeması desteklenmiyor"
    );
    let images = reference["images"]
        .as_array()
        .expect("Görüntü listesi eksik");
    assert!(!images.is_empty(), "Parite görüntüleri boş olamaz");
    let stage =
        PerceiveStage::load(packages, keys, Provider::Cpu).expect("Algılama aşaması yüklenemedi");
    let mut photos = Vec::new();
    for (index, record) in images.iter().enumerate() {
        let image = image::open(relative(&directory, &record["file"]))
            .expect("PNG çözülemedi")
            .to_rgb8();
        let (width, height) = image.dimensions();
        assert_eq!(Some(u64::from(width)), record["width"].as_u64());
        assert_eq!(Some(u64::from(height)), record["height"].as_u64());
        photos.push(IngestedPhoto {
            info: PhotoInfo {
                file_id: format!("sentetik-{index}"),
                source: FrameSource::Photo,
                width,
                height,
                exif_orientation: 1,
                intrinsics: None,
                intrinsics_source: None,
                requested_view: None,
                detected_view: None,
                yaw_deg: None,
                pitch_deg: None,
                roll_deg: None,
            },
            rgb: image.into_raw(),
        });
    }
    let mut artifacts = Artifacts::new();
    artifacts
        .insert(IngestedPhotos {
            photos,
            videos: vec![],
        })
        .unwrap();
    let ctx = StageContext::new(
        JobId("parite".into()),
        JobRequest {
            schema_version: 1,
            quality: QualityMode::Fast,
            media: vec![],
        },
        artifacts,
        CancelToken::new(),
        Arc::new(|_| {}),
    );
    let expected_any = images
        .iter()
        .any(|v| !v["faces"].as_array().expect("Yüz listesi eksik").is_empty());
    let result = match stage.run(&ctx) {
        Ok(output) => {
            assert!(expected_any, "Referansta yüz yokken yüz bulundu");
            output
        }
        Err(error) => {
            assert!(!expected_any, "Referans yüzleri algılanamadı");
            assert_eq!(error.info.code, ErrorCode::NoFace);
            return;
        }
    };
    let perceived = result.require::<PerceivedPhotos>().unwrap();
    assert_eq!(perceived.photos.len(), images.len());
    let mut total = 0.0_f64;
    let mut count = 0;
    let mut maximum = 0.0_f64;
    for (index, (photo, record)) in perceived.photos.iter().zip(images).enumerate() {
        let faces = record["faces"].as_array().expect("Yüz listesi eksik");
        assert_eq!(
            photo.face.is_some(),
            !faces.is_empty(),
            "Yüz varlığı uyuşmuyor"
        );
        let Some(face) = &photo.face else {
            continue;
        };
        let points = faces[0]["landmarks"]
            .as_array()
            .expect("Landmark listesi eksik");
        assert_eq!(points.len(), 478);
        assert_eq!(face.landmarks.points.len(), 478);
        let mut sum = 0.0_f64;
        let mut max = 0.0_f64;
        for (actual, expected) in face.landmarks.points.iter().zip(points) {
            let expected = expected.as_array().expect("Landmark üçlü olmalı");
            assert_eq!(expected.len(), 3);
            let x = expected[0].as_f64().expect("Landmark x sayısal olmalı");
            let y = expected[1].as_f64().expect("Landmark y sayısal olmalı");
            let error = (f64::from(actual[0]) - x).hypot(f64::from(actual[1]) - y);
            assert!(error.is_finite(), "Landmark hatası sonlu olmalı");
            sum += error;
            max = max.max(error);
        }
        let mean = sum / 478.0;
        eprintln!("Görüntü {index}: ortalama x/y hatası {mean:.6} px, en büyük {max:.6} px");
        assert!(
            mean <= 1.5 && max <= 6.0,
            "Landmark parite toleransı aşıldı"
        );
        total += sum;
        count += 478;
        maximum = maximum.max(max);
    }
    if count > 0 {
        eprintln!(
            "Toplam ortalama x/y hatası {:.6} px, en büyük {maximum:.6} px",
            total / count as f64
        );
    }
}

#[test]
fn mediapipe_cpu_ag_ve_uc_tan_uca_paritesi() {
    let Some(source) = std::env::var_os("NASO_PERCEIVE_PARITY").filter(|v| !v.is_empty()) else {
        assert_ne!(
            std::env::var("NASO_REQUIRE_PARITY").as_deref(),
            Ok("1"),
            "NASO_REQUIRE_PARITY=1 iken NASO_PERCEIVE_PARITY zorunlu"
        );
        eprintln!("NASO_PERCEIVE_PARITY yok; harici parite testi atlandı");
        return;
    };
    let source = PathBuf::from(source);
    assert!(source.is_dir(), "Parite dizini bulunamadı");
    init_runtime_from_env().expect("ORT_DYLIB_PATH ile CPU çalışma zamanı başlatılamadı");
    let temporary = tempfile::tempdir().expect("Geçici dizin oluşturulamadı");
    let keys = signed_packages(&source, temporary.path());
    network_parity(&source, temporary.path(), &keys);
    end_to_end(&source, temporary.path(), &keys);
}
