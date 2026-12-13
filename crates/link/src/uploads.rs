//! Devam ettirilebilir yüklemeler (ADR 0015): kota, parça yazımı, birleştirme ve temizlik.
//!
//! İki kilit vardır. `core` kayıtları korur ve kısa tutulur. Yükleme başına kilit, o
//! yüklemenin dosyalarını yazan ve silen her işi (parça, birleştirme, iptal, temizlik)
//! sıraya koyar. Sıra her zaman yükleme kilidi, sonra `core` kilididir.
//!
//! Bu modüldeki `&self` işlevleri bloklar; yalnız [`Shared::blocking`] içinden çağrılır.

use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    sync::{Arc, Weak},
};

use axum::http::StatusCode;
use naso_contracts::{MediaKind, ViewLabel};
use naso_imaging::IngestLimits;
use naso_store::{DeviceState, FileReader, FileStore, LinkUpload, StoreError, UploadState};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::{LinkError, devices::Core, error::HttpError, secret::random_hex, service::Shared};

/// Tek parçanın üst sınırı; yanıtlarda `chunk_size` olarak bildirilir.
pub(crate) const CHUNK_BYTES: usize = 4 * 1024 * 1024;
const VIDEO_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const TOTAL_BYTES: u64 = 20 * 1024 * 1024 * 1024;
const ACTIVE_PER_DEVICE: usize = 16;
const RECORDS_PER_DEVICE: usize = 32;
const RECORDS_TOTAL: usize = 256;
/// Çok küçük parçalarla dosya deposunun doldurulmasını önler (2 GiB, 4 MiB parçayla 512).
const MAX_CHUNKS: usize = 4096;
const PARTIAL_SECONDS: u64 = 24 * 60 * 60;
const COMPLETE_SECONDS: u64 = 30 * 24 * 60 * 60;
const SIGNATURE_BYTES: usize = 12;

/// Masaüstünün gördüğü tamamlanmış yükleme.
#[derive(Clone, Serialize)]
pub struct UploadInfo {
    /// Yüklemenin kimliği.
    pub id: String,
    /// Birleştirilmiş dosyanın dosya deposundaki kimliği.
    pub file_id: String,
    /// Ortam türü.
    pub kind: MediaKind,
    /// Çekim görünümü.
    pub view: Option<ViewLabel>,
    /// Dosya boyutu, bayt.
    pub size: u64,
    /// Telefonun çekim kimliği.
    pub capture_id: String,
    /// Gönderen cihazın adı; cihaz iptal edildiyse boş.
    pub device_name: Option<String>,
    /// Tamamlanma zamanı, Unix saniyesi.
    pub completed_at: u64,
    /// Bir işe bağlandı mı ([`crate::LinkService::mark_bound`]).
    pub bound: bool,
}

/// Telefonun açmak istediği yükleme.
pub(crate) struct NewUpload {
    pub(crate) capture_id: String,
    pub(crate) kind: MediaKind,
    pub(crate) view: Option<ViewLabel>,
    pub(crate) size: u64,
    pub(crate) sha256: [u8; 32],
}

/// Yükleme isteğinin reddi.
pub(crate) enum UploadError {
    /// Konum ya da durum uyuşmuyor; telefona güncel kayıt döner.
    Stale(Box<LinkUpload>),
    Http(HttpError),
    Internal(LinkError),
}

impl UploadError {
    pub(crate) fn refused(status: StatusCode, message: &'static str) -> Self {
        Self::Http(HttpError::new(status, message))
    }

    /// Yok ya da başka cihazın; ikisi ayırt edilemez.
    fn unknown() -> Self {
        Self::refused(StatusCode::NOT_FOUND, "Yükleme bulunamadı.")
    }
}

impl From<LinkError> for UploadError {
    fn from(error: LinkError) -> Self {
        Self::Internal(error)
    }
}

impl From<StoreError> for UploadError {
    fn from(error: StoreError) -> Self {
        Self::Internal(error.into())
    }
}

/// Yükleme başına yazma kilidi; kullanılmayan girdiler tutulmaz.
#[derive(Default)]
pub(crate) struct UploadLocks(std::sync::Mutex<HashMap<String, Weak<Mutex<()>>>>);

