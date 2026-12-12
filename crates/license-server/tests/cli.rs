//! Komut satırı testleri: ikili gerçek süreç olarak, yalnız sentetik veriyle çalıştırılır.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use naso_license::{
    ActivateRequest, DeactivateRequest, InstallKey, LicenseKey, RefreshRequest, SigningKey,
    verify_license,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

fn command(arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_naso-license-server"));
    command.args(arguments);
    command
}

fn run(arguments: &[&str]) -> Output {
    command(arguments).output().unwrap()
}

/// Başarılı olması beklenen komutun standart çıktısı.
fn stdout_of(arguments: &[&str]) -> String {
    let output = run(arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// `create` çıktısından kimliği ve bir kez gösterilen anahtarı ayırır.
fn create(database: &str, seats: &str) -> (String, LicenseKey) {
    let output = stdout_of(&[
        "create",
        "--db",
        database,
        "--clinic",
        "Sentetik Çalışma Kliniği",
        "--seats",
        seats,
        "--days",
        "30",
    ]);
    let mut lines = output.lines();
    let id = lines.next().unwrap().strip_prefix("id: ").unwrap();
    let key = lines.next().unwrap().strip_prefix("license_key: ").unwrap();
    assert_eq!(lines.next(), None);
    (id.to_owned(), key.parse().unwrap())
}

/// Testin başlattığı sunucu; test başarısız olsa da kapatılır.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Gerçek TCP bağlantısından tek istek gönderir; durum kodunu ve gövdeyi döndürür.
fn post(address: SocketAddr, path: &str, body: &impl Serialize) -> (u16, String) {
    let body = serde_json::to_string(body).unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    elapsed.as_secs().try_into().unwrap()
}

/// Sunucuyu boş bir portta başlatır; okuyucu, sunucu kapanınca bütün standart çıktıyı verir.
fn serve(database: &str, signing_key: &str) -> (Server, SocketAddr, JoinHandle<String>) {
    let mut server = Server(
        command(&[
            "serve",
            "--db",
            database,
            "--signing-key",
            signing_key,
            "--listen",
            "127.0.0.1:0",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut log = String::new();
        reader.read_line(&mut log).unwrap();
        sender.send(log.clone()).unwrap();
        reader.read_to_string(&mut log).unwrap();
        log
    });
    let line = receiver.recv_timeout(Duration::from_secs(20)).unwrap();
    let address = line.trim_end().strip_prefix("Dinleniyor: ").unwrap();
    (server, address.parse().unwrap(), reader)
}

#[test]
fn keygen_acik_anahtari_yazdirir_ve_mevcut_dosyaya_dokunmaz() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("signing.key");

    let printed = stdout_of(&["keygen", "--signing-key", text(&path)]);

    let secret = std::fs::read_to_string(&path).unwrap();
    let public = SigningKey::from_hex(&secret).unwrap().public_key_hex();
    assert_eq!(printed.trim_end(), public);
    assert!(!printed.contains(&secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let again = run(&["keygen", "--signing-key", text(&path)]);
    assert!(!again.status.success());
    assert!(again.stdout.is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), secret);
}

#[test]
fn olusturma_listeleme_ve_iptal_anahtari_yalniz_bir_kez_gosterir() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("licenses.sqlite");
    let database = text(&path);

    let (id, key) = create(database, "2");

    let digest: String = key
        .sha256_digest()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let listed = stdout_of(&["list", "--db", database]);
    let row: Vec<&str> = listed.lines().nth(1).unwrap().split('\t').collect();
    let clinic = "\"Sentetik Çalışma Kliniği\"";
    assert_eq!(row[..5], [id.as_str(), digest.as_str(), clinic, "2", "0"]);
    assert_eq!(row[6], "false");
    assert!(!listed.contains(key.expose().as_str()));

    stdout_of(&["revoke", "--db", database, "--id", &id]);
    let listed = stdout_of(&["list", "--db", database]);
    assert!(listed.lines().nth(1).unwrap().ends_with("\ttrue"));
    let missing = run(&["revoke", "--db", database, "--id", "yok"]);
    assert!(!missing.status.success());
}

#[test]
fn gecersiz_argumanlar_veritabanina_dokunmadan_reddedilir() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("licenses.sqlite");
    let db = text(&path);
    let huge = i64::MAX.to_string();

    for arguments in [
        &[][..],
        &["bilinmeyen"],
        &["create", "--db", db, "--clinic", "K", "--days", "30"],
        &[
            "create", "--db", db, "--clinic", "K", "--seats", "0", "--days", "30",
        ],
        &[
            "create", "--db", db, "--clinic", "K", "--seats", "-1", "--days", "30",
        ],
        &[
            "create", "--db", db, "--clinic", "K", "--seats", "1", "--days", "0",
        ],
        &[
            "create", "--db", db, "--clinic", "K", "--seats", "1", "--days", &huge,
        ],
        &["list", "--db", db, "--db", db],
        &["list", "--db"],
        &["list", "--db", db, "--signing-key", "x"],
        &["list", "--db", db, "fazla"],
        &["installs", "--db", db],
        &["installs", "--db", db, "a", "b"],
        &["release", "--db", db, "a"],
        &["release", "--db", db, "a", "b", "c"],
        &[
            "serve",
            "--db",
            db,
            "--signing-key",
            "x",
            "--listen",
            "localhost:1",
        ],
    ] {
        let output = run(arguments);
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
    }
    assert!(!path.exists());
    assert!(stdout_of(&["--help"]).starts_with("Kullanım:"));
}

#[test]
fn serve_gercek_baglantida_etkinlestirir_yeniler_ve_birakir() {
    let directory = tempfile::tempdir().unwrap();
    let database_path = directory.path().join("licenses.sqlite");
    let key_path = directory.path().join("signing.key");
    let (database, signing_key) = (text(&database_path), text(&key_path));
    let public = stdout_of(&["keygen", "--signing-key", signing_key]);
    let (id, license_key) = create(database, "1");

    let (mut server, address, reader) = serve(database, signing_key);

    let install = InstallKey::generate().unwrap();
    let request = ActivateRequest::new(license_key.clone(), "0.1.0", now(), &install);
    let (status, body) = post(address, "/v1/activate", &request);
    assert_eq!(status, 200, "{body}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    let claims = verify_license(body["token"].as_str().unwrap(), public.trim_end()).unwrap();
    assert_eq!((claims.license_id.as_str(), claims.seats), (id.as_str(), 1));

    let request = RefreshRequest::new(&id, now(), &install);
    assert_eq!(post(address, "/v1/refresh", &request).0, 200);
    let request = DeactivateRequest::new(&id, now(), &install);
    let reply = post(address, "/v1/deactivate", &request);
    assert_eq!(reply, (204, String::new()));

    // Komut satırındaki iptal, çalışan sunucuda yeniden başlatmadan geçerli olur.
    stdout_of(&["revoke", "--db", database, "--id", &id]);
    let other = InstallKey::generate().unwrap();
    let request = ActivateRequest::new(license_key.clone(), "0.1.0", now(), &other);
    assert_eq!(post(address, "/v1/activate", &request).0, 403);

    // Sunucu çıktısında lisans anahtarı ve imza anahtarı bulunmaz.
    server.0.kill().unwrap();
    let mut log = reader.join().unwrap();
    let mut stderr = server.0.stderr.take().unwrap();
    stderr.read_to_string(&mut log).unwrap();
    assert!(!log.contains(license_key.expose().as_str()));
    assert!(!log.contains(&std::fs::read_to_string(&key_path).unwrap()));
}

#[test]
fn installs_ve_release_kaybolan_kurulumun_koltugunu_bosaltir() {
    let directory = tempfile::tempdir().unwrap();
    let database_path = directory.path().join("licenses.sqlite");
    let key_path = directory.path().join("signing.key");
    let (database, signing_key) = (text(&database_path), text(&key_path));
    stdout_of(&["keygen", "--signing-key", signing_key]);
    let (id, license_key) = create(database, "1");
    let (_server, address, _reader) = serve(database, signing_key);
    let lost = InstallKey::generate().unwrap();
    let replacement = InstallKey::generate().unwrap();
    let request = ActivateRequest::new(license_key.clone(), "0.1.0", now(), &lost);
    assert_eq!(post(address, "/v1/activate", &request).0, 200);
    let request = ActivateRequest::new(license_key, "0.1.0", now(), &replacement);
    assert_eq!(post(address, "/v1/activate", &request).0, 409);

    let listed = stdout_of(&["installs", "--db", database, &id]);

    let header = "kurulum\tfirst_seen\tlast_seen";
    let mut lines = listed.lines();
    assert_eq!(lines.next(), Some(header));
    let row: Vec<&str> = lines.next().unwrap().split('\t').collect();
    assert_eq!(lines.next(), None);
    let short: String = Sha256::digest(lost.public_key_hex().as_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(row[0], short);
    assert_eq!(row[1], row[2]);
    assert!(row[1].parse::<i64>().unwrap() <= now());
    assert!(!listed.contains(&lost.public_key_hex()));

    // Sunucu çalışırken bırakılır: koltuk hemen boşalır.
    stdout_of(&["release", "--db", database, &id, &short]);
    let listed = stdout_of(&["installs", "--db", database, &id]);
    assert_eq!(listed, format!("{header}\n"));
    let refresh = RefreshRequest::new(&id, now(), &lost);
    assert_eq!(post(address, "/v1/refresh", &refresh).0, 404);
    assert_eq!(post(address, "/v1/activate", &request).0, 200);

    let again = run(&["release", "--db", database, &id, &short]);
    assert!(!again.status.success());
    let unknown = run(&["installs", "--db", database, "yok"]);
    assert!(!unknown.status.success());
}

#[cfg(unix)]
#[test]
fn serve_baskalarinin_okuyabildigi_imza_anahtarini_reddeder() {
    use std::{os::unix::fs::PermissionsExt, time::Instant};

    let directory = tempfile::tempdir().unwrap();
    let database_path = directory.path().join("licenses.sqlite");
    let key_path = directory.path().join("signing.key");
    stdout_of(&["keygen", "--signing-key", text(&key_path)]);
    let permissions = std::fs::Permissions::from_mode(0o644);
    std::fs::set_permissions(&key_path, permissions).unwrap();

    let mut server = Server(
        command(&[
            "serve",
            "--db",
            text(&database_path),
            "--signing-key",
            text(&key_path),
            "--listen",
            "127.0.0.1:0",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap(),
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "sunucu gevşek izinli anahtarla açıldı"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!status.success());
}
