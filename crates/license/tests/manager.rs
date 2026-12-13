//! Bellek içi depo ve sentetik imzalı sunucuyla uygulama yaşam döngüsü.

use std::{cell::RefCell, rc::Rc};

use naso_license::{
    ActivateRequest, DeactivateRequest, InstallKey, LicenseClaims, LicenseKey, LicenseManager,
    LicenseState, LicenseStorage, LicenseTransport, ManagerError, RefreshRequest, SigningKey,
    TransportResponse, sign_license,
};
use zeroize::Zeroizing;

const NOW: i64 = 2_000_000;
const DAY: i64 = 86_400;

#[derive(Default)]
struct Memory {
    bytes: Option<Vec<u8>>,
    loads: usize,
    saves: usize,
    fail_load: bool,
    fail_save: bool,
}

#[derive(Clone, Default)]
struct Storage(Rc<RefCell<Memory>>);

impl LicenseStorage for Storage {
    type Error = ();

    fn load(&self) -> Result<Option<Vec<u8>>, ()> {
        let mut memory = self.0.borrow_mut();
        memory.loads += 1;
        if memory.fail_load {
            return Err(());
        }
        Ok(memory.bytes.clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), ()> {
        let mut memory = self.0.borrow_mut();
        memory.saves += 1;
        if memory.fail_save {
            return Err(());
        }
        memory.bytes = Some(bytes.to_vec());
        Ok(())
    }

    fn delete(&self) -> Result<(), ()> {
        self.0.borrow_mut().bytes = None;
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
enum Reply {
    #[default]
    Good,
    Network,
    Http(u16),
    BadSignature,
    WrongInstall,
    WrongLicense,
    Expired,
    OfflineTooLong,
    Future,
    Malformed,
}

#[derive(Default)]
struct Server {
    reply: Reply,
    calls: Vec<String>,
    installs: Vec<String>,
}

#[derive(Clone, Default)]
struct Transport(Rc<RefCell<Server>>);

fn signer() -> SigningKey {
    SigningKey::from_hex(&"01".repeat(32)).unwrap()
}

impl LicenseTransport for Transport {
    type Error = ();

    fn post(&mut self, path: &str, json: &[u8]) -> Result<TransportResponse, ()> {
        let mut server = self.0.borrow_mut();
        server.calls.push(path.into());
        let (install, now) = match path {
            "/v1/activate" => {
                let request: ActivateRequest = serde_json::from_slice(json).unwrap();
                request.verify(request.timestamp).unwrap();
                (request.install_public_key, request.timestamp)
            }
            "/v1/refresh" => {
                let request: RefreshRequest = serde_json::from_slice(json).unwrap();
                request.verify(request.timestamp).unwrap();
                assert_eq!(request.license_id, "synthetic-license");
                (request.install_public_key, request.timestamp)
            }
            "/v1/deactivate" => {
                let request: DeactivateRequest = serde_json::from_slice(json).unwrap();
                request.verify(request.timestamp).unwrap();
                assert_eq!(request.license_id, "synthetic-license");
                (request.install_public_key, request.timestamp)
            }
            _ => panic!("unexpected path"),
        };
        server.installs.push(install.clone());
        match server.reply {
            Reply::Network => return Err(()),
            Reply::Http(status) => return Ok(response(status, Vec::new())),
            Reply::Malformed => return Ok(response(200, b"{}".to_vec())),
            _ => {}
        }
        if path == "/v1/deactivate" {
            return Ok(response(204, Vec::new()));
        }
        let mut claims = LicenseClaims {
            schema_version: 1,
            license_id: "synthetic-license".into(),
            install_public_key: install,
            clinic_name: "Sentetik Klinik".into(),
            seats: 2,
            issued_at: now,
            expires_at: now + 90 * DAY,
            offline_until: now + 30 * DAY,
        };
        match server.reply {
            Reply::WrongInstall => {
                claims.install_public_key =
                    InstallKey::from_secret(Zeroizing::new([9; 32])).public_key_hex();
            }
            Reply::WrongLicense => claims.license_id = "another-license".into(),
            Reply::Expired => {
                claims.issued_at = now - 2 * DAY;
                claims.expires_at = now;
            }
            Reply::OfflineTooLong => {
                claims.issued_at = now - 31 * DAY;
                claims.offline_until = now;
            }
            Reply::Future => claims.issued_at = now + 2 * DAY,
            _ => {}
        }
        let key = if matches!(server.reply, Reply::BadSignature) {
            SigningKey::from_hex(&"02".repeat(32)).unwrap()
        } else {
            signer()
        };
        let token = sign_license(&claims, &key).unwrap();
        Ok(response(
            200,
            serde_json::to_vec(&serde_json::json!({"token": token.expose()})).unwrap(),
        ))
    }
}

fn response(status: u16, body: Vec<u8>) -> TransportResponse {
    TransportResponse {
        status,
        body: Zeroizing::new(body),
    }
}

fn key() -> LicenseKey {
    "NF-00000-11111-ABCDE-ZYXWV".parse().unwrap()
}

fn manager(storage: &Storage, transport: &Transport) -> LicenseManager<Storage, Transport> {
    LicenseManager::new(
        storage.clone(),
        transport.clone(),
        Some(&signer().public_key_hex()),
        "0.1.0",
    )
    .unwrap()
}

fn token(storage: &Storage) -> Option<String> {
    let bytes = storage.0.borrow().bytes.clone().unwrap();
    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["token"]
        .as_str()
        .map(str::to_owned)
}

#[test]
fn activate_reopen_refresh_deactivate_and_reactivate_keep_identity() {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    assert_eq!(client.status(NOW).unwrap(), LicenseState::Missing);
    assert_eq!(storage.0.borrow().saves, 0);
    assert!(matches!(
        client.activate(key(), NOW).unwrap(),
        LicenseState::Valid(_)
    ));
    assert_eq!(storage.0.borrow().saves, 2); // identity first, verified token second
    assert!(
        !String::from_utf8(storage.0.borrow().bytes.clone().unwrap())
            .unwrap()
            .contains(&*key().expose())
    );
    drop(client);
    let mut client = manager(&storage, &transport);
    assert!(matches!(
        client.status(NOW).unwrap(),
        LicenseState::Valid(_)
    ));
    let before = token(&storage);
    assert!(matches!(
        client.refresh(NOW + DAY).unwrap(),
        LicenseState::Valid(_)
    ));
    assert_ne!(token(&storage), before);
    assert_eq!(client.deactivate(NOW + DAY).unwrap(), LicenseState::Missing);
    assert!(token(&storage).is_none());
    assert_eq!(client.deactivate(NOW + DAY).unwrap(), LicenseState::Missing);
    assert!(matches!(
        client.activate(key(), NOW + DAY).unwrap(),
        LicenseState::Valid(_)
    ));
    let server = transport.0.borrow();
    assert_eq!(
        server.calls,
        [
            "/v1/activate",
            "/v1/refresh",
            "/v1/deactivate",
            "/v1/activate"
        ]
    );
    assert!(server.installs.iter().all(|key| key == &server.installs[0]));
}

#[test]
fn disabled_never_loads_generates_saves_or_calls_network() {
    let storage = Storage::default();
    storage.0.borrow_mut().fail_load = true;
    storage.0.borrow_mut().fail_save = true;
    let transport = Transport::default();
    let mut client =
        LicenseManager::new(storage.clone(), transport.clone(), None, "0.1.0").unwrap();
    assert_eq!(client.status(NOW).unwrap(), LicenseState::Disabled);
    assert_eq!(client.activate(key(), NOW).unwrap(), LicenseState::Disabled);
    assert_eq!(client.refresh(NOW).unwrap(), LicenseState::Disabled);
    assert_eq!(client.deactivate(NOW).unwrap(), LicenseState::Disabled);
    assert_eq!(storage.0.borrow().loads, 0);
    assert_eq!(storage.0.borrow().saves, 0);
    assert!(transport.0.borrow().calls.is_empty());
    assert!(matches!(
        LicenseManager::new(storage, transport, Some("bad-key"), "0.1.0"),
        Err(ManagerError::InvalidServerKey)
    ));
}

#[test]
fn first_network_failure_keeps_installation_for_retry() {
    let storage = Storage::default();
    let transport = Transport::default();
    transport.0.borrow_mut().reply = Reply::Network;
    let mut client = manager(&storage, &transport);
    assert_eq!(client.activate(key(), NOW), Err(ManagerError::Transport));
    assert!(token(&storage).is_none());
    drop(client);
    transport.0.borrow_mut().reply = Reply::Good;
    let mut client = manager(&storage, &transport);
    client.activate(key(), NOW).unwrap();
    assert_eq!(
        transport.0.borrow().installs[0],
        transport.0.borrow().installs[1]
    );
}

#[test]
fn unverified_or_unusable_tokens_never_replace_the_local_token() {
    for (reply, rejected) in [
        (Reply::BadSignature, LicenseState::Invalid),
        (Reply::WrongInstall, LicenseState::WrongInstall),
        (Reply::Expired, LicenseState::Expired),
        (Reply::OfflineTooLong, LicenseState::OfflineTooLong),
        (Reply::Future, LicenseState::ClockRolledBack),
    ] {
        let storage = Storage::default();
        let transport = Transport::default();
        let mut client = manager(&storage, &transport);
        client.activate(key(), NOW).unwrap();
        let original = storage.0.borrow().bytes.clone();
        transport.0.borrow_mut().reply = reply;
        assert_eq!(
            client.refresh(NOW),
            Err(ManagerError::TokenRejected(rejected.clone()))
        );
        assert_eq!(storage.0.borrow().bytes, original);
        // Geçerli lisans varken etkinleştirme ağa gitmeden reddedilir.
        let calls = transport.0.borrow().calls.len();
        assert_eq!(
            client.activate(key(), NOW),
            Err(ManagerError::AlreadyActive)
        );
        assert_eq!(transport.0.borrow().calls.len(), calls);
        assert_eq!(storage.0.borrow().bytes, original);
        assert!(matches!(
            client.status(NOW).unwrap(),
            LicenseState::Valid(_)
        ));
        // İlk etkinleştirmede aynı yanıt belirteç kaydettirmez.
        let storage = Storage::default();
        let mut client = manager(&storage, &transport);
        assert_eq!(
            client.activate(key(), NOW),
            Err(ManagerError::TokenRejected(rejected))
        );
        assert!(token(&storage).is_none());
    }
}

#[test]
fn malformed_response_and_other_license_are_rejected() {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    client.activate(key(), NOW).unwrap();
    let original = token(&storage);
    for reply in [Reply::Malformed, Reply::WrongLicense, Reply::Http(204)] {
        transport.0.borrow_mut().reply = reply;
        assert_eq!(client.refresh(NOW), Err(ManagerError::InvalidResponse));
        assert_eq!(token(&storage), original);
    }
}

#[test]
fn expiry_offline_boundary_and_persisted_clock_rollback() {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    client.activate(key(), NOW).unwrap();
    assert!(matches!(
        client.status(NOW + 30 * DAY - 1).unwrap(),
        LicenseState::Valid(_)
    ));
    assert_eq!(
        client.status(NOW + 30 * DAY).unwrap(),
        LicenseState::OfflineTooLong
    );
    // Offline süresi dolunca da çevrimiçi yenileme yapılabilir.
    client.refresh(NOW + 30 * DAY).unwrap();
    assert_eq!(
        client.status(NOW + 120 * DAY).unwrap(),
        LicenseState::Expired
    );
    drop(client);
    let mut client = manager(&storage, &transport);
    assert_eq!(
        client.status(NOW + 119 * DAY - 1).unwrap(),
        LicenseState::ClockRolledBack
    );
    assert_eq!(
        client.status(NOW + 119 * DAY).unwrap(),
        LicenseState::OfflineTooLong
    );
    // Sunucu taze belirteç imzalarsa (isteğin saatini kabul etmiştir) üst sınır yeniden
    // kurulur: saati yanlışlıkla ileri gitmiş bilgisayar kalıcı olarak kilitli kalmaz.
    assert!(matches!(
        client.refresh(NOW).unwrap(),
        LicenseState::Valid(_)
    ));
    assert!(matches!(
        client.status(NOW).unwrap(),
        LicenseState::Valid(_)
    ));
}

#[test]
fn refresh_denials_clear_token_but_keep_identity_and_high_water() {
    for status in [403, 404] {
        let storage = Storage::default();
        let transport = Transport::default();
        let mut client = manager(&storage, &transport);
        client.activate(key(), NOW).unwrap();
        client.status(NOW + 2 * DAY).unwrap();
        transport.0.borrow_mut().reply = Reply::Http(status);
        assert_eq!(
            client.refresh(NOW + 2 * DAY),
            Err(ManagerError::Http(status))
        );
        assert!(token(&storage).is_none());
        drop(client);
        let mut client = manager(&storage, &transport);
        assert_eq!(client.status(NOW).unwrap(), LicenseState::Missing);
        // Taze olmayan yanıt üst sınırı sıfırlamaz.
        transport.0.borrow_mut().reply = Reply::Expired;
        assert!(client.activate(key(), NOW).is_err());
        assert!(token(&storage).is_none());
        transport.0.borrow_mut().reply = Reply::Good;
        client.activate(key(), NOW + 2 * DAY).unwrap();
        let server = transport.0.borrow();
        assert!(
            server
                .installs
                .iter()
                .all(|install| install == &server.installs[0])
        );
    }
}

#[test]
fn temporary_errors_and_failed_activation_preserve_existing_license() {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    client.activate(key(), NOW).unwrap();
    let original = token(&storage);
    for reply in [
        Reply::Network,
        Reply::Http(500),
        Reply::Http(429),
        Reply::Http(401),
    ] {
        transport.0.borrow_mut().reply = reply;
        assert!(client.refresh(NOW).is_err());
        assert!(client.deactivate(NOW).is_err());
        assert_eq!(token(&storage), original);
    }
    for status in [403, 404, 409] {
        transport.0.borrow_mut().reply = Reply::Http(status);
        assert_eq!(
            client.activate(key(), NOW),
            Err(ManagerError::AlreadyActive)
        );
        assert_eq!(token(&storage), original);
        let empty = Storage::default();
        let mut fresh = manager(&empty, &transport);
        assert_eq!(fresh.activate(key(), NOW), Err(ManagerError::Http(status)));
        assert!(token(&empty).is_none());
    }
}

#[test]
fn deactivate_unknown_is_idempotent_and_revoked_clears_token() {
    for (status, result) in [
        (404, Ok(LicenseState::Missing)),
        (403, Err(ManagerError::Http(403))),
    ] {
        let storage = Storage::default();
        let transport = Transport::default();
        let mut client = manager(&storage, &transport);
        client.activate(key(), NOW).unwrap();
        transport.0.borrow_mut().reply = Reply::Http(status);
        assert_eq!(client.deactivate(NOW), result);
        assert_eq!(client.status(NOW).unwrap(), LicenseState::Missing);
        assert!(token(&storage).is_none());
    }
}

#[test]
fn storage_failure_prevents_network_and_never_forgets_clock_or_revocation() {
    let storage = Storage::default();
    let transport = Transport::default();
    let mut client = manager(&storage, &transport);
    storage.0.borrow_mut().fail_save = true;
    assert_eq!(client.activate(key(), NOW), Err(ManagerError::Storage));
    assert!(transport.0.borrow().calls.is_empty());
    storage.0.borrow_mut().fail_save = false;
    client.activate(key(), NOW).unwrap();
    storage.0.borrow_mut().fail_save = true;
    assert_eq!(client.status(NOW + 2 * DAY), Err(ManagerError::Storage));
    assert_eq!(client.status(NOW), Err(ManagerError::Storage));
    storage.0.borrow_mut().fail_save = false;
    assert_eq!(client.status(NOW).unwrap(), LicenseState::ClockRolledBack);
    transport.0.borrow_mut().reply = Reply::Http(403);
    storage.0.borrow_mut().fail_save = true;
    assert_eq!(client.refresh(NOW + 2 * DAY), Err(ManagerError::Storage));
    assert_eq!(client.status(NOW + 2 * DAY), Err(ManagerError::Storage));
    storage.0.borrow_mut().fail_save = false;
    assert_eq!(client.status(NOW + 2 * DAY).unwrap(), LicenseState::Missing);
    assert!(token(&storage).is_none());
}

#[test]
fn corrupt_storage_fails_closed_and_bad_stored_signature_is_invalid() {
    let storage = Storage::default();
    let transport = Transport::default();
    storage.0.borrow_mut().bytes = Some(b"invalid-json".to_vec());
    assert!(matches!(
        LicenseManager::new(
            storage.clone(),
            transport.clone(),
            Some(&signer().public_key_hex()),
            "0.1.0"
        ),
        Err(ManagerError::InvalidRecord)
    ));
    storage.delete().unwrap();
    let mut client = manager(&storage, &transport);
    client.activate(key(), NOW).unwrap();
    drop(client);
    let mut state: serde_json::Value =
        serde_json::from_slice(storage.0.borrow().bytes.as_ref().unwrap()).unwrap();
    state["token"] = "bad-token".into();
    storage.0.borrow_mut().bytes = Some(serde_json::to_vec(&state).unwrap());
    let mut client = manager(&storage, &transport);
    assert_eq!(client.status(NOW).unwrap(), LicenseState::Invalid);
    assert_eq!(
        client.refresh(NOW),
        Err(ManagerError::TokenRejected(LicenseState::Invalid))
    );
}