impl UploadLocks {
    fn entry(&self, id: &str) -> Arc<Mutex<()>> {
        let mut locks = match self.0.lock() {
            Ok(locks) => locks,
            Err(poisoned) => poisoned.into_inner(),
        };
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    pub(crate) async fn lock(&self, id: &str) -> OwnedMutexGuard<()> {
        self.entry(id).lock_owned().await
    }

    fn try_lock(&self, id: &str) -> Option<OwnedMutexGuard<()>> {
        self.entry(id).try_lock_owned().ok()
    }
}

/// Diske yazmadan ve kaydı ilerletmeden önce cihazın hâlâ onaylı olduğunu denetler.
/// İptal cihaz kaydını aynı `core` kilidi altında siler.
fn authorize(core: &Core, device_id: &str) -> Result<(), UploadError> {
    match core.store.device(device_id)? {
        Some(device) if device.state == DeviceState::Active => Ok(()),
        _ => Err(UploadError::Http(HttpError::UNAUTHORIZED)),
    }
}

fn owned(core: &Core, device_id: &str, id: &str) -> Result<LinkUpload, UploadError> {
    core.store
        .upload(id)?
        .filter(|upload| upload.device_id == device_id)
        .ok_or_else(UploadError::unknown)
}

#[derive(Debug, PartialEq, Eq)]
enum Due {
    Nothing,
    /// Yalnız artık kalmış parçalar silinir.
    Chunks,
    Delete,
}

fn due(upload: &LinkUpload, device_exists: bool, now: u64) -> Due {
    let age = now.saturating_sub(upload.updated_at);
    let expired = match upload.state {
        UploadState::Active | UploadState::Failed => !device_exists || age >= PARTIAL_SECONDS,
        UploadState::Complete => age >= COMPLETE_SECONDS,
        UploadState::Bound => false,
    };
    if expired {
        Due::Delete
    } else if !upload.pending_file_ids.is_empty()
        || (upload.state == UploadState::Active && upload.offset == upload.size)
        || (upload.state != UploadState::Active && !upload.chunk_file_ids.is_empty())
    {
        Due::Chunks
    } else {
        Due::Nothing
    }
}

fn has_signature(kind: MediaKind, head: &[u8]) -> bool {
    match kind {
        MediaKind::Photo => {
            head.starts_with(b"\xFF\xD8\xFF") || head.starts_with(b"\x89PNG\r\n\x1A\n")
        }
        // MP4 ve MOV: ISO temel medya dosyasının ilk kutusu `ftyp`.
        MediaKind::Video => {
            head.get(4..8) == Some(b"ftyp".as_slice())
                && matches!(
                    head.get(8..12),
                    Some(
                        b"isom"
                            | b"iso2"
                            | b"iso4"
                            | b"iso5"
                            | b"iso6"
                            | b"mp41"
                            | b"mp42"
                            | b"avc1"
                            | b"qt  "
                            | b"M4V "
                            | b"3gp4"
                            | b"3gp5"
                    )
                )
        }
    }
}

/// Parçaları sırayla çözüp tek akış yapar. Akışın sonunda özet ya da imza tutmazsa hata
/// verir; böylece dosya deposu yazmakta olduğu dosyayı kendisi siler.
struct Assembly<'a> {
    files: &'a FileStore,
    upload: &'a LinkUpload,
    next: usize,
    current: Option<FileReader>,
    digest: Sha256,
    head: Vec<u8>,
    length: u64,
    rejected: bool,
}

impl<'a> Assembly<'a> {
    fn new(files: &'a FileStore, upload: &'a LinkUpload) -> Self {
        Self {
            files,
            upload,
            next: 0,
            current: None,
            digest: Sha256::new(),
            head: Vec::new(),
            length: 0,
            rejected: false,
        }
    }
}

impl Read for Assembly<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        loop {
            if let Some(reader) = &mut self.current {
                let count = reader.read(output)?;
                if count > 0 {
                    let data = &output[..count];
                    self.digest.update(data);
                    let missing = SIGNATURE_BYTES.saturating_sub(self.head.len()).min(count);
                    self.head.extend_from_slice(&data[..missing]);
                    self.length += count as u64;
                    return Ok(count);
                }
                self.current = None;
            }
            let Some(id) = self.upload.chunk_file_ids.get(self.next) else {
                break;
            };
            self.current = Some(self.files.open_reader(id).map_err(io::Error::other)?);
            self.next += 1;
        }
        let digest: [u8; 32] = self.digest.clone().finalize().into();
        if self.length == self.upload.size
            && digest == self.upload.sha256
            && has_signature(self.upload.kind, &self.head)
        {
            Ok(0)
        } else {
            self.rejected = true;
            Err(io::ErrorKind::InvalidData.into())
        }
    }
}

