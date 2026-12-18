//! Sentetik anahtarlarla gerçek bağlantı servisine karşı TLS ve adres yedeği testleri.

use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use data_encoding::BASE64;
use naso_link::{DeviceKind, LinkConfig, LinkService};
use naso_seat::{Offer, SeatError, Target, Timeouts, connect};
use naso_store::{FileStore, LinkStore};
use tokio::io::AsyncWriteExt;

async fn start() -> (tempfile::TempDir, LinkService, Target) {
    let directory = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(directory.path(), &[5; 32]).unwrap();
    let files = Arc::new(FileStore::open_with_key(directory.path(), &[5; 32]).unwrap());
    let config = LinkConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        mdns: false,
        ..LinkConfig::default()
    };
    let service = LinkService::open(store, files, config).await.unwrap();
    let ticket = service.start_pairing(DeviceKind::Seat, None).await.unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let offer = Offer::parse(&ticket.payload_uri, now).unwrap();
    let mut target = Target::from_offer(&offer);
    target.addrs = vec!["127.0.0.1".parse().unwrap()];
    (directory, service, target)
}

fn timeouts() -> Timeouts {
    Timeouts {
        connect: Duration::from_millis(500),
        handshake: Duration::from_secs(1),
        ..Timeouts::default()
    }
}

#[tokio::test]
async fn correct_pin_returns_working_address() {
    let (_directory, service, target) = start().await;
    let result = connect(&target, timeouts()).await;
    if let Ok((mut stream, address)) = result {
        assert_eq!(address, SocketAddr::new(target.addrs[0], target.port));
        stream.shutdown().await.unwrap();
    } else {
        service.shutdown().await;
        panic!("doğru parmak iziyle bağlantı kurulamadı");
    }
    service.shutdown().await;
}

#[tokio::test]
async fn changed_pin_has_identity_error_priority() {
    let (_directory, service, mut target) = start().await;
    let mut digest = BASE64.decode(target.spki.as_bytes()).unwrap();
    digest[0] ^= 1;
    target.spki = BASE64.encode(&digest);
    // Uyuşmazlıktan sonraki ulaşılamayan adres hata önceliğini değiştirmesin.
    target.addrs.push("192.0.2.1".parse().unwrap());
    let result = connect(&target, timeouts()).await;
    service.shutdown().await;
    assert!(matches!(result, Err(SeatError::IdentityChanged)));
}

#[tokio::test]
async fn unused_port_is_unreachable() {
    let (_directory, service, mut target) = start().await;
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    target.port = reservation.local_addr().unwrap().port();
    drop(reservation);
    let result = connect(&target, timeouts()).await;
    service.shutdown().await;
    assert!(matches!(result, Err(SeatError::Unreachable)));
}

#[tokio::test]
async fn unreachable_first_address_uses_fallback() {
    let (_directory, service, mut target) = start().await;
    target.addrs.insert(0, "192.0.2.1".parse().unwrap());
    let result = connect(&target, timeouts()).await;
    if let Ok((mut stream, address)) = result {
        assert_eq!(
            address,
            SocketAddr::new("127.0.0.1".parse().unwrap(), target.port)
        );
        stream.shutdown().await.unwrap();
    } else {
        service.shutdown().await;
        panic!("yedek adrese bağlantı kurulamadı");
    }
    service.shutdown().await;
}
