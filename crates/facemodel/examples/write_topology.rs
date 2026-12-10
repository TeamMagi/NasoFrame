//! `tiny_model(42)` için topoloji sözleşme dosyasını (`schema_version: 1`) yazar.
//!
//! Kullanım: `cargo run -p naso-facemodel --example write_topology -- <çıkış>`

use std::path::PathBuf;

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, regions_from_geometry,
};

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("synthetic_tiny42.topology.json"));

    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let refs = ReferenceVertices::from_geometry(&mesh).expect("referans köşeler seçilemedi");
    let file = TopologyFile::build(&model, regions, refs).expect("topoloji dosyası kurulamadı");

    let mut json = file.to_json();
    json.push('\n');
    std::fs::write(&path, &json).expect("topoloji dosyası yazılamadı");
    println!(
        "{} köşe, {} bölünmüş köşe, {} bayt → {}",
        file.model.vertex_count,
        file.uv.split_vertex_count,
        json.len(),
        path.display()
    );
}