impl Shared {
    /// Aynı `capture_id`, özet ve boyut için var olan yüklemeyi döndürür; yoksa kotayı
    /// ayırıp yenisini açar. Denetim ve kayıt tek kilit altındadır.
    pub(crate) fn create_upload(
        &self,
        device_id: &str,
        new: NewUpload,
    ) -> Result<LinkUpload, UploadError> {
        let capture = &new.capture_id;
        if capture.is_empty()
            || capture.chars().count() > 64
            || capture.chars().any(char::is_control)
        {
            return Err(UploadError::refused(
                StatusCode::BAD_REQUEST,
                "Çekim kimliği 1–64 karakter olmalı.",
            ));
        }
        let limit = match new.kind {
            MediaKind::Photo => IngestLimits::default().max_file_bytes,
            MediaKind::Video => VIDEO_BYTES,
        };
        if new.size == 0 {
            return Err(UploadError::refused(
                StatusCode::BAD_REQUEST,
                "Dosya boş olamaz.",
            ));
        }
        if new.size > limit {
            return Err(UploadError::refused(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Dosya boyutu sınırı aşıyor.",
            ));
        }
        let core = self.core.blocking_lock();
        authorize(&core, device_id)?;
        if let Some(existing) = core
            .store
            .find_upload(device_id, capture, &new.sha256, new.size)?
        {
            if existing.kind != new.kind || existing.view != new.view {
                return Err(UploadError::refused(
                    StatusCode::CONFLICT,
                    "Aynı çekim farklı tür ya da görünümle açılmış.",
                ));
            }
            return Ok(existing);
        }
        let active = core
            .store
            .device_uploads(device_id)?
            .iter()
            .filter(|upload| upload.state == UploadState::Active)
            .count();
        if active >= ACTIVE_PER_DEVICE {
            return Err(UploadError::refused(
                StatusCode::TOO_MANY_REQUESTS,
                "Bu cihazda çok fazla yarım yükleme var.",
            ));
        }
        if core.store.reserved_bytes()?.saturating_add(new.size) > TOTAL_BYTES {
            return Err(UploadError::refused(
                StatusCode::INSUFFICIENT_STORAGE,
                "Yükleme alanı dolu; bilgisayarda bekleyen yüklemeleri işleyin ya da silin.",
            ));
        }
        // Aynı core kilidinde sayım, Failed tahliyesi ve ekleme atomiktir.
        loop {
            let records = core.store.uploads()?;
            if records.len() < RECORDS_TOTAL
                && records.iter().filter(|u| u.device_id == device_id).count() < RECORDS_PER_DEVICE
            {
                break;
            }
            let oldest = records
                .iter()
                .filter(|u| u.device_id == device_id && u.state == UploadState::Failed)
                .min_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
            let Some(oldest) = oldest else {
                return Err(UploadError::refused(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Saklanan yükleme kaydı sınırı dolu.",
                ));
            };
            // core eldeyken beklenmez; kilit sırasını ters çevirmemek için yalnız try_lock.
            let Some(_lock) = self.locks.try_lock(&oldest.id) else {
                return Err(UploadError::refused(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Yükleme temizliği sürüyor; yeniden deneyin.",
                ));
            };
            for id in oldest
                .chunk_file_ids
                .iter()
                .chain(&oldest.pending_file_ids)
                .chain(oldest.file_id.iter())
            {
                self.files.delete(id)?;
            }
            core.store.delete_upload(&oldest.id)?;
        }
        let now = self.config.clock.now();
        let upload = LinkUpload {
            id: random_hex::<16>()?,
            device_id: device_id.to_owned(),
            capture_id: new.capture_id,
            kind: new.kind,
            view: new.view,
            size: new.size,
            sha256: new.sha256,
            offset: 0,
            chunk_file_ids: Vec::new(),
            pending_file_ids: Vec::new(),
            state: UploadState::Active,
            file_id: None,
            created_at: now,
            updated_at: now,
        };
        core.store.insert_upload(&upload)?;
        Ok(upload)
    }

