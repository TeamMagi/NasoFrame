// Her entegrasyon testi bu yardımcıların yalnız bir bölümünü kullanır.
#![allow(dead_code)]

use std::{
    collections::BTreeSet,
    net::SocketAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{Router, body::Body, http::Request, response::Response};
use hmac::{Hmac, Mac};
use http_body_util::BodyExt;
use naso_auth::AuthService;
use naso_contracts::{JobRequest, ProgressEvent};
use naso_store::UserStore;
use serde_json::{Value, json};
use sha1::Sha1;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tower::ServiceExt;

pub const WAIT: Duration = Duration::from_secs(5);
/// Parola özeti hata ayıklama derlemesinde yavaştır; kullanıcı uçları için daha uzun süre.
pub const ACCOUNT_WAIT: Duration = Duration::from_secs(60);
/// Cihaz servisi yapılandırıldığında eklenen yönetim işlemleri.
pub const LINK_TABLE: &[(&str, &str, &str, &[u16])] = &[
    (
        "/v1/link/pairings",
        "post",
        "startLinkPairing",
        &[200, 400, 401, 403, 409, 413, 415, 500, 503],
    ),
    (
        "/v1/link/devices",
        "get",
        "listLinkDevices",
        &[200, 401, 403, 500, 503],
    ),
    (
        "/v1/link/devices/{id}/approve",
        "post",
        "approveLinkDevice",
        &[204, 401, 403, 404, 409, 500, 503],
    ),
    (
        "/v1/link/devices/{id}",
        "delete",
        "revokeLinkDevice",
        &[204, 401, 403, 404, 500, 503],
    ),
    (
        "/v1/link/uploads",
        "get",
        "listLinkUploads",
        &[200, 401, 403, 500, 503],
    ),
    (
        "/v1/link/uploads/{id}",
        "delete",
        "deleteLinkUpload",
        &[204, 401, 403, 404, 500, 503],
    ),
];
/// Lisans durumu her zaman, yönetim uçları tutamaç yapılandırıldığında sunulur.
pub const LICENSE_TABLE: &[(&str, &str, &str, &[u16])] = &[
    ("/v1/license", "get", "getLicense", &[200, 401, 403, 500]),
    (
        "/v1/license/activate",
        "post",
        "activateLicense",
        &[200, 400, 401, 403, 404, 409, 413, 415, 429, 500, 502, 503],
    ),
    (
        "/v1/license/refresh",
        "post",
        "refreshLicense",
        &[200, 401, 403, 404, 409, 429, 500, 502, 503],
    ),
    (
        "/v1/license/deactivate",
        "post",
        "deactivateLicense",
        &[200, 401, 403, 404, 409, 429, 500, 502, 503],
    ),
];
pub const TABLE: &[(&str, &str, &str, &[u16])] = &[
    ("/v1/health", "get", "getHealth", &[200, 401, 403]),
    (
        "/v1/jobs",
        "post",
        "createJob",
        &[202, 400, 401, 403, 413, 415, 500, 503],
    ),
    (
        "/v1/jobs/{job_id}",
        "get",
        "getJob",
        &[200, 401, 403, 404, 503],
    ),
    (
        "/v1/jobs/{job_id}/events",
        "get",
        "streamJobEvents",
        &[200, 204, 401, 403, 404, 503],
    ),
    (
        "/v1/jobs/{job_id}/glb",
        "get",
        "getJobGlb",
        &[200, 401, 403, 404, 409, 503],
    ),
    (
        "/v1/jobs/{job_id}/validation",
        "get",
        "getJobValidation",
        &[200, 401, 403, 404, 409, 503],
    ),
    (
        "/v1/jobs/{job_id}/cancel",
        "post",
        "cancelJob",
        &[200, 401, 403, 404, 409, 503],
    ),
];

/// Kullanıcı yönetimi yapılandırıldığında eklenen işlemler.
pub const ACCOUNT_TABLE: &[(&str, &str, &str, &[u16])] = &[
    ("/v1/auth/status", "get", "getAuthStatus", &[200, 401, 403]),
    (
        "/v1/auth/setup",
        "post",
        "setupAdmin",
        &[201, 400, 401, 403, 409, 413, 415],
    ),
    (
        "/v1/auth/login",
        "post",
        "login",
        &[200, 400, 401, 403, 413, 415],
    ),
    ("/v1/auth/logout", "post", "logout", &[204, 401, 403]),
    ("/v1/auth/me", "get", "getCurrentUser", &[200, 401, 403]),
    (
        "/v1/auth/password",
        "post",
        "changePassword",
        &[204, 400, 401, 403, 413, 415],
    ),
    (
        "/v1/auth/totp/begin",
        "post",
        "beginTotp",
        &[200, 400, 401, 403, 409, 413, 415],
    ),
    (
        "/v1/auth/totp/confirm",
        "post",
        "confirmTotp",
        &[200, 400, 401, 403, 409, 413, 415],
    ),
    (
        "/v1/auth/totp/disable",
        "post",
        "disableTotp",
        &[204, 400, 401, 403, 409, 413, 415],
    ),
    ("/v1/users", "get", "listUsers", &[200, 401, 403]),
    (
        "/v1/users",
        "post",
        "createUser",
        &[201, 400, 401, 403, 409, 413, 415],
    ),
    (
        "/v1/users/{id}",
        "patch",
        "updateUser",
        &[200, 400, 401, 403, 404, 409, 413, 415],
    ),
    (
        "/v1/users/{id}",
        "delete",
        "deleteUser",
        &[204, 401, 403, 404, 409],
    ),
    (
        "/v1/users/{id}/password",
        "post",
        "resetUserPassword",
        &[204, 400, 401, 403, 404, 409, 413, 415],
    ),
    (
        "/v1/users/{id}/totp/reset",
        "post",
        "resetUserTotp",
        &[204, 401, 403, 404],
    ),
];

/// Geçici dizinde sentetik anahtarlı kimlik servisi; dizin servis yaşadıkça tutulmalıdır.
pub fn auth_service() -> (TempDir, AuthService) {
    let directory = tempfile::tempdir().unwrap();
    let store = UserStore::open_with_key(directory.path(), &[41; 32]).unwrap();
    (directory, AuthService::new(store).unwrap())
}

/// Güncel TOTP adımı.
pub fn totp_step() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30
}

