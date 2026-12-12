//! Cihaz kayıtlarının yaşam döngüsü: eşleştirme, kimlik doğrulama, süre dolumu ve iptal.

use std::{collections::HashMap, net::IpAddr};

use naso_store::{DevicePlatform, DeviceState, LinkDevice, LinkStore, UploadState};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::{
    LinkError,
    pairing::{Pairing, RateLimit},
    secret::{random_hex, sha256},
    service::Shared,
};

const PENDING_SECONDS: u64 = 10 * 60;
const IDLE_SECONDS: u64 = 90 * 24 * 60 * 60;

/// Belirteç özeti içermeyen masaüstü cihaz görünümü.
#[derive(Clone, Serialize)]
pub struct DeviceInfo {
    /// Kalıcı cihaz kimliği.
    pub id: String,
    /// Telefonun bildirdiği cihaz adı.
    pub name: String,
    /// Telefonun işletim sistemi.
    pub platform: DevicePlatform,
    /// Masaüstü onay durumu.
    pub state: DeviceState,
    /// Oluşturulma zamanı, Unix saniyesi.
    pub created_at: u64,
    /// Son yetkili kullanım zamanı, Unix saniyesi.
    pub last_seen_at: u64,
    /// Bu çalışma sırasında görülen eş adresi; yeniden açılışta bilinmeyebilir.
    pub address: Option<IpAddr>,
}

/// Tek kilit altındaki değişebilir durum.
///
/// İptal bu kilidi tutarak çalışır. Yükleme tamamlama adımı da aynı kilidi almalı, cihazın
/// hâlâ etkin olduğunu yeniden denetlemeli ve dosya yazımını kilidi bırakmadan bitirmelidir.
pub(crate) struct Core {
    pub(crate) store: LinkStore,
    pub(crate) pairing: Option<Pairing>,
    pub(crate) attempts: RateLimit,
    pub(crate) addresses: HashMap<String, IpAddr>,
}

impl Core {
    pub(crate) fn new(store: LinkStore) -> Self {
        Self {
            store,
            pairing: None,
            attempts: RateLimit::default(),
            addresses: HashMap::new(),
        }
    }

    pub(crate) fn info(&self, device: LinkDevice) -> DeviceInfo {
        let address = self.addresses.get(&device.id).copied();
        DeviceInfo {
            id: device.id,
            name: device.name,
            platform: device.platform,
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
    pub(crate) state: DeviceState,
}

/// Yeni eşleşen cihaz; belirteç yalnız bu yanıtla bir kez verilir.
pub(crate) struct Paired {
    pub(crate) device_id: String,
    pub(crate) token: Zeroizing<String>,
}

fn expired(device: &LinkDevice, now: u64) -> bool {
    match device.state {
        DeviceState::Pending => now.saturating_sub(device.created_at) >= PENDING_SECONDS,
        DeviceState::Active => now.saturating_sub(device.last_seen_at) >= IDLE_SECONDS,
    }
}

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

    /// Cihazı ve yarım yüklemelerini siler; silinecek bir şey bulunduysa `true` döner.
    ///
    /// Tamamlanmış yüklemeler kalır (ADR 0015: iptal yalnız yarım yüklemeleri siler).
    pub(crate) fn remove_device(&self, core: &mut Core, id: &str) -> Result<bool, LinkError> {
        // Önce yetki kaldırılır. Temizlik yarıda kalırsa yükleme satırı korunur ve aynı
        // kimlikle yeniden iptal çağrısı temizliği tamamlar.
        let mut found = core.store.delete_device(id)?;
        core.addresses.remove(id);
        for upload in core.store.device_uploads(id)? {
            if upload.state == UploadState::Complete {
                continue;
            }
            for chunk in &upload.chunk_file_ids {
                self.files.delete(chunk)?;
            }
            core.store.delete_upload(&upload.id)?;
            found = true;
        }
        Ok(found)
    }

    pub(crate) async fn allow_pairing_attempt(&self, source: IpAddr) -> bool {
        let mut core = self.core.lock().await;
        core.attempts.allow(source, self.config.clock.now())
    }

    /// Kod geçerliyse onay bekleyen cihaz oluşturur; geçersizse boş döner.
    pub(crate) async fn pair(
        &self,
        code: &str,
        name: String,
        platform: DevicePlatform,
        peer: IpAddr,
    ) -> Result<Option<Paired>, LinkError> {
        let mut core = self.core.lock().await;
        let now = self.config.clock.now();
        if !core
            .pairing
            .as_ref()
            .is_some_and(|pairing| pairing.accepts(code, now))
        {
            return Ok(None);
        }
        let token = Zeroizing::new(random_hex::<32>()?);
        let device = LinkDevice {
            id: random_hex::<16>()?,
            name,
            platform,
            token_hash: sha256(token.as_bytes()),
            state: DeviceState::Pending,
            created_at: now,
            last_seen_at: now,
        };
        core.store.insert_device(&device)?;
        // Kod, cihaz kalıcı yazıldıktan sonra ve aynı kilit altında tüketilir.
        core.pairing = None;
        core.addresses.insert(device.id.clone(), peer);
        Ok(Some(Paired {
            device_id: device.id,
            token,
        }))
    }

    /// Belirtecin geçerli cihazını bulur; son kullanım zamanını ve adresini günceller.
    pub(crate) async fn authenticate(
        &self,
        token: &str,
        peer: IpAddr,
    ) -> Result<Option<Authenticated>, LinkError> {
        let hash = sha256(token.as_bytes());
        let mut core = self.core.lock().await;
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
        Ok(Some(Authenticated {
            id: device.id,
            state: device.state,
        }))
    }
}
