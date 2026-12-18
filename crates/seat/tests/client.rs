//! Sabitlenmiş TLS üzerinden gerçek bağlantı servisine karşı sentetik istemci testleri.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use data_encoding::BASE64;
use naso_link::{Clock, DeviceKind, LinkConfig, LinkError, LinkService};
use naso_seat::{Offer, SeatDeviceState, SeatError, SeatPlatform, SeatRecord, Timeouts, me, pair};
use naso_store::{FileStore, LinkStore, SeatStore};

const START: u64 = 1_800_000_000;

struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

async fn start() -> (tempfile::TempDir, Arc<TestClock>, LinkService) {
    let directory = tempfile::tempdir().unwrap();
    let store = LinkStore::open_with_key(directory.path(), &[5; 32]).unwrap();
    let files = Arc::new(FileStore::open_with_key(directory.path(), &[5; 32]).unwrap());
    let clock = Arc::new(TestClock(AtomicU64::new(START)));
    let config = LinkConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        mdns: false,
        clock: clock.clone(),
        ..LinkConfig::default()
    };
    let service = LinkService::open(store, files, config).await.unwrap();
    (directory, clock, service)
}

async fn offer(service: &LinkService) -> Offer {
    let ticket = service.start_pairing(DeviceKind::Seat, None).await.unwrap();
    let mut offer = Offer::parse(&ticket.payload_uri, START).unwrap();
    offer.addrs = vec!["127.0.0.1".parse().unwrap()];
    offer
}

fn timeouts() -> Timeouts {
    Timeouts {
        connect: Duration::from_millis(200),
        handshake: Duration::from_secs(2),
        request: Duration::from_secs(3),
    }
}

fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[tokio::test]
async fn pairing_approval_storage_and_debug_redaction() {
    let (_directory, _clock, service) = start().await;
    let offer = offer(&service).await;
    let paired = pair(&offer, "Sentetik koltuk", SeatPlatform::Windows, timeouts())
        .await
        .unwrap();
    assert_eq!(paired.state, SeatDeviceState::Pending);
    assert_eq!(paired.record.server_id, service.server_id());
    assert_eq!(paired.record.spki, offer.spki);
    assert_eq!(paired.record.port, offer.port);
    assert_eq!(paired.record.addrs, offer.addrs);
    assert_eq!(paired.record.device_name, "Sentetik koltuk");
    assert!(paired.record.paired_at > 0);
    assert!(is_hex(paired.record.token(), 64));
    assert!(is_hex(&paired.record.device_id, 32));
    let status = me(&paired.record, timeouts()).await.unwrap();
    assert_eq!(status.state, SeatDeviceState::Pending);
    assert_eq!(status.device_id, paired.record.device_id);
    assert_eq!(status.server_id, paired.record.server_id);
    assert!(!format!("{paired:?}").contains(paired.record.token()));
    assert!(!format!("{status:?}").contains(paired.record.token()));
    assert!(!format!("{:?}", paired.record).contains(paired.record.token()));
    service
        .approve(&paired.record.device_id, None)
        .await
        .unwrap();
    assert_eq!(
        me(&paired.record, timeouts()).await.unwrap().state,
        SeatDeviceState::Active
    );
    let seat_directory = tempfile::tempdir().unwrap();
    let store = SeatStore::open_with_key(seat_directory.path(), &[9; 32]).unwrap();
    paired.record.save(&store).unwrap();
    let loaded = SeatRecord::load(&store).unwrap().unwrap();
    assert_eq!(
        loaded.to_bytes().as_slice(),
        paired.record.to_bytes().as_slice()
    );
    service.shutdown().await;
}

#[tokio::test]
async fn wrong_pin_does_not_consume_code() {
    let (_directory, _clock, service) = start().await;
    let mut offer = offer(&service).await;
    let correct = offer.spki.clone();
    let mut digest = BASE64.decode(correct.as_bytes()).unwrap();
    digest[0] ^= 1;
    offer.spki = BASE64.encode(&digest);
    assert!(matches!(
        pair(&offer, "Koltuk", SeatPlatform::Windows, timeouts()).await,
        Err(SeatError::IdentityChanged)
    ));
    offer.spki = correct;
    pair(&offer, "Koltuk", SeatPlatform::Macos, timeouts())
        .await
        .unwrap();
    service.shutdown().await;
}

#[tokio::test]
async fn code_is_single_use() {
    let (_directory, _clock, service) = start().await;
    let offer = offer(&service).await;
    pair(&offer, "Koltuk", SeatPlatform::Windows, timeouts())
        .await
        .unwrap();
    assert!(matches!(
        pair(&offer, "Koltuk 2", SeatPlatform::Windows, timeouts()).await,
        Err(SeatError::CodeRejected)
    ));
    service.shutdown().await;
}