/// RFC 6238 (SHA-1, altı hane, 30 sn) kodu; sır base32 biçimindedir.
pub fn totp_code(secret: &str, step: u64) -> String {
    let secret = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .unwrap();
    let mut mac = Hmac::<Sha1>::new_from_slice(&secret).unwrap();
    mac.update(&step.to_be_bytes());
    let bytes = mac.finalize().into_bytes();
    let offset = usize::from(bytes[19] & 0x0f);
    let value = u32::from_be_bytes([
        bytes[offset] & 0x7f,
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]) % 1_000_000;
    format!("{value:06}")
}

pub async fn raw(response: Response) -> RawResponse {
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_str().unwrap().into()))
        .collect();
    let body = timeout(ACCOUNT_WAIT, response.into_body().collect())
        .await
        .expect("Yanıt gövdesi zamanında bitmeli.")
        .unwrap()
        .to_bytes()
        .to_vec();
    RawResponse {
        status,
        headers,
        body,
    }
}

/// Loopback Host başlığı ve JSON içerik türüyle yönlendiriciye istek gönderir.
/// `headers` içindeki `content-type` varsayılanın yerine geçer.
pub async fn call(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Response {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:48080");
    if !headers.iter().any(|(name, _)| *name == "content-type") {
        builder = builder.header("content-type", "application/json");
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    timeout(
        ACCOUNT_WAIT,
        app.clone().oneshot(builder.body(Body::from(body)).unwrap()),
    )
    .await
    .expect("Yönlendirici zamanında yanıtlamalı.")
    .unwrap()
}

pub fn openapi() -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/api/openapi.json"
    ))
    .expect("OpenAPI belgesi UTF-8 olarak okunmalı.");
    serde_json::from_str(&text).expect("OpenAPI belgesi geçerli JSON olmalı.")
}

