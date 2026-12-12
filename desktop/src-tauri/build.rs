//! Tauri kaynaklarını ve platform bilgisini hazırlar.

fn main() {
    println!("cargo:rerun-if-env-changed=NASO_MODEL_PUBLIC_KEY");
    tauri_build::build();
}
