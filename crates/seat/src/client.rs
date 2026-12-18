use std::{
    net::SocketAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, StatusCode,
    body::Bytes,
    client::conn::http1,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokio::{net::TcpStream, task::JoinHandle};
use tokio_rustls::client::TlsStream;
use zeroize::{Zeroize, Zeroizing};

use crate::{Offer, SeatError, SeatRecord, Target, Timeouts, connect, offer::is_id};

/// Eşleştirilen masaüstünün işletim sistemi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatPlatform {
    /// Windows masaüstü.
    Windows,
    /// macOS masaüstü.
    Macos,
}

impl SeatPlatform {
    /// macOS üzerinde Macos, diğer hedeflerde Windows döndürür.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Windows
        }
    }

    /// Sunucu sözleşmesindeki platform adını döndürür.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
        }
    }
}

/// Koltuğun ana bilgisayardaki onay durumu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatDeviceState {
    /// Yönetici onayı bekleniyor.
    Pending,
    /// Yönetici koltuğu onayladı.
    Active,
}

/// Eşleştirme sonucu; kayıt arayan tarafından ayrıca diske yazılır.
#[derive(Debug)]
pub struct Paired {
    /// Belirteci hata ayıklama çıktısından gizlenen kalıcı kayıt.
    pub record: SeatRecord,
    /// Eşleştirmeden hemen sonraki onay durumu.
    pub state: SeatDeviceState,
}

/// Belirteç içermeyen durum sorgusu sonucu.
#[derive(Debug)]
pub struct Me {
    /// Eşleştirilen cihaz kimliği.
    pub device_id: String,
    /// Sabitlenen ana bilgisayar kimliği.
    pub server_id: String,
    /// Güncel onay durumu.
    pub state: SeatDeviceState,
    /// Başarıyla doğrulanan TLS bağlantısının adresi.
    pub address: SocketAddr,
}

// HTTP gövdesi de aynı sıfırlanan tamponu sahiplenir; kodun ek kopyası oluşmaz.
struct SecretBody(Zeroizing<Vec<u8>>);

impl AsRef<[u8]> for SecretBody {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

// Gelecek iptal edilse de bağlantı görevi açık soket bırakmaz.
struct ConnectionTask(JoinHandle<()>);

impl Drop for ConnectionTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn exchange(
    stream: TlsStream<TcpStream>,
    request: Request<Full<Bytes>>,
    timeout: Duration,
) -> Result<(StatusCode, Bytes), SeatError> {
    tokio::time::timeout(timeout, async move {
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| SeatError::Protocol)?;
        let _connection = ConnectionTask(tokio::spawn(async move {
            let _ = connection.await;
        }));
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| SeatError::Protocol)?;
        let status = response.status();
        let body = Limited::new(response.into_body(), 64 * 1024)
            .collect()
            .await
            .map_err(|_| SeatError::Protocol)?
            .to_bytes();
        Ok((status, body))
    })
    .await
    .map_err(|_| SeatError::Unreachable)?
}

fn request(
    method: &str,
    path: &str,
    server_id: &str,
    body: Bytes,
) -> Result<Request<Full<Bytes>>, SeatError> {
    if !is_id(server_id) {
        return Err(SeatError::Protocol);
    }
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("nasoframe-{}.local", &server_id[..8]))
        .header(header::CONNECTION, "close")
        .body(Full::new(body))
        .map_err(|_| SeatError::Protocol)
}

#[derive(Serialize)]
struct PairRequest<'a> {
    code: &'a str,
    device_name: &'a str,
    platform: &'a str,
    kind: &'a str,
}

#[derive(Deserialize)]
struct PairResponse {
    device_id: String,
    token: String,
    server_id: String,
    state: String,
    kind: String,
}

impl Drop for PairResponse {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Deserialize)]
struct MeResponse {
    device_id: String,
    server_id: String,
    state: String,
    kind: String,
}