pub fn resolve<'a>(doc: &'a Value, mut value: &'a Value) -> &'a Value {
    let mut visited = BTreeSet::new();
    while let Some(reference) = value.get("$ref") {
        let reference = reference.as_str().expect("Başvuru metin olmalı.");
        assert!(reference.starts_with("#/"), "Başvuru yerel olmalı.");
        assert!(visited.insert(reference), "Başvuru döngüsü olmamalı.");
        value = doc
            .pointer(&reference[1..])
            .unwrap_or_else(|| panic!("Başvuru çözülemedi: {reference}"));
    }
    value
}

pub fn schema_root(doc: &Value, schema: &Value) -> Value {
    let mut root = schema.clone();
    if let Some(object) = root.as_object_mut() {
        object.insert("components".into(), doc["components"].clone());
    }
    root
}

pub fn assert_value_schema(doc: &Value, schema: &Value, instance: &Value) {
    let root = schema_root(doc, schema);
    let validator = jsonschema::validator_for(&root).expect("Şema derlenmeli.");
    let errors: Vec<_> = validator
        .iter_errors(instance)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(errors.is_empty(), "Şema hataları: {}", errors.join("; "));
}

pub fn assert_schema(doc: &Value, name: &str, instance: &Value) {
    assert_value_schema(
        doc,
        &json!({"$ref": format!("#/components/schemas/{name}")}),
        instance,
    );
}

pub fn operations(doc: &Value) -> Vec<(&str, &str, &Value)> {
    doc["paths"]
        .as_object()
        .expect("Yollar nesne olmalı.")
        .iter()
        .flat_map(|(path, item)| {
            item.as_object()
                .expect("Yol öğesi nesne olmalı.")
                .iter()
                .filter(|(method, _)| {
                    matches!(
                        method.as_str(),
                        "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "trace"
                    )
                })
                .map(move |(method, operation)| (path.as_str(), method.as_str(), operation))
        })
        .collect()
}

pub fn operation<'a>(doc: &'a Value, id: &str) -> &'a Value {
    operations(doc)
        .into_iter()
        .find(|(_, _, operation)| operation["operationId"] == id)
        .expect("İşlem belgede bulunmalı.")
        .2
}

pub fn documented_response<'a>(doc: &'a Value, id: &str, status: u16) -> &'a Value {
    let response = &operation(doc, id)["responses"][status.to_string()];
    assert!(!response.is_null(), "{id}: {status} belgelenmiş olmalı.");
    resolve(doc, response)
}

pub fn expected_observations() -> BTreeSet<(String, u16)> {
    TABLE
        .iter()
        .flat_map(|(_, _, id, statuses)| statuses.iter().map(|status| ((*id).into(), *status)))
        .collect()
}

pub fn job_request() -> JobRequest {
    serde_json::from_value(json!({
        "schema_version": 1,
        "quality": "fast",
        "media": [{"file_id": "dosya-1", "kind": "photo", "view": null}]
    }))
    .unwrap()
}

#[derive(Debug)]
pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("Yanıt geçerli JSON olmalı.")
    }
}

