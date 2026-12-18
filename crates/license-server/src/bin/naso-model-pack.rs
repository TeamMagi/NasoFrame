//! Çevrimdışı şifreli model paketi üretim komut satırı.

use naso_license_server::pack::{PackError, PackInput, PackOptions, pack_model};
use std::{collections::BTreeMap, ffi::OsString, path::Path, process::ExitCode};

const USAGE: &str = "Kullanım: naso-model-pack --manifest DOSYA (--input DOSYA | --input-stdin) --output YENİ-DİZİN --db DOSYA --kek-file DOSYA --signing-key DOSYA --owned-models DOSYA --confirm-owned-model";

fn run() -> Result<(), PackError> {
    let mut values = std::env::args_os().skip(1).peekable();
    if values.peek().is_some_and(|v| v == "--help") {
        values.next();
        if values.next().is_some() {
            return Err(PackError::InvalidInput);
        }
        println!("{USAGE}");
        return Ok(());
    }
    let mut args = BTreeMap::<String, OsString>::new();
    while let Some(name) = values.next() {
        let name = name.to_str().ok_or(PackError::InvalidInput)?;
        if ![
            "--manifest",
            "--input",
            "--input-stdin",
            "--output",
            "--db",
            "--kek-file",
            "--signing-key",
            "--owned-models",
            "--confirm-owned-model",
        ]
        .contains(&name)
            || args.contains_key(name)
        {
            return Err(PackError::InvalidInput);
        }
        let value = if ["--input-stdin", "--confirm-owned-model"].contains(&name) {
            OsString::new()
        } else {
            let value = values.next().ok_or(PackError::InvalidInput)?;
            if value.is_empty() || value.to_string_lossy().starts_with("--") {
                return Err(PackError::InvalidInput);
            }
            value
        };
        args.insert(name.to_owned(), value);
    }
    let required = |name: &str| -> Result<&Path, PackError> {
        args.get(name).map(Path::new).ok_or(PackError::InvalidInput)
    };
    let input = match (args.get("--input"), args.contains_key("--input-stdin")) {
        (Some(path), false) => PackInput::File(Path::new(path)),
        (None, true) => PackInput::Reader(Box::new(std::io::stdin().lock())),
        _ => return Err(PackError::InvalidInput),
    };
    let report = pack_model(PackOptions {
        manifest_path: required("--manifest")?,
        input,
        output: required("--output")?,
        db: required("--db")?,
        kek_file: required("--kek-file")?,
        signing_key_file: required("--signing-key")?,
        owned_models_path: required("--owned-models")?,
        confirm_owned_model: args.contains_key("--confirm-owned-model"),
    })?;
    println!("paket hazır: {}", report.output.display());
    println!("key_id: {}", report.key_id);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
