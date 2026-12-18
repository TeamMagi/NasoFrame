//! Cihaz kayıtlarının yaşam döngüsü: eşleştirme, kimlik doğrulama, süre dolumu ve iptal.

use std::{collections::HashMap, net::IpAddr, sync::atomic::Ordering};

use naso_store::{DeviceKind, DevicePlatform, DeviceState, LinkDevice, LinkStore};
use serde::Serialize;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::{
    LinkError,
    pairing::{Pairing, RateLimit},
    secret::{random_hex, sha256},
    service::Shared,
};

const PENDING_SECONDS: u64 = 10 * 60;
const IDLE_SECONDS: u64 = 90 * 24 * 60 * 60;
const SEAT_IDLE_SECONDS: u64 = 30 * 24 * 60 * 60;

/// Belirteç özeti içermeyen masaüstü cihaz görünümü.
#[derive(Clone, Serialize)]
pub struct DeviceInfo {
    /// Kalıcı cihaz kimliği.
    pub id: String,
    /// Cihazın bildirdiği ad.
    pub name: String,
    /// Cihazın işletim sistemi.
    pub platform: DevicePlatform,
    /// Eşleşen cihazın türü.
    pub kind: DeviceKind,
    /// Masaüstü onay durumu.
    pub state: DeviceState,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: u64,
    /// Son yetkili kullanım zamanı, Unix saniyesi.
    pub last_seen_at: u64,
    /// Bu çalışma sırasında görülen eş adresi; yeniden açılışta bilinmeyebilir.
    pub address: Option<IpAddr>,
}

/// `core` kilidi altındaki değişebilir durum.
///
/// İptal cihaz kaydını bu kilit altında siler. Yükleme yazmaları aynı kilit altında cihazın
/// hâlâ onaylı olduğunu denetlemeden kaydı ilerletmez (bkz. `uploads` modülü).
pub(crate) struct Core {
    pub(crate) store: LinkStore,
    pub(crate) pairing: Option<Pairing>,
    pub(crate) attempts: RateLimit,
    pub(crate) addresses: HashMap<String, IpAddr>,
    /// Etkin koltuk yanıtlarını cihaz silindiğinde uyandırır.
    pub(crate) cancel: HashMap<String, watch::Sender<bool>>,
}

impl Core {
    pub(crate) fn new(store: LinkStore) -> Self {
        Self {
            store,
            pairing: None,
            attempts: RateLimit::default(),
            addresses: HashMap::new(),
            cancel: HashMap::new(),
        }
    }

    pub(crate) fn info(&self, device: LinkDevice) -> DeviceInfo {
        let address = self.addresses.get(&device.id).copied();
        DeviceInfo {
            id: device.id,
            name: device.name,
            platform: device.platform,
            kind: device.kind,
            state: device.state,
            created_at: device.created_at,
            last_seen_at: device.last_seen_at,
            address,
        }
    }
}

/// İstek sahibi cihaz; belirteci ya da özetini taşımaz.
#[derive(Clone)]
pub(crate) struct Authenticated {
    pub(crate) id: String,
    /// Kalıcı kayıttan doğrulanan cihaz türü.
    pub(crate) kind: DeviceKind,
    pub(crate) state: DeviceState,
    /// Etkin koltuğun iptal veya süre dolumu bildirimi.
    pub(crate) cancel: Option<watch::Receiver<bool>>,
}

/// Yeni eşleşen cihaz; belirteç yalnız bu yanıtla bir kez verilir.
pub(crate) struct Paired {
    pub(crate) device_id: String,
    pub(crate) token: Zeroizing<String>,
}

fn expired(device: &LinkDevice, now: u64) -> bool {
    match device.state {
        DeviceState::Pending => now.saturating_sub(device.created_at) >= PENDING_SECONDS,
        DeviceState::Active => {
            let idle_seconds = match device.kind {
                DeviceKind::Phone => IDLE_SECONDS,
                DeviceKind::Seat => SEAT_IDLE_SECONDS,
            };
            now.saturating_sub(device.last_seen_at) >= idle_seconds
        }
    }
}