#[tokio::test]
async fn expired_code_is_rejected_by_client_parser_and_server() {
    let (_directory, clock, service) = start().await;
    let ticket = service.start_pairing(DeviceKind::Seat, None).await.unwrap();
    let mut offer = Offer::parse(&ticket.payload_uri, START).unwrap();
    offer.addrs = vec!["127.0.0.1".parse().unwrap()];
    clock.0.fetch_add(301, Ordering::SeqCst);
    assert!(matches!(
        Offer::parse(&ticket.payload_uri, clock.now()),
        Err(SeatError::OfferExpired)
    ));
    assert!(matches!(
        pair(&offer, "Koltuk", SeatPlatform::Windows, timeouts()).await,
        Err(SeatError::CodeRejected)
    ));
    service.shutdown().await;
}

#[tokio::test]
async fn invalid_names_are_rejected_before_connecting() {
    let (_directory, _clock, service) = start().await;
    let mut offer = offer(&service).await;
    let port = offer.port;
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    offer.port = reservation.local_addr().unwrap().port();
    reservation.set_nonblocking(true).unwrap();
    for name in [
        String::new(),
        "a".repeat(65),
        "Koltuk\n".into(),
        "\0".into(),
    ] {
        assert!(matches!(
            pair(&offer, &name, SeatPlatform::Windows, timeouts()).await,
            Err(SeatError::InvalidName)
        ));
    }
    assert_eq!(
        reservation.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    offer.port = port;
    // Geçersiz adlar eşleştirme kodunu da tüketmez.
    pair(&offer, &"ü".repeat(64), SeatPlatform::Windows, timeouts())
        .await
        .unwrap();
    service.shutdown().await;
}

#[tokio::test]
async fn revoked_device_cannot_query_status() {
    let (_directory, _clock, service) = start().await;
    let paired = pair(
        &offer(&service).await,
        "Koltuk",
        SeatPlatform::Windows,
        timeouts(),
    )
    .await
    .unwrap();
    // Son cihaz kalkınca dinleyici kapanır ve koltuk iptali öğrenemez (ADR 0022); iptal
    // yanıtını görmek için açık bir eşleştirme dinleyiciyi ayakta tutar.
    let _open = service.start_pairing(DeviceKind::Seat, None).await.unwrap();
    service.revoke(&paired.record.device_id).await.unwrap();
    assert!(matches!(
        me(&paired.record, timeouts()).await,
        Err(SeatError::Revoked)
    ));
    service.shutdown().await;
}

#[tokio::test]
async fn fallback_address_is_reported_and_can_be_remembered() {
    let (_directory, _clock, service) = start().await;
    let mut paired = pair(
        &offer(&service).await,
        "Koltuk",
        SeatPlatform::Windows,
        timeouts(),
    )
    .await
    .unwrap();
    let localhost: IpAddr = "127.0.0.1".parse().unwrap();
    paired.record.addrs = vec!["192.0.2.1".parse().unwrap(), localhost];
    let status = me(&paired.record, timeouts()).await.unwrap();
    assert_eq!(status.address.ip(), localhost);
    paired.record.note_working_address(status.address);
    assert_eq!(paired.record.addrs[0], localhost);
    assert_eq!(paired.record.port, status.address.port());
    assert_eq!(paired.record.addrs.len(), 2);
    service.shutdown().await;
}

#[tokio::test]
async fn pending_seats_count_towards_seat_limit() {
    let (_directory, _clock, service) = start().await;
    assert!(matches!(
        service.start_pairing(DeviceKind::Seat, Some(0)).await,
        Err(LinkError::SeatLimit)
    ));
    let ticket = service
        .start_pairing(DeviceKind::Seat, Some(1))
        .await
        .unwrap();
    let mut offer = Offer::parse(&ticket.payload_uri, START).unwrap();
    offer.addrs = vec!["127.0.0.1".parse().unwrap()];
    pair(&offer, "Koltuk", SeatPlatform::Windows, timeouts())
        .await
        .unwrap();
    assert!(matches!(
        service.start_pairing(DeviceKind::Seat, Some(1)).await,
        Err(LinkError::SeatLimit)
    ));
    service.shutdown().await;
}

#[test]
fn platform_names_and_default_timeout() {
    assert_eq!(SeatPlatform::Windows.as_str(), "windows");
    assert_eq!(SeatPlatform::Macos.as_str(), "macos");
    assert_eq!(
        SeatPlatform::current(),
        if cfg!(target_os = "macos") {
            SeatPlatform::Macos
        } else {
            SeatPlatform::Windows
        }
    );
    assert_eq!(Timeouts::default().request, Duration::from_secs(10));
}

#[test]
fn working_address_deduplicates_caps_and_updates_port() {
    let first: IpAddr = "127.0.0.1".parse().unwrap();
    let mut record = SeatRecord::new(
        "a".repeat(32),
        BASE64.encode(&[7; 32]),
        1234,
        vec![first],
        "b".repeat(32),
        "sentetik-belirtec".into(),
        "Koltuk".into(),
        START,
    )
    .unwrap();
    record.addrs = (1..=8).map(|last| IpAddr::from([10, 0, 0, last])).collect();
    record.addrs.push(record.addrs[0]);
    record.note_working_address(SocketAddr::new(first, 4321));
    assert_eq!(record.port, 4321);
    assert_eq!(record.addrs.len(), 8);
    assert_eq!(record.addrs[0], first);
    let expected = record.addrs.clone();
    record.note_working_address(SocketAddr::new(first, 4321));
    assert_eq!(record.addrs, expected);
}