pub fn assert_response(doc: &Value, id: &str, response: &RawResponse) {
    let documented = documented_response(doc, id, response.status);
    for (name, expected) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        (
            "cache-control",
            if id == "streamJobEvents" && response.status == 200 {
                "no-cache"
            } else {
                "no-store"
            },
        ),
    ] {
        assert_eq!(response.header(name), Some(expected), "Başlık: {name}");
        assert!(
            documented["headers"]
                .as_object()
                .unwrap()
                .keys()
                .any(|key| key.eq_ignore_ascii_case(name)),
            "Ortak başlık belgelenmeli: {name}"
        );
    }
    if let Some(headers) = documented["headers"].as_object() {
        for (name, definition) in headers {
            let value = response
                .header(name)
                .unwrap_or_else(|| panic!("Başlık yok: {name}"));
            let definition = resolve(doc, definition);
            if let Some(schema) = definition.get("schema") {
                let instance = if resolve(doc, schema)["type"] == "integer" {
                    json!(value.parse::<u64>().expect("Başlık tamsayı olmalı."))
                } else {
                    json!(value)
                };
                assert_value_schema(doc, schema, &instance);
            }
        }
    }
    if id == "createJob" && response.status == 202 {
        assert_eq!(
            response.header("location"),
            Some(format!("/v1/jobs/{}", response.json()["job_id"].as_str().unwrap()).as_str())
        );
    }
    if response.status == 503 {
        assert_eq!(response.header("retry-after"), Some("5"));
    }
    // Host/Origin reddinin kodu `invalid_input`'tur ve CORS başlığı taşımaz; rol ve
    // lisans reddi (`forbidden`) CORS katmanından geçen olağan yanıttır.
    if response.status == 403 && response.json()["code"] == "invalid_input" {
        assert!(
            response
                .headers
                .iter()
                .all(|(key, _)| { !key.to_ascii_lowercase().starts_with("access-control-") })
        );
    }
    let Some(content) = documented.get("content").and_then(Value::as_object) else {
        assert!(response.body.is_empty(), "İçeriksiz yanıt boş olmalı.");
        assert!(response.header("content-type").is_none());
        return;
    };
    let content_type = response
        .header("content-type")
        .expect("İçerik türü olmalı.");
    let media_type = content_type.split(';').next().unwrap().trim();
    let media = content
        .get(media_type)
        .expect("İçerik türü belgelenmiş olmalı.");
    match media_type {
        "application/json" => assert_value_schema(doc, &media["schema"], &response.json()),
        "text/event-stream" => {
            let events = parse_sse(std::str::from_utf8(&response.body).unwrap());
            assert!(!events.is_empty(), "Anlık durum olayı bulunmalı.");
            for (index, event) in events.iter().enumerate() {
                assert_eq!(event.id, (index + 1).to_string());
                let value: Value = serde_json::from_str(&event.data).unwrap();
                assert_schema(doc, "ProgressEvent", &value);
                let progress: ProgressEvent = serde_json::from_value(value).unwrap();
                progress.validate().unwrap();
                assert_eq!(terminal(progress.state), index + 1 == events.len());
            }
        }
        "model/gltf-binary" => assert!(response.body.starts_with(b"glTF")),
        "application/x-tar" => assert!(response.body.starts_with(b"records.json\0")),
        _ => panic!("Beklenmeyen içerik türü: {media_type}"),
    }
}

pub fn terminal(state: naso_contracts::JobState) -> bool {
    use naso_contracts::JobState;
    matches!(
        state,
        JobState::Succeeded | JobState::Failed | JobState::Cancelled
    )
}

#[derive(Debug, Clone)]
pub struct SseEvent {
    pub id: String,
    pub data: String,
}

pub fn parse_sse(text: &str) -> Vec<SseEvent> {
    let normalized = text.replace("\r\n", "\n");
    let mut events = Vec::new();
    for block in normalized.split_inclusive("\n\n") {
        if !block.ends_with("\n\n") {
            break;
        }
        let mut id = String::new();
        let mut data = Vec::new();
        for line in block.lines().filter(|line| !line.starts_with(':')) {
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "id" => id = value.into(),
                "data" => data.push(value),
                "event" => assert_eq!(value, "message", "Olay adsız olmalı."),
                _ => {}
            }
        }
        if !data.is_empty() {
            events.push(SseEvent {
                id,
                data: data.join("\n"),
            });
        }
    }
    events
}