/// `allow_pairing_attempt` dışındaki `&self` işlevleri bloklar; [`Shared::blocking`] içinden
/// çağrılır.
impl Shared {
    /// Süresi dolan cihazları siler ve kalanları döndürür.
    pub(crate) fn prune(&self, core: &mut Core) -> Result<Vec<LinkDevice>, LinkError> {
        let now = self.config.clock.now();
        let mut live = Vec::new();
        for device in core.store.devices()? {
            if expired(&device, now) {
                self.remove_device(core, &device.id)?;
            } else {
                live.push(device);
            }
        }
        Ok(live)
    }

    /// Cihazın yetkisini kaldırır; kayıt varsa `true` döner.
    ///
    /// Yarım yüklemeleri iptal çağrısı ya da temizlik turu, yükleme kilidiyle siler.
    pub(crate) fn remove_device(&self, core: &mut Core, id: &str) -> Result<bool, LinkError> {
        let found = core.store.delete_device(id)?;
        if let Some(cancel) = core.cancel.remove(id) {
            let _ = cancel.send(true);
        }
        core.addresses.remove(id);
        Ok(found)
    }

    pub(crate) async fn allow_pairing_attempt(&self, source: IpAddr) -> bool {
        let mut core = self.core.lock().await;
        core.attempts.allow(source, self.config.clock.now())
    }

    /// Kod geçerliyse onay bekleyen cihaz oluşturur; geçersizse boş döner.
    pub(crate) fn pair(
        &self,
        code: &str,
        name: String,
        platform: DevicePlatform,
        kind: DeviceKind,
        peer: IpAddr,
    ) -> Result<Option<Paired>, LinkError> {
        let mut core = self.core.blocking_lock();
        let now = self.config.clock.now();
        let Some(pairing) = core.pairing.as_ref() else {
            return Ok(None);
        };
        if !pairing.accepts(code, now) || pairing.kind != kind {
            return Ok(None);
        }
        let seat_limit = pairing.seat_limit;
        if kind == DeviceKind::Seat {
            let seats = self
                .prune(&mut core)?
                .into_iter()
                .filter(|device| device.kind == DeviceKind::Seat)
                .count();
            if seat_limit.is_some_and(|limit| seats >= limit) {
                return Err(LinkError::SeatLimit);
            }
        }
        let token = Zeroizing::new(random_hex::<32>()?);
        let device = LinkDevice {
            id: random_hex::<16>()?,
            name,
            platform,
            kind,
            token_hash: sha256(token.as_bytes()),
            state: DeviceState::Pending,
            created_at: now,
            last_seen_at: now,
        };
        core.store.insert_device(&device)?;
        if kind == DeviceKind::Seat {
            self.seat_active.store(true, Ordering::Release);
        }
        // Kod, cihaz kalıcı yazıldıktan sonra ve aynı kilit altında tüketilir.
        core.pairing = None;
        core.addresses.insert(device.id.clone(), peer);
        Ok(Some(Paired {
            device_id: device.id,
            token,
        }))
    }

    /// Belirtecin geçerli cihazını bulur; son kullanım zamanını ve adresini günceller.
    pub(crate) fn authenticate(
        &self,
        hash: [u8; 32],
        peer: IpAddr,
    ) -> Result<Option<Authenticated>, LinkError> {
        let mut core = self.core.blocking_lock();
        let Some(mut device) = self
            .prune(&mut core)?
            .into_iter()
            .find(|device| device.token_hash == hash)
        else {
            return Ok(None);
        };
        let now = self.config.clock.now();
        if now > device.last_seen_at {
            device.last_seen_at = now;
            core.store.update_device(&device)?;
        }
        core.addresses.insert(device.id.clone(), peer);
        // Abonelik ve cihaz silme aynı çekirdek kilidi altında sıralanır.
        let cancel =
            (device.kind == DeviceKind::Seat && device.state == DeviceState::Active).then(|| {
                core.cancel
                    .entry(device.id.clone())
                    .or_insert_with(|| watch::channel(false).0)
                    .subscribe()
            });
        Ok(Some(Authenticated {
            id: device.id,
            kind: device.kind,
            state: device.state,
            cancel,
        }))
    }
}
