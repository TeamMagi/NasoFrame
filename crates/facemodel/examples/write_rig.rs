//! `tiny_model(42)` için rig dosyasını (`schema_version: 1`) yazar.
//!
//! Kullanım: `cargo run -p naso-facemodel --example write_rig -- <çıkış>`

use std::path::PathBuf;

use naso_facemodel::rig::Rig;
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, regions_from_geometry,
};

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("synthetic_tiny42.rig.json"));

    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let refs = ReferenceVertices::from_geometry(&mesh).expect("referans köşeler seçilemedi");
    let topo = TopologyFile::build(&model, regions, refs).expect("topoloji dosyası kurulamadı");
    let rig = Rig::build_synthetic(&model, &topo).expect("rig kurulamadı");

    let mut json = rig.to_json();
    json.push('\n');
    std::fs::write(&path, &json).expect("rig dosyası yazılamadı");
    println!(
        "{} nokta, {} araç, {} bayt → {}",
        rig.landmarks.len(),
        rig.tools.len(),
        json.len(),
        path.display()
    );
}
