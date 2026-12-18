//! Güncelleme sunucusunu yerel dinleyicide çalıştırır.

use std::{io, net::SocketAddr, process::ExitCode};

const USAGE: &str = "Kullanım: naso-update-server <catalog.json> <model-root> [listen]";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let catalog = args.next().ok_or_else(|| argument_error(USAGE))?;
    if catalog == "--help" || catalog == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let model_root = args.next().ok_or_else(|| argument_error(USAGE))?;
    let address = match args.next() {
        Some(value) => value
            .to_str()
            .and_then(|text| text.parse::<SocketAddr>().ok())
            .ok_or_else(|| argument_error("Dinleyici adresi geçersiz."))?,
        None => SocketAddr::from(([127, 0, 0, 1], 48082)),
    };
    if args.next().is_some() {
        return Err(argument_error(USAGE));
    }
    let router = naso_update_server::router(catalog, model_root)?;
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!("Güncelleme sunucusu hazır.");
    axum::serve(listener, router).await
}

fn argument_error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
