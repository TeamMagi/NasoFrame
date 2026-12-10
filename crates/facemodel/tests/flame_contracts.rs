//! FLAME 2023 Open sözleşme dosyaları (`docs/contracts/`) testi.
//!
//! İki JSON dosyası her zaman okunur ve kendi aralarında tutarlılık denetlenir.
//! Gerçek model (`models/flame/flame2023_open.nfm`, Git dışı) varsa dosyalar
//! modelle doğrulanır ve aynı içeriğin yeniden üretildiği (determinizm)
//! kontrol edilir; yoksa test atlanır.

use std::path::PathBuf;

use naso_facemodel::FaceModel;
use naso_facemodel::rig::Rig;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, detect_anatomy, regions_from_geometry,
};

/// Depo köküne göre sözleşme dosyası yolu.
fn contract_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

/// Git dışı gerçek model yolu.
fn model_path() -> PathBuf {
    contract_path("models/flame/flame2023_open.nfm")
}

#[test]
fn flame_contracts_are_readable_and_reproducible() {
    let topology_path = contract_path("docs/contracts/topology/flame2023_open.topology.json");
    let rig_path = contract_path("docs/contracts/rig/flame2023_open.rig.json");
    let topology_text = std::fs::read_to_string(&topology_path)
        .unwrap_or_else(|error| panic!("{} okunamadı: {error}", topology_path.display()));
    let rig_text = std::fs::read_to_string(&rig_path)
        .unwrap_or_else(|error| panic!("{} okunamadı: {error}", rig_path.display()));

    let topology = TopologyFile::from_json(&topology_text).expect("topoloji JSON geçersiz");
    let rig = Rig::from_json(&rig_text).expect("rig JSON geçersiz");

    // Model olmadan da denetlenebilen tutarlılık: iki dosya aynı şablonu tanımlar.
    assert_eq!(topology.schema_version, 1, "topoloji schema_version");
    assert_eq!(rig.schema_version, 1, "rig schema_version");
    assert_eq!(
        topology.model.template_hash, rig.template_hash,
        "topoloji ve rig farklı şablonu tanımlıyor"
    );
    assert_eq!(
        rig.landmarks.len(),
        12,
        "rig beklenen ölçüm noktası sayısında değil"
    );

    let path = model_path();
    if !path.exists() {
        eprintln!("{} yok; model doğrulaması atlandı", path.display());
        return;
    }

    let model = FaceModel::load(&path).expect("gerçek model yüklenemedi");
    topology
        .validate_against(&model)
        .expect("topoloji dosyası modelle uyuşmuyor");
    rig.validate_against(&model)
        .expect("rig dosyası modelle uyuşmuyor");

    // Determinizm: aynı modelden aynı sözleşme içeriği üretilmeli.
    let mesh = model.template_mesh();
    let anatomy = detect_anatomy(&mesh).expect("anatomi analizi başarısız");
    let refs = ReferenceVertices::from_anatomy(&anatomy);
    let regions = regions_from_geometry(&mesh, &RegionSpec::from_anatomy(&mesh, &anatomy));
    let rebuilt_topology =
        TopologyFile::build(&model, regions, refs).expect("topoloji yeniden kurulamadı");
    assert_eq!(
        rebuilt_topology, topology,
        "topoloji dosyası aynı modelden yeniden üretilemedi"
    );
    let rebuilt_rig = Rig::build_from_anatomy(&model, &rebuilt_topology, &anatomy)
        .expect("rig yeniden kurulamadı");
    assert_eq!(
        rebuilt_rig, rig,
        "rig dosyası aynı modelden yeniden üretilemedi"
    );
}