/// SPKI doğrulamasından sonra koltuğu eşleştirir; kaydı diske yazmaz.
pub async fn pair(
    offer: &Offer,
    device_name: &str,
    platform: SeatPlatform,
    timeouts: Timeouts,
) -> Result<Paired, SeatError> {
    if !(1..=64).contains(&device_name.chars().count()) || device_name.chars().any(char::is_control)
    {
        return Err(SeatError::InvalidName);
    }
    // Kod içeren istek yalnız sabitlenmiş el sıkışması başarılı olduktan sonra hazırlanır.
    let (stream, address) = connect(&Target::from_offer(offer), timeouts).await?;
    let mut body = Zeroizing::new(Vec::new());
    serde_json::to_writer(
        &mut *body,
        &PairRequest {
            code: offer.code.as_str(),
            device_name,
            platform: platform.as_str(),
            kind: "seat",
        },
    )
    .map_err(|_| SeatError::Protocol)?;
    let mut request = request(
        "POST",
        "/link/v1/pair",
        &offer.server_id,
        Bytes::from_owner(SecretBody(body)),
    )?;
    request.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let (status, bytes) = exchange(stream, request, timeouts.request).await?;
    match status {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err(SeatError::CodeRejected),
        StatusCode::TOO_MANY_REQUESTS => return Err(SeatError::RateLimited),
        StatusCode::CONFLICT => return Err(SeatError::SeatLimit),
        _ => return Err(SeatError::Protocol),
    }
    let mut response: PairResponse =
        serde_json::from_slice(&bytes).map_err(|_| SeatError::Protocol)?;
    if response.kind != "seat"
        || response.state != "pending"
        || response.server_id != offer.server_id
        || !is_id(&response.device_id)
        || response.token.is_empty()
        || response.token.len() > 128
        || !response.token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(SeatError::Protocol);
    }
    let paired_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SeatError::Protocol)?
        .as_secs();
    let mut addrs = vec![address.ip()];
    for ip in &offer.addrs {
        if !addrs.contains(ip) && addrs.len() < 8 {
            addrs.push(*ip);
        }
    }
    let record = SeatRecord::new(
        offer.server_id.clone(),
        offer.spki.clone(),
        offer.port,
        addrs,
        std::mem::take(&mut response.device_id),
        std::mem::take(&mut response.token),
        device_name.to_owned(),
        paired_at,
    )
    .map_err(|_| SeatError::Protocol)?;
    Ok(Paired {
        record,
        state: SeatDeviceState::Pending,
    })
}

/// Sabitlenmiş TLS üzerinden koltuğun güncel onay durumunu sorgular.
pub async fn me(record: &SeatRecord, timeouts: Timeouts) -> Result<Me, SeatError> {
    let (stream, address) = connect(&Target::from_record(record), timeouts).await?;
    let bearer = Zeroizing::new(format!("Bearer {}", record.token()));
    let mut authorization = HeaderValue::from_str(&bearer).map_err(|_| SeatError::Protocol)?;
    authorization.set_sensitive(true);
    let mut request = request("GET", "/link/v1/me", &record.server_id, Bytes::new())?;
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, authorization);
    let (status, bytes) = exchange(stream, request, timeouts.request).await?;
    match status {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err(SeatError::Revoked),
        StatusCode::TOO_MANY_REQUESTS => return Err(SeatError::RateLimited),
        _ => return Err(SeatError::Protocol),
    }
    let response: MeResponse = serde_json::from_slice(&bytes).map_err(|_| SeatError::Protocol)?;
    if response.server_id != record.server_id
        || response.device_id != record.device_id
        || response.kind != "seat"
    {
        return Err(SeatError::Protocol);
    }
    let state = match response.state.as_str() {
        "pending" => SeatDeviceState::Pending,
        "active" => SeatDeviceState::Active,
        _ => return Err(SeatError::Protocol),
    };
    Ok(Me {
        device_id: response.device_id,
        server_id: response.server_id,
        state,
        address,
    })
}

/// Ana bilgisayarın desteklediği API ve koltuk sözleşmesi sürümleri.
#[derive(Deserialize)]
pub(crate) struct Health {
    /// Eksikse uyumsuz sayılan API sürümü.
    #[serde(default)]
    pub api_version: u32,
    /// Eksikse uyumsuz sayılan koltuk protokolü.
    #[serde(default)]
    pub seat_protocol: u32,
}

/// Sabitlenmiş TLS üzerinden sürüm uyumluluğunu sorgular.
pub(crate) async fn health(record: &SeatRecord, timeouts: Timeouts) -> Result<Health, SeatError> {
    let (stream, _) = connect(&Target::from_record(record), timeouts).await?;
    let bearer = Zeroizing::new(format!("Bearer {}", record.token()));
    let mut authorization = HeaderValue::from_str(&bearer).map_err(|_| SeatError::Protocol)?;
    authorization.set_sensitive(true);
    let mut request = request("GET", "/v1/health", &record.server_id, Bytes::new())?;
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, authorization);
    let (status, bytes) = exchange(stream, request, timeouts.request).await?;
    match status {
        StatusCode::OK => serde_json::from_slice(&bytes).map_err(|_| SeatError::Protocol),
        StatusCode::UNAUTHORIZED => Err(SeatError::Revoked),
        StatusCode::NOT_FOUND => Ok(Health {
            api_version: 0,
            seat_protocol: 0,
        }),
        StatusCode::TOO_MANY_REQUESTS => Err(SeatError::RateLimited),
        _ => Err(SeatError::Protocol),
    }
}