// Eksik son chunk beklenir; yalnız tamamlanmış chunk'lar gözlemciye iletilir.
fn decode_chunks(mut wire: &[u8]) -> (Vec<u8>, bool) {
    let mut body = Vec::new();
    while let Some(end) = wire.windows(2).position(|pair| pair == b"\r\n") {
        let size = std::str::from_utf8(&wire[..end]).unwrap();
        let size = usize::from_str_radix(size.split(';').next().unwrap(), 16)
            .expect("Chunk boyutu onaltılık olmalı.");
        wire = &wire[end + 2..];
        if size == 0 {
            let complete =
                wire.starts_with(b"\r\n") || wire.windows(4).any(|part| part == b"\r\n\r\n");
            return (body, complete);
        }
        if wire.len() < size + 2 {
            return (body, false);
        }
        body.extend_from_slice(&wire[..size]);
        assert_eq!(&wire[size..size + 2], b"\r\n");
        wire = &wire[size + 2..];
    }
    (body, false)
}

pub async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> RawResponse {
    http_observe(addr, method, path, headers, body, |_| {}).await
}

pub async fn http_observe(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    mut observe: impl FnMut(&SseEvent),
) -> RawResponse {
    assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);
    timeout(WAIT, async {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let body = body.unwrap_or_default();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        if !headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("host"))
        {
            request.push_str(&format!("Host: {addr}\r\n"));
        }
        for (key, value) in headers {
            request.push_str(&format!("{key}: {value}\r\n"));
        }
        request.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut wire = Vec::new();
        let mut response = None;
        let mut offset = 0;
        let mut observed = 0;
        loop {
            let mut buffer = [0; 8192];
            let count = stream.read(&mut buffer).await.unwrap();
            wire.extend_from_slice(&buffer[..count]);
            if response.is_none()
                && let Some(end) = wire.windows(4).position(|part| part == b"\r\n\r\n")
            {
                let head = std::str::from_utf8(&wire[..end]).unwrap();
                let mut lines = head.lines();
                let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
                response = Some(RawResponse {
                    status: status.parse().unwrap(),
                    headers: lines
                        .map(|line| {
                            let (key, value) = line.split_once(':').unwrap();
                            (key.into(), value.trim().into())
                        })
                        .collect(),
                    body: Vec::new(),
                });
                offset = end + 4;
            }
            if let Some(response) = &mut response {
                let chunked = response
                    .header("transfer-encoding")
                    .is_some_and(|value| value.eq_ignore_ascii_case("chunked"));
                let (body, complete) = if chunked {
                    decode_chunks(&wire[offset..])
                } else {
                    (wire[offset..].to_vec(), true)
                };
                if response
                    .header("content-type")
                    .is_some_and(|value| value.starts_with("text/event-stream"))
                {
                    // UTF-8 karakteri soket okumaları arasında bölünebilir.
                    let valid = match std::str::from_utf8(&body) {
                        Ok(text) => text,
                        Err(error) => std::str::from_utf8(&body[..error.valid_up_to()]).unwrap(),
                    };
                    let events = parse_sse(valid);
                    for event in &events[observed..] {
                        observe(event);
                    }
                    observed = events.len();
                }
                response.body = body;
                if count == 0 {
                    assert!(complete, "Chunk gövdesi tamamlanmalı.");
                    if let Some(length) = response.header("content-length") {
                        assert_eq!(response.body.len(), length.parse::<usize>().unwrap());
                    }
                    break;
                }
            } else {
                assert_ne!(count, 0, "HTTP başlıkları tamamlanmalı.");
            }
        }
        response.unwrap()
    })
    .await
    .expect("HTTP alışverişi beş saniyede tamamlanmalı.")
}