    /// Cihazın kendi yüklemesi.
    pub(crate) fn own_upload(&self, device_id: &str, id: &str) -> Result<LinkUpload, UploadError> {
        let core = self.core.blocking_lock();
        authorize(&core, device_id)?;
        owned(&core, device_id, id)
    }

    /// Parçayı kalıcı yazıp konumu ilerletir; son parçada dosyayı doğrulayıp birleştirir.
    /// Çağıran yüklemenin kilidini tutar.
    pub(crate) fn append_chunk(
        &self,
        device_id: &str,
        id: &str,
        offset: u64,
        chunk: &[u8],
    ) -> Result<LinkUpload, UploadError> {
        let mut upload = {
            let core = self.core.blocking_lock();
            authorize(&core, device_id)?;
            owned(&core, device_id, id)?
        };
        if upload.state != UploadState::Active || upload.offset != offset {
            return Err(UploadError::Stale(Box::new(upload)));
        }
        if chunk.is_empty() {
            return Err(UploadError::refused(
                StatusCode::BAD_REQUEST,
                "Parça boş olamaz.",
            ));
        }
        if chunk.len() > CHUNK_BYTES || chunk.len() as u64 > upload.size - upload.offset {
            return Err(UploadError::refused(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Parça dosya boyutunu aşıyor.",
            ));
        }
        if upload.chunk_file_ids.len() >= MAX_CHUNKS {
            return Err(UploadError::refused(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Parça sayısı sınırı aşıldı; daha büyük parçalarla yeniden başlayın.",
            ));
        }
        // Kimlik diske yazımdan ÖNCE kalıcıdır; süreç kapanırsa sweep bunu siler.
        self.drop_pending(&mut upload)?;
        let chunk_id = self.files.allocate_id()?;
        upload.pending_file_ids.push(chunk_id.clone());
        self.commit(device_id, &upload)?;
        {
            let core = self.core.blocking_lock();
            authorize(&core, device_id)?;
            self.files.put_with_id(&chunk_id, chunk)?;
        }
        upload.chunk_file_ids.push(chunk_id);
        upload.pending_file_ids.clear();
        upload.offset += chunk.len() as u64;
        upload.updated_at = self.config.clock.now();
        self.commit(device_id, &upload)?;
        if upload.offset < upload.size {
            Ok(upload)
        } else {
            self.finish(device_id, upload)
        }
    }

    fn commit(&self, device_id: &str, upload: &LinkUpload) -> Result<(), UploadError> {
        let core = self.core.blocking_lock();
        authorize(&core, device_id)?;
        core.store.update_upload(upload)?;
        Ok(())
    }

    /// Son parça: parçalar akışla birleştirilir; özet ve imza tutarsa dosya depoya yazılır.
    fn finish(&self, device_id: &str, mut upload: LinkUpload) -> Result<LinkUpload, UploadError> {
        // İptal ve son dosyanın yazılması aynı kilit altında sıralanır.
        let core = self.core.blocking_lock();
        authorize(&core, device_id)?;
        let file_id = self.files.allocate_id()?;
        upload.pending_file_ids.push(file_id.clone());
        core.store.update_upload(&upload)?;
        let (written, rejected) = {
            let mut assembly = Assembly::new(&self.files, &upload);
            let written = self.files.put_with_id(&file_id, &mut assembly);
            (written, assembly.rejected)
        };
        match written {
            Ok(()) => {
                upload.pending_file_ids.clear();
                upload.state = UploadState::Complete;
                upload.file_id = Some(file_id.clone());
                // Kayıt kalıcı yazılamazsa yeni dosya da tutulmaz.
                if let Err(error) = core.store.update_upload(&upload) {
                    let _ = self.files.delete(&file_id);
                    return Err(error.into());
                }
            }
            Err(_) if rejected => {
                upload.state = UploadState::Failed;
                // put_with_id hata halinde dosyayı siler; kimlik yine kurtarmada izlenir.
                core.store.update_upload(&upload)?;
            }
            Err(error) => return Err(error.into()),
        }
        drop(core);
        self.drop_chunks(&mut upload);
        Ok(upload)
    }

