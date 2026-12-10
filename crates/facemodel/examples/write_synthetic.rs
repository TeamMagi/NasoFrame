//! `tiny_model(42)` modelini `.nfm` dosyası olarak yazar.
//!
//! Kullanım: `cargo run -p naso-facemodel --example write_synthetic -- <yol>`

use std::path::PathBuf;

use naso_facemodel::synthetic::tiny_model;

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("tiny42.nfm"));

    let model = tiny_model(42);
    let bytes = model.to_nfm_bytes();
    std::fs::write(&path, &bytes).expect("model dosyası yazılamadı");
    println!(
        "{} köşe, {} yüz, {} bayt → {}",
        model.vertex_count(),
        model.face_count(),
        bytes.len(),
        path.display()
    );
}
