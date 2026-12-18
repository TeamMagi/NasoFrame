//! Küçük lisans sunucusunun yönetim komut satırı.

use std::{collections::BTreeMap, io, net::SocketAddr, path::Path, time::SystemTime};

use naso_license_server::{AppState, Database, ModelVault, key_file, router};

const USAGE: &str = "Kullanım:\n  naso-license-server keygen-kek --kek-file DOSYA\n  naso-license-server verify-kek --db DOSYA --kek-file DOSYA\n  naso-license-server rewrap-kek --db DOSYA --old-kek-file DOSYA --new-kek-file DOSYA\n  naso-license-server keygen --signing-key DOSYA\n  naso-license-server create --db DOSYA --clinic AD --seats SAYI --days GÜN\n  naso-license-server revoke --db DOSYA --id KİMLİK\n  naso-license-server list --db DOSYA\n  naso-license-server installs --db DOSYA LİSANS_KİMLİĞİ\n  naso-license-server release --db DOSYA LİSANS_KİMLİĞİ KURULUM_KİMLİĞİ\n  naso-license-server serve --db DOSYA --signing-key DOSYA [--listen 127.0.0.1:48081] [--model-kek-file DOSYA]";

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

struct Arguments {
    command: String,
    options: BTreeMap<String, String>,
}

impl Arguments {
    fn parse() -> CliResult<Self> {
        let mut values = std::env::args().skip(1);
        let command = values.next().ok_or_else(|| invalid(USAGE))?;
        // İkinci liste, sırayla beklenen konumsal argümanların adlarıdır.
        let (allowed, positional): (&[&str], &[&str]) = match command.as_str() {
            "keygen-kek" => (&["--kek-file"], &[]),
            "verify-kek" => (&["--db", "--kek-file"], &[]),
            "rewrap-kek" => (&["--db", "--old-kek-file", "--new-kek-file"], &[]),
            "keygen" => (&["--signing-key"], &[]),
            "create" => (&["--db", "--clinic", "--seats", "--days"], &[]),
            "revoke" => (&["--db", "--id"], &[]),
            "list" => (&["--db"], &[]),
            "installs" => (&["--db"], &["LİSANS_KİMLİĞİ"]),
            "release" => (&["--db"], &["LİSANS_KİMLİĞİ", "KURULUM_KİMLİĞİ"]),
            "serve" => (
                &["--db", "--signing-key", "--listen", "--model-kek-file"],
                &[],
            ),
            "--help" | "-h" | "help" => (&[], &[]),
            _ => return Err(invalid(USAGE).into()),
        };
        let mut positional = positional.iter();
        let mut options = BTreeMap::new();
        while let Some(name) = values.next() {
            if !name.starts_with("--") {
                let slot = positional
                    .next()
                    .ok_or_else(|| invalid("Beklenmeyen argüman."))?;
                options.insert((*slot).to_owned(), name);
                continue;
            }
            if !allowed.contains(&name.as_str()) || options.contains_key(&name) {
                return Err(invalid("Bilinmeyen veya yinelenen seçenek.").into());
            }
            let value = values
                .next()
                .ok_or_else(|| invalid("Seçenek değeri eksik."))?;
            if value.is_empty() || value.starts_with("--") {
                return Err(invalid("Seçenek değeri eksik veya geçersiz.").into());
            }
            options.insert(name, value);
        }
        Ok(Self { command, options })
    }

    fn required(&self, name: &str) -> CliResult<&str> {
        self.options
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| invalid("Zorunlu argüman eksik; --help ile kullanımı görün.").into())
    }
}