    /// Yarım kalan yazmaları siler; silinemeyen kimlik kalıcı kayıtta kalır.
    fn drop_pending(&self, upload: &mut LinkUpload) -> Result<(), LinkError> {
        for id in &upload.pending_file_ids {
            self.files.delete(id)?;
        }
        upload.pending_file_ids.clear();
        self.core.blocking_lock().store.update_upload(upload)?;
        Ok(())
    }

    /// Gereksiz parçaları siler; silinemeyen kayıtta kalır ve temizlik yeniden dener.
    fn drop_chunks(&self, upload: &mut LinkUpload) {
        upload
            .chunk_file_ids
            .retain(|id| self.files.delete(id).is_err());
        if let Err(error) = self.core.blocking_lock().store.update_upload(upload) {
            tracing::warn!(%error, "yükleme kaydı güncellenemedi");
        }
    }

    /// Önce dosyaları, sonra kaydı siler; işe bağlanan yüklemenin dosyası kalır.
    /// Çağıran yüklemenin kilidini tutar.
    fn discard(&self, upload: &LinkUpload) -> Result<(), LinkError> {
        // Yarıda kalırsa kayıt durur ve silme yeniden denenir.
        for id in upload.chunk_file_ids.iter().chain(&upload.pending_file_ids) {
            self.files.delete(id)?;
        }
        if upload.state != UploadState::Bound
            && let Some(id) = &upload.file_id
        {
            self.files.delete(id)?;
        }
        self.core.blocking_lock().store.delete_upload(&upload.id)?;
        Ok(())
    }

    /// Telefonun yarım ya da başarısız yüklemesini siler. Çağıran yüklemenin kilidini tutar.
    pub(crate) fn cancel_upload(&self, device_id: &str, id: &str) -> Result<(), UploadError> {
        let upload = {
            let core = self.core.blocking_lock();
            authorize(&core, device_id)?;
            owned(&core, device_id, id)?
        };
        if matches!(upload.state, UploadState::Complete | UploadState::Bound) {
            return Err(UploadError::refused(
                StatusCode::CONFLICT,
                "Tamamlanmış yükleme telefondan silinemez.",
            ));
        }
        Ok(self.discard(&upload)?)
    }

    pub(crate) fn completed_uploads(&self) -> Result<Vec<UploadInfo>, LinkError> {
        let core = self.core.blocking_lock();
        let names: HashMap<String, String> = core
            .store
            .devices()?
            .into_iter()
            .map(|device| (device.id, device.name))
            .collect();
        let mut completed: Vec<_> = core
            .store
            .uploads()?
            .into_iter()
            .filter_map(|upload| {
                let bound = match upload.state {
                    UploadState::Complete => false,
                    UploadState::Bound => true,
                    UploadState::Active | UploadState::Failed => return None,
                };
                Some(UploadInfo {
                    file_id: upload.file_id?,
                    device_name: names.get(&upload.device_id).cloned(),
                    id: upload.id,
                    kind: upload.kind,
                    view: upload.view,
                    size: upload.size,
                    capture_id: upload.capture_id,
                    completed_at: upload.updated_at,
                    bound,
                })
            })
            .collect();
        completed.sort_by(|a, b| (a.completed_at, &a.id).cmp(&(b.completed_at, &b.id)));
        Ok(completed)
    }

    /// Masaüstünün sildiği yükleme. Çağıran yüklemenin kilidini tutar.
    pub(crate) fn remove_upload(&self, id: &str) -> Result<(), LinkError> {
        let upload = self.core.blocking_lock().store.upload(id)?;
        let upload = upload.ok_or(LinkError::NotFound)?;
        if upload.state == UploadState::Bound {
            return Err(LinkError::Conflict);
        }
        self.discard(&upload)
    }

    pub(crate) fn erase_file(
        &self,
        file_id: &str,
        upload_id: Option<&str>,
    ) -> Result<(), LinkError> {
        self.files.delete(file_id)?;
        if let Some(id) = upload_id {
            let upload = self.core.blocking_lock().store.upload(id)?;
            if let Some(upload) = upload.filter(|upload| upload.file_id.as_deref() == Some(file_id))
            {
                self.discard(&upload)?;
            }
        }
        Ok(())
    }

