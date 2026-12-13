//! HTTP istemcisi ve şifreli depo uygulamasından bağımsız lisans yaşam döngüsü.

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    ActivateRequest, DeactivateRequest, InstallKey, LicenseKey, LicenseState, RefreshRequest,
    evaluate, verify_license,
};

const MAX_RECORD_BYTES: usize = 128 * 1024;
/// Sunucu belirtecinin "taze" sayıldığı en büyük saat farkı (saniye).
const FRESH_SECONDS: u64 = 86_400;

/// Tek lisans kaydının deposu. Uygulama baytları diskte şifreli saklamalıdır.
///
/// Yönetici ömrü boyunca depoya tek yazıcı olmalıdır. `save` eski kaydı atomik
/// değiştirmelidir. `delete` tüm kurulum kimliğini unutur; bırakma işlemi bunun
/// yerine yalnız belirteci temizleyip anahtarı ve zaman üst sınırını saklar.
pub trait LicenseStorage {
    /// Depo hatası; yönetici bu hatanın içeriğini dışarıya aktarmaz.
    type Error;
    /// Kayıt yoksa `None` döndürür; dönen açık baytlar günlüklenmemelidir.
    fn load(&self) -> Result<Option<Vec<u8>>, Self::Error>;
    /// Hassas kayıt baytlarını atomik ve kalıcı olarak saklar.
    fn save(&self, bytes: &[u8]) -> Result<(), Self::Error>;
    /// Kaydı siler; kayıt zaten yoksa başarı döndürür.
    fn delete(&self) -> Result<(), Self::Error>;
}

/// Bloklayan JSON POST taşıyıcısı. Çağıran bunu gerekirse bir işçi iş parçacığında çalıştırır.
///
/// Gerçek uygulama güvenilen sunucuya TLS, zaman aşımı ve yanıt boyutu sınırı
/// uygulamalı; istek/yanıt gövdelerini günlüklememelidir. Yollar sabittir.
pub trait LicenseTransport {
    /// Ağ hatası; yönetici bu hatanın içeriğini dışarıya aktarmaz.
    type Error;
    /// Yola JSON baytlarını POST eder; hata gövdeleri yetkilendirme kararı için kullanılmaz.
    fn post(&mut self, path: &str, json: &[u8]) -> Result<TransportResponse, Self::Error>;
}

/// Taşıyıcı yanıtı; gövde hassas olabilir, hata ayıklama çıktısına aktarılmaz.
pub struct TransportResponse {
    /// HTTP durum kodu.
    pub status: u16,
    /// Ham JSON yanıtı; bırakmada boş gövdedir. Kullanım sonunda sıfırlanır.
    pub body: Zeroizing<Vec<u8>>,
}

/// Lisans yönetimi hatası; anahtar, belirteç ve ağ gövdeleri içermez.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManagerError {
    /// Şifreli depo okunamadı veya kaydedilemedi.
    #[error("Lisans deposu işlemi başarısız")]
    Storage,
    /// Kalıcı kaydın biçimi veya sürümü desteklenmiyor.
    #[error("Lisans kaydı geçersiz")]
    InvalidRecord,
    /// Yapılandırılan sunucu açık anahtarı geçersizdir; denetim kapatılmaz.
    #[error("Lisans sunucusu açık anahtarı geçersiz")]
    InvalidServerKey,
    /// İşletim sisteminin rastgelelik kaynağı kullanılamıyor.
    #[error("Kurulum anahtarı üretilemedi")]
    RandomUnavailable,
    /// İstek sunucuya ulaştırılamadı; mevcut belirteç korunur.
    #[error("Lisans sunucusuna erişilemedi")]
    Transport,
    /// Sunucu işlemi reddetti; yalnız durum kodu dışarıya aktarılır.
    #[error("Lisans sunucusu işlemi reddetti ({0})")]
    Http(u16),
    /// Başarılı yanıtın JSON yapısı veya beklenen durum kodu geçersizdir.
    #[error("Lisans sunucusunun yanıtı geçersiz")]
    InvalidResponse,
    /// Yeni belirteç doğrulanamadı; eski belirteç korunur.
    #[error("Lisans belirteci kabul edilmedi")]
    TokenRejected(LicenseState),
    /// Geçerli bir lisans varken başka etkinleştirme yapılmaz; önce bırakılmalıdır.
    #[error("Etkin lisans var; değiştirmek için önce bırakın")]
    AlreadyActive,
    /// Yenileme için doğrulanabilir bir yerel belirteç yoktur.
    #[error("Yenilenecek lisans bulunamadı")]
    Missing,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredState {
    schema_version: u32,
    install_secret: [u8; 32],
    token: Option<String>,
    high_water: i64,
}