fn now() -> CliResult<i64> {
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs();
    Ok(i64::try_from(seconds)?)
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run() -> CliResult<()> {
    let args = Arguments::parse()?;
    match args.command.as_str() {
        "--help" | "-h" | "help" => println!("{USAGE}"),
        "keygen-kek" => {
            key_file::generate_kek(Path::new(args.required("--kek-file")?))?;
            println!("oluşturuldu");
        }
        "keygen" => {
            let public = key_file::generate(Path::new(args.required("--signing-key")?))?;
            println!("{public}");
        }
        "verify-kek" => {
            let path = Path::new(args.required("--db")?);
            if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
                return Err(invalid("Veritabanı dosyası bulunamadı.").into());
            }
            let vault =
                ModelVault::new(key_file::read_kek(Path::new(args.required("--kek-file")?))?);
            let db = Database::open(path)?;
            let n = db.verify_model_vault(&vault)?;
            println!("{n} model anahtarı bu KEK ile açılabiliyor.");
        }
        "rewrap-kek" => {
            let path = Path::new(args.required("--db")?);
            if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
                return Err(invalid("Veritabanı dosyası bulunamadı.").into());
            }
            let old = key_file::read_kek(Path::new(args.required("--old-kek-file")?))?;
            let new = key_file::read_kek(Path::new(args.required("--new-kek-file")?))?;
            if old.as_slice() == new.as_slice() {
                return Err(invalid("Eski ve yeni KEK aynı olamaz.").into());
            }
            let db = Database::open(path)?;
            let n = db.rewrap_model_vault(&ModelVault::new(old), &ModelVault::new(new))?;
            println!(
                "{n} model anahtarı yeni KEK ile yeniden sarıldı. \
                 Sunucuyu yeni KEK dosyasıyla yeniden başlatın."
            );
        }
        "create" => {
            let seats: u32 = args
                .required("--seats")?
                .parse()
                .map_err(|_| invalid("Koltuk sayısı pozitif bir tam sayı olmalı."))?;
            let days: i64 = args
                .required("--days")?
                .parse()
                .map_err(|_| invalid("Gün sayısı pozitif bir tam sayı olmalı."))?;
            if seats == 0 || days <= 0 {
                return Err(invalid("Koltuk ve gün sayısı pozitif olmalı.").into());
            }
            let current = now()?;
            let expires_at = days
                .checked_mul(86_400)
                .and_then(|duration| current.checked_add(duration))
                .ok_or_else(|| invalid("Lisans süresi geçersiz."))?;
            let db = Database::open(args.required("--db")?)?;
            let (id, key) = db.create_license(args.required("--clinic")?, seats, expires_at)?;
            println!("id: {id}");
            println!("license_key: {}", key.expose().as_str());
        }
        "revoke" => {
            let db = Database::open(args.required("--db")?)?;
            if !db.revoke(args.required("--id")?)? {
                return Err(invalid("Lisans bulunamadı.").into());
            }
            println!("Lisans iptal edildi.");
        }
        "list" => {
            let db = Database::open(args.required("--db")?)?;
            println!("id\tsha256\tclinic\tseats\tactive\texpires_at\trevoked");
            for item in db.list()? {
                // JSON kaçışları klinik adındaki kontrol karakterlerinin terminale geçmesini önler.
                let clinic = serde_json::to_string(&item.clinic_name)?;
                println!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    item.id,
                    item.key_digest,
                    clinic,
                    item.seats,
                    item.active_seats,
                    item.expires_at,
                    item.revoked
                );
            }
        }
        "installs" => {
            let license = args.required("LİSANS_KİMLİĞİ")?;
            let db = Database::open(args.required("--db")?)?;
            let installations = db
                .installations(license)?
                .ok_or_else(|| invalid("Lisans bulunamadı."))?;
            println!("kurulum\tfirst_seen\tlast_seen");
            for item in installations {
                println!("{}\t{}\t{}", item.id, item.first_seen, item.last_seen);
            }
        }
        "release" => {
            let license = args.required("LİSANS_KİMLİĞİ")?;
            let installation = args.required("KURULUM_KİMLİĞİ")?;
            let db = Database::open(args.required("--db")?)?;
            if !db.release(license, installation)? {
                return Err(invalid("Etkin kurulum bulunamadı.").into());
            }
            println!("Kurulum bırakıldı.");
        }
        "serve" => {
            let listen = match args.options.get("--listen") {
                Some(value) => value.as_str(),
                None => "127.0.0.1:48081",
            };
            let addr: SocketAddr = listen
                .parse()
                .map_err(|_| invalid("Dinleme adresi IP:port biçiminde olmalı."))?;
            let db = Database::open(args.required("--db")?)?;
            let key = key_file::read(Path::new(args.required("--signing-key")?))?;
            let mut state = AppState::new(db, key);
            if let Some(path) = args.options.get("--model-kek-file") {
                state =
                    state.with_model_vault(ModelVault::new(key_file::read_kek(Path::new(path))?));
            }
            let listener = tokio::net::TcpListener::bind(addr).await?;
            // Port 0 verildiğinde gerçek port yalnız buradan öğrenilir.
            println!("Dinleniyor: {}", listener.local_addr()?);
            axum::serve(
                listener,
                router(state).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        }
        _ => return Err(invalid(USAGE).into()),
    }
    Ok(())
}