    /// İş kabul edilirken kilit tutulur; yalnız bu kabulün yaptığı geçiş geri alınır.
    pub(crate) fn bind_for_job(&self, id: &str, file_id: &str) -> Result<bool, LinkError> {
        let core = self.core.blocking_lock();
        let mut upload = core.store.upload(id)?.ok_or(LinkError::NotFound)?;
        if upload.file_id.as_deref() != Some(file_id) {
            return Err(LinkError::Conflict);
        }
        self.files.size(file_id)?;
        match upload.state {
            UploadState::Complete => {
                upload.state = UploadState::Bound;
                core.store.update_upload(&upload)?;
                Ok(true)
            }
            UploadState::Bound => Ok(false),
            _ => Err(LinkError::Conflict),
        }
    }

    /// Çağıran yükleme kilidini iş kabulü boyunca tutar.
    pub(crate) fn unbind_upload(&self, id: &str) -> Result<(), LinkError> {
        let core = self.core.blocking_lock();
        let mut upload = core.store.upload(id)?.ok_or(LinkError::NotFound)?;
        if upload.state == UploadState::Bound {
            upload.state = UploadState::Complete;
            core.store.update_upload(&upload)?;
        }
        Ok(())
    }

    pub(crate) fn upload_of_file(&self, file_id: &str) -> Result<Option<String>, LinkError> {
        let uploads = self.core.blocking_lock().store.uploads()?;
        Ok(uploads
            .into_iter()
            .find(|upload| upload.file_id.as_deref() == Some(file_id))
            .map(|upload| upload.id))
    }

    /// Çağıran yüklemenin kilidini tutar.
    pub(crate) fn bind_upload(&self, id: &str, file_id: &str) -> Result<bool, LinkError> {
        let core = self.core.blocking_lock();
        let Some(mut upload) = core
            .store
            .upload(id)?
            .filter(|upload| upload.file_id.as_deref() == Some(file_id))
        else {
            return Ok(false);
        };
        if upload.state == UploadState::Complete {
            upload.state = UploadState::Bound;
            core.store.update_upload(&upload)?;
        }
        Ok(upload.state == UploadState::Bound)
    }

    fn unfinished_uploads(&self, device_id: &str) -> Result<Vec<String>, LinkError> {
        let uploads = self.core.blocking_lock().store.device_uploads(device_id)?;
        Ok(uploads
            .into_iter()
            .filter(|upload| matches!(upload.state, UploadState::Active | UploadState::Failed))
            .map(|upload| upload.id)
            .collect())
    }

