//! Model manifesti imzalama aracı. Özel anahtar repo dışında veya `.secrets/` içinde tutulur.

use std::path::Path;

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [command, path] if command == "keygen" => {
            naso_license::generate_key_file(Path::new(path)).map(|public| println!("{public}"))
        }
        [command, package, key] if command == "sign" => {
            naso_license::sign_package(Path::new(package), Path::new(key))
        }
        _ => {
            eprintln!(
                "Kullanım: naso-model-sign keygen <özel-anahtar-dosyası> | sign <paket-dizini> <özel-anahtar-dosyası>"
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