impl Drop for StoredState {
    fn drop(&mut self) {
        self.install_secret.zeroize();
        self.token.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenResponse {
    token: String,
}

impl Drop for TokenResponse {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

/// Tek yazıcılı lisans yöneticisi. Sırlar Debug/Display olarak dışarıya verilmez.
///
/// Sunucu anahtarı yoksa bütün yöntemler `Disabled` döndürür ve depo/ağ kullanılmaz.
/// İlk etkinleştirmede kurulum anahtarı ağ isteğinden **önce** saklanır; bağlantı
/// koparsa yeniden deneme aynı kurulumu kullanır. Lisans anahtarı saklanmaz.
pub struct LicenseManager<S, T> {
    storage: S,
    transport: T,
    server_public_key: Option<String>,
    app_version: String,
    stored: Option<StoredState>,
    persistence_pending: bool,
}

impl<S: LicenseStorage, T: LicenseTransport> LicenseManager<S, T> {
    /// Kaydı yükler; anahtar üretmez ve ağa erişmez. Bozuk kayıt sessizce sıfırlanmaz.
    pub fn new(
        storage: S,
        transport: T,
        server_public_key: Option<&str>,
        app_version: impl Into<String>,
    ) -> Result<Self, ManagerError> {
        let stored = if let Some(public) = server_public_key {
            let bytes =
                crate::decode_hex::<32>(public.as_bytes()).ok_or(ManagerError::InvalidServerKey)?;
            ed25519_dalek::VerifyingKey::from_bytes(&bytes)
                .map_err(|_| ManagerError::InvalidServerKey)?;
            storage
                .load()
                .map_err(|_| ManagerError::Storage)?
                .map(|bytes| {
                    let bytes = Zeroizing::new(bytes);
                    if bytes.len() > MAX_RECORD_BYTES {
                        return Err(ManagerError::InvalidRecord);
                    }
                    let state: StoredState =
                        serde_json::from_slice(&bytes).map_err(|_| ManagerError::InvalidRecord)?;
                    if state.schema_version != 1 {
                        return Err(ManagerError::InvalidRecord);
                    }
                    Ok(state)
                })
                .transpose()?
        } else {
            None
        };
        Ok(Self {
            storage,
            transport,
            server_public_key: server_public_key.map(str::to_owned),
            app_version: app_version.into(),
            stored,
            persistence_pending: false,
        })
    }

    /// Ağa erişmeden değerlendirir ve artan zaman üst sınırını kalıcılaştırır.
    /// Kaydetme başarısızsa geçerli lisans sonucu yerine depo hatası döner.
    pub fn status(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        // Önceki bir yazım başarısızsa sonraki çağrı da kalıcılık sağlanmadan
        // başarı dönmez; zaman üst sınırı ve kesin ret bellekte unutulmaz.
        self.flush()?;
        let Some(public) = &self.server_public_key else {
            return Ok(LicenseState::Disabled);
        };
        let Some(stored) = &self.stored else {
            return Ok(LicenseState::Missing);
        };
        let key = InstallKey::from_secret(Zeroizing::new(stored.install_secret));
        let result = evaluate(
            stored.token.as_deref(),
            public,
            &key.public_key_hex(),
            now,
            stored.high_water,
        );
        if result.high_water != stored.high_water {
            let mut next = stored.clone();
            next.high_water = result.high_water;
            self.persist(next)?;
        }
        Ok(result.state)
    }

    /// Yeni veya mevcut kurulumu etkinleştirir; başarısızlık eski belirteci korur.
    /// Geçerli lisans varken reddedilir: üzerine yazmak sunucudaki eski koltuğu
    /// bırakılamaz hale getirirdi.
    pub fn activate(
        &mut self,
        license_key: LicenseKey,
        now: i64,
    ) -> Result<LicenseState, ManagerError> {
        if self.server_public_key.is_none() {
            return Ok(LicenseState::Disabled);
        }
        if matches!(self.status(now)?, LicenseState::Valid(_)) {
            return Err(ManagerError::AlreadyActive);
        }
        if self.stored.is_none() {
            let key = InstallKey::generate().map_err(|_| ManagerError::RandomUnavailable)?;
            self.persist(StoredState {
                schema_version: 1,
                install_secret: *key.to_secret(),
                token: None,
                high_water: i64::MIN,
            })?;
        }
        let stored = self.stored.as_ref().ok_or(ManagerError::InvalidRecord)?;
        let key = InstallKey::from_secret(Zeroizing::new(stored.install_secret));
        let request = ActivateRequest::new(license_key, &self.app_version, now, &key);
        let response = self.send("/v1/activate", &request)?;
        self.accept_token(response, now, None)
    }

    /// Süresi dolmuş belirteç de yenilenebilir. Ağ/5xx/429 hataları belirteci korur.
    ///
    /// 403 (iptal/süre bitimi) veya 404 (kurulum/lisans yok) kesin olarak öğrenilince
    /// belirteç silinir; anahtar ve zaman üst sınırı korunur. ADR 0016'daki çevrimdışı
    /// tolerans, bu ret öğrenilene kadarki bağlantısız kullanımı kapsar.
    pub fn refresh(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        if self.server_public_key.is_none() {
            return Ok(LicenseState::Disabled);
        }
        self.status(now)?;
        let (key, license_id) = self.identity()?;
        let request = RefreshRequest::new(&license_id, now, &key);
        let response = self.send("/v1/refresh", &request)?;
        if matches!(response.status, 403 | 404) {
            self.clear_token()?;
            return Err(ManagerError::Http(response.status));
        }
        self.accept_token(response, now, Some(&license_id))
    }

    /// Koltuğu bırakır. 204 ve zaten bırakılmış 404 idempotent başarıdır; 403 de
    /// yerel belirteci siler fakat sunucu reddini hata olarak döndürür. Ağ hatasında
    /// belirteç korunur. Kimlik ve saat üst sınırı yeniden etkinleştirme için kalır.
    pub fn deactivate(&mut self, now: i64) -> Result<LicenseState, ManagerError> {
        if self.server_public_key.is_none() {
            return Ok(LicenseState::Disabled);
        }
        if self.status(now)? == LicenseState::Missing {
            return Ok(LicenseState::Missing);
        }
        let (key, license_id) = self.identity()?;
        let request = DeactivateRequest::new(license_id, now, &key);
        let response = self.send("/v1/deactivate", &request)?;
        match response.status {
            204 | 404 => {
                self.clear_token()?;
                Ok(LicenseState::Missing)
            }
            403 => {
                self.clear_token()?;
                Err(ManagerError::Http(403))
            }
            200..=299 => Err(ManagerError::InvalidResponse),
            code => Err(ManagerError::Http(code)),
        }
    }

    fn identity(&self) -> Result<(InstallKey, String), ManagerError> {
        let stored = self.stored.as_ref().ok_or(ManagerError::Missing)?;
        let public = self
            .server_public_key
            .as_deref()
            .ok_or(ManagerError::Missing)?;
        let token = stored.token.as_deref().ok_or(ManagerError::Missing)?;
        let claims = verify_license(token, public)
            .map_err(|_| ManagerError::TokenRejected(LicenseState::Invalid))?;
        let key = InstallKey::from_secret(Zeroizing::new(stored.install_secret));
        if claims.install_public_key != key.public_key_hex() {
            return Err(ManagerError::TokenRejected(LicenseState::WrongInstall));
        }
        Ok((key, claims.license_id))
    }

    fn send<R: Serialize>(
        &mut self,
        path: &str,
        request: &R,
    ) -> Result<TransportResponse, ManagerError> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(request).map_err(|_| ManagerError::InvalidResponse)?);
        self.transport
            .post(path, &bytes)
            .map_err(|_| ManagerError::Transport)
    }

    fn accept_token(
        &mut self,
        response: TransportResponse,
        now: i64,
        license_id: Option<&str>,
    ) -> Result<LicenseState, ManagerError> {
        if response.status != 200 {
            return Err(if (200..300).contains(&response.status) {
                ManagerError::InvalidResponse
            } else {
                ManagerError::Http(response.status)
            });
        }
        if response.body.len() > MAX_RECORD_BYTES {
            return Err(ManagerError::InvalidResponse);
        }
        let response: TokenResponse =
            serde_json::from_slice(&response.body).map_err(|_| ManagerError::InvalidResponse)?;
        let public = self
            .server_public_key
            .as_deref()
            .ok_or(ManagerError::InvalidServerKey)?;
        let stored = self.stored.as_ref().ok_or(ManagerError::InvalidRecord)?;
        let key = InstallKey::from_secret(Zeroizing::new(stored.install_secret));
        // Sunucu isteğin zaman damgasını kendi saatine göre denetleyip imzaladığı için taze
        // bir belirteç saat üst sınırını yeniden kurar. Aksi halde saati bir kez yanlışlıkla
        // ileri giden bilgisayar, saat düzeltildikten sonra da kalıcı olarak reddedilirdi.
        let high_water = match verify_license(&response.token, public) {
            Ok(claims) if claims.issued_at.abs_diff(now) <= FRESH_SECONDS => i64::MIN,
            _ => stored.high_water,
        };
        let result = evaluate(
            Some(&response.token),
            public,
            &key.public_key_hex(),
            now,
            high_water,
        );
        let LicenseState::Valid(claims) = &result.state else {
            return Err(ManagerError::TokenRejected(result.state));
        };
        if license_id.is_some_and(|id| id != claims.license_id) {
            return Err(ManagerError::InvalidResponse);
        }
        let mut next = stored.clone();
        next.token.zeroize();
        next.token = Some(response.token.clone());
        next.high_water = result.high_water;
        self.persist(next)?;
        Ok(result.state)
    }

    fn clear_token(&mut self) -> Result<(), ManagerError> {
        if let Some(stored) = &self.stored {
            let mut next = stored.clone();
            next.token.zeroize();
            next.token = None;
            self.persist(next)?;
        }
        Ok(())
    }

    fn persist(&mut self, next: StoredState) -> Result<(), ManagerError> {
        self.stored = Some(next);
        self.persistence_pending = true;
        self.flush()
    }

    fn flush(&mut self) -> Result<(), ManagerError> {
        if !self.persistence_pending {
            return Ok(());
        }
        let next = self.stored.as_ref().ok_or(ManagerError::InvalidRecord)?;
        let bytes =
            Zeroizing::new(serde_json::to_vec(next).map_err(|_| ManagerError::InvalidRecord)?);
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(ManagerError::InvalidRecord);
        }
        self.storage
            .save(&bytes)
            .map_err(|_| ManagerError::Storage)?;
        self.persistence_pending = false;
        Ok(())
    }
}