    /// Çağıran yüklemenin kilidini tutar.
    fn purge_unfinished(&self, id: &str) -> Result<bool, LinkError> {
        let upload = self.core.blocking_lock().store.upload(id)?;
        match upload {
            Some(upload) if matches!(upload.state, UploadState::Active | UploadState::Failed) => {
                self.discard(&upload)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Temizlik bekleyen yüklemeler.
    fn due_uploads(&self) -> Result<Vec<String>, LinkError> {
        let core = self.core.blocking_lock();
        let now = self.config.clock.now();
        let devices: HashSet<String> = core
            .store
            .devices()?
            .into_iter()
            .map(|device| device.id)
            .collect();
        Ok(core
            .store
            .uploads()?
            .into_iter()
            .filter(|upload| due(upload, devices.contains(&upload.device_id), now) != Due::Nothing)
            .map(|upload| upload.id)
            .collect())
    }

    /// Kilit altında yeniden değerlendirip temizler. Çağıran yüklemenin kilidini tutar.
    fn expire_upload(&self, id: &str) -> Result<(), LinkError> {
        let (mut upload, device_exists) = {
            let core = self.core.blocking_lock();
            let Some(upload) = core.store.upload(id)? else {
                return Ok(());
            };
            let exists = core.store.device(&upload.device_id)?.is_some();
            (upload, exists)
        };
        self.drop_pending(&mut upload)?;
        if upload.state == UploadState::Active && upload.offset == upload.size {
            // Son parça kalıcı, birleştirme kesilmiş: yeniden oluşturma gerekir.
            upload.state = UploadState::Failed;
            self.core.blocking_lock().store.update_upload(&upload)?;
        }
        match due(&upload, device_exists, self.config.clock.now()) {
            Due::Delete => self.discard(&upload),
            Due::Chunks => {
                self.drop_chunks(&mut upload);
                Ok(())
            }
            Due::Nothing => Ok(()),
        }
    }

    /// İptal edilen cihazın yarım yüklemelerini, süren yazmaları bekleyerek siler.
    pub(crate) async fn purge_device(self: &Arc<Self>, device_id: &str) -> Result<bool, LinkError> {
        let device = device_id.to_owned();
        let ids = self
            .blocking(move |shared| shared.unfinished_uploads(&device))
            .await?;
        let mut purged = false;
        for id in ids {
            let lock = self.locks.lock(&id).await;
            purged |= self
                .blocking(move |shared| {
                    let _lock = lock;
                    shared.purge_unfinished(&id)
                })
                .await?;
        }
        Ok(purged)
    }

    /// Süresi dolan yarım (24 saat) ve işe bağlanmayan (30 gün) yüklemeleri siler.
    pub(crate) async fn sweep(self: &Arc<Self>) -> Result<(), LinkError> {
        for id in self.blocking(Shared::due_uploads).await? {
            // Yazılmakta olan yükleme atlanır; sonraki turda yeniden bakılır.
            let Some(lock) = self.locks.try_lock(&id) else {
                continue;
            };
            let expired = self
                .blocking(move |shared| {
                    let _lock = lock;
                    shared.expire_upload(&id)
                })
                .await;
            if let Err(error) = expired {
                tracing::warn!(%error, "yükleme temizlenemedi");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upload(state: UploadState, chunks: usize) -> LinkUpload {
        LinkUpload {
            id: "1".repeat(32),
            device_id: "2".repeat(32),
            capture_id: "sentetik".into(),
            kind: MediaKind::Photo,
            view: None,
            size: 10,
            sha256: [0; 32],
            offset: 0,
            chunk_file_ids: vec!["3".repeat(32); chunks],
            pending_file_ids: Vec::new(),
            state,
            file_id: None,
            created_at: 1000,
            updated_at: 1000,
        }
    }

    #[test]
    fn partial_and_unbound_uploads_expire_bound_ones_do_not() {
        use UploadState::{Active, Bound, Complete, Failed};
        for (state, chunks, device, age, expected) in [
            (Active, 1, true, PARTIAL_SECONDS - 1, Due::Nothing),
            (Active, 1, true, PARTIAL_SECONDS, Due::Delete),
            (Active, 1, false, 0, Due::Delete),
            (Failed, 0, true, 0, Due::Nothing),
            (Failed, 1, true, 0, Due::Chunks),
            (Failed, 0, true, PARTIAL_SECONDS, Due::Delete),
            (Complete, 0, false, COMPLETE_SECONDS - 1, Due::Nothing),
            (Complete, 2, true, 0, Due::Chunks),
            (Complete, 0, true, COMPLETE_SECONDS, Due::Delete),
            (Bound, 0, false, 10 * COMPLETE_SECONDS, Due::Nothing),
            (Bound, 1, true, 0, Due::Chunks),
        ] {
            let upload = upload(state, chunks);
            assert_eq!(
                due(&upload, device, 1000 + age),
                expected,
                "{state:?} {age}"
            );
        }
    }

    #[test]
    fn signatures_must_match_the_media_kind() {
        let jpeg = b"\xFF\xD8\xFF\xE0\0\0\0\0";
        let png = b"\x89PNG\r\n\x1A\n";
        let mp4 = b"\0\0\0\x18ftypisom";
        for head in [&jpeg[..], png] {
            assert!(has_signature(MediaKind::Photo, head));
            assert!(!has_signature(MediaKind::Video, head));
        }
        assert!(has_signature(MediaKind::Video, mp4));
        assert!(!has_signature(MediaKind::Video, &mp4[..8]));
        assert!(!has_signature(MediaKind::Photo, mp4));
        for kind in [MediaKind::Photo, MediaKind::Video] {
            assert!(!has_signature(kind, b""));
            assert!(!has_signature(kind, b"\xFF\xD8"));
            assert!(!has_signature(kind, b"metin dosyasi"));
        }
    }

    #[tokio::test]
    async fn upload_locks_serialize_and_do_not_accumulate() {
        let locks = UploadLocks::default();
        let held = locks.lock("a").await;
        assert!(locks.try_lock("a").is_none());
        assert!(locks.try_lock("b").is_some());
        drop(held);
        assert!(locks.try_lock("a").is_some());
        let _last = locks.lock("c").await;
        assert_eq!(locks.0.lock().unwrap().len(), 1);
    }
}
