//! Loopback adres doğrulaması ve gerçek yerel soket üzerinden HTTP sunucusu testleri.

use std::{io::ErrorKind, net::SocketAddr, sync::Arc, time::Duration};

use naso_api::{AddrError, AppState, DEFAULT_ADDR, bind, parse_listen_addr, serve};
use naso_queue::MemoryJobQueue;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn listen_addresses_accept_only_numeric_loopback_ips_with_ports() {
    for raw in [
        "127.0.0.1:48080",
        "127.0.0.1:0",
        "[::1]:48080",
        "127.0.0.2:80",
    ] {
        assert_eq!(parse_listen_addr(raw), Ok(raw.parse().unwrap()), "{raw}");
    }
    assert_eq!(DEFAULT_ADDR, "127.0.0.1:48080");
    assert_eq!(
        parse_listen_addr(DEFAULT_ADDR),
        Ok("127.0.0.1:48080".parse().unwrap())
    );
    for raw in [
        "0.0.0.0:48080",
        "[::]:48080",
        "192.168.1.5:80",
        "8.8.8.8:53",
    ] {
        assert_eq!(parse_listen_addr(raw), Err(AddrError::NotLoopback), "{raw}");
    }
    for raw in [
        "localhost:48080",
        "48080",
        "",
        "127.0.0.1",
        "127.0.0.1:abc",
        "127.0.0.1:99999",
    ] {
        assert_eq!(parse_listen_addr(raw), Err(AddrError::Invalid), "{raw}");
    }
}

#[tokio::test]
async fn bind_rejects_non_loopback_before_opening_a_listener() {
    // Bu adres yalnız sınanan bind işlevine verilir; doğrudan TcpListener::bind çağrılmaz.
    let error = timeout(WAIT, bind("0.0.0.0:0".parse().unwrap()))
        .await
        .expect("Adresin reddi zamanında tamamlanmalı.")
        .expect_err("Loopback dışına dinleyici açılmamalı.");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn bind_accepts_an_ephemeral_ipv4_loopback_port() {
    let listener = timeout(WAIT, bind("127.0.0.1:0".parse().unwrap()))
        .await
        .expect("Dinleyici zamanında açılmalı.")
        .expect("Yerel geçici port açılmalı.");
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback());
    assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);
    assert_ne!(addr.port(), 0);
}

async fn exchange(addr: SocketAddr, host: &str, origin: Option<&str>) -> String {
    timeout(WAIT, async {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let origin = origin
            .map(|value| format!("Origin: {value}\r\n"))
            .unwrap_or_default();
        let request =
            format!("GET /v1/health HTTP/1.1\r\nHost: {host}\r\n{origin}Connection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        String::from_utf8(response).unwrap()
    })
    .await
    .expect("Soket bağlantısı, istek ve yanıt zamanında tamamlanmalı.")
}

#[tokio::test]
async fn real_loopback_server_checks_host_origin_and_shuts_down_gracefully() {
    let listener = timeout(WAIT, bind("127.0.0.1:0".parse().unwrap()))
        .await
        .expect("Yerel dinleyici zamanında açılmalı.")
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState::new(Arc::new(MemoryJobQueue::new()));
    let (stop, shutdown) = oneshot::channel();
    let server = tokio::spawn(serve(listener, state, async move {
        shutdown.await.unwrap();
    }));
    // Dinleyici zaten bağlıdır; hazır olması için uyku veya yoklama gerekmez.
    let host = format!("127.0.0.1:{}", addr.port());
    let health = exchange(addr, &host, None).await;
    let bad_host = exchange(addr, "evil.example", None).await;
    let bad_origin = exchange(addr, &host, Some("http://evil.example")).await;

    stop.send(()).unwrap();
    timeout(WAIT, server)
        .await
        .expect("Sunucu zamanında kapanmalı.")
        .expect("Sunucu görevi paniklememeli.")
        .expect("Sunucu başarıyla kapanmalı.");

    assert!(health.starts_with("HTTP/1.1 200"));
    let (_, body) = health.split_once("\r\n\r\n").unwrap();
    assert!(body.contains("\"status\":\"ok\""));
    assert!(bad_host.starts_with("HTTP/1.1 403"));
    assert!(bad_origin.starts_with("HTTP/1.1 403"));
}
