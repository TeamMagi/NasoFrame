use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

use naso_store::{UserRecord, UserStore, normalize_username};
use zeroize::Zeroizing;

use crate::{AuthError, Permission, Role, Secret, TotpSetup, User, password, totp};

/// En uzun parola kilidi, saniye (ADR 0016: 15 dakika).
const MAX_LOCK_SECONDS: i64 = 900;

/// Testlerde denetlenebilen Unix saniyesi kaynağı.
pub trait Clock: Send + Sync {
    /// Güncel Unix saniyesini döndürür; negatif değer kullanılamaz.
    fn now(&self) -> i64;
}

/// İşletim sisteminin duvar saatini kullanan kaynak.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(time) => i64::try_from(time.as_secs()).unwrap_or(i64::MAX),
            Err(_) => -1,
        }
    }
}

struct Session {
    user_id: String,
    device: Option<String>,
    created_at: i64,
    last_seen: i64,
}

struct PendingTotp {
    secret: Zeroizing<Vec<u8>>,
    expires_at: i64,
}

/// Şifreli depoyu sahiplenen yerel kimlik doğrulama servisi.
///
/// Mutasyonlar `&mut self` ile sıralanır. Paylaşılan kullanımda servisin tamamı
/// tek kilit altında tutulmalıdır. Oturumlar yeniden başlatmada korunmaz.
/// Belirteç alan yöntemlerde cihaz denetimi `session_matches_device` ile ayrıca yapılır.
/// Parola isteyen işlemler Argon2 nedeniyle CPU yoğun ve bloklayıcıdır; async
/// çağıran bunları `spawn_blocking` içinde çalıştırmalıdır.
pub struct AuthService<C: Clock = SystemClock> {
    store: UserStore,
    clock: C,
    dummy_hash: Zeroizing<String>,
    sessions: HashMap<[u8; 32], Session>,
    pending: HashMap<String, PendingTotp>,
}

impl AuthService<SystemClock> {
    /// Depoyu sistem saatiyle kullanmaya başlar.
    pub fn new(store: UserStore) -> Result<Self, AuthError> {
        Self::with_clock(store, SystemClock)
    }
}

impl<C: Clock> AuthService<C> {
    /// Depoyu enjekte edilen saatle kullanır; sahte parola özeti bir kez hazırlanır.
    pub fn with_clock(store: UserStore, clock: C) -> Result<Self, AuthError> {
        let dummy = totp::random_text(32)?;
        Ok(Self {
            store,
            clock,
            dummy_hash: Zeroizing::new(password::hash(dummy.expose())?),
            sessions: HashMap::new(),
            pending: HashMap::new(),
        })
    }

    /// Depoyu geri verir; bellekteki oturum ve bekleyen sırlar bırakılır.
    pub fn into_store(self) -> UserStore {
        self.store
    }

    fn now(&self) -> Result<i64, AuthError> {
        let now = self.clock.now();
        if now < 0 {
            return Err(AuthError::Crypto);
        }
        Ok(now)
    }

    /// Henüz hiç kullanıcı oluşturulmadığını döndürür.
    pub fn is_setup_mode(&self) -> Result<bool, AuthError> {
        Ok(self.store.count()? == 0)
    }

    /// Yalnız boş depoda ilk yöneticiyi atomik olarak oluşturur.
    pub fn setup(
        &mut self,
        username: &str,
        display_name: &str,
        password: &str,
    ) -> Result<User, AuthError> {
        let record = self.make_user(username, display_name, Role::Admin, password)?;
        self.store.modify(|users| {
            if !users.is_empty() {
                return Err(AuthError::Conflict);
            }
            users.push(record.clone());
            view(&record)
        })
    }

    fn make_user(
        &self,
        username: &str,
        display_name: &str,
        role: Role,
        value: &str,
    ) -> Result<UserRecord, AuthError> {
        password::validate(value)?;
        let username = normalize_username(username).map_err(|_| AuthError::InvalidInput)?;
        let display_name = display_name.trim();
        if display_name.is_empty()
            || display_name.chars().count() > 128
            || display_name.chars().any(char::is_control)
        {
            return Err(AuthError::InvalidInput);
        }
        let now = self.now()?;
        Ok(UserRecord {
            schema_version: 1,
            id: totp::random_text(16)?.expose().to_owned(),
            username,
            display_name: display_name.to_owned(),
            role: role.as_str().to_owned(),
            password_hash: password::hash(value)?,
            totp_secret: None,
            totp_enabled: false,
            recovery_hashes: Vec::new(),
            last_totp_step: None,
            disabled: false,
            failed_attempts: 0,
            lock_until: 0,
            lock_level: 0,
            created_at: now,
            updated_at: now,
        })
    }

    /// Parola ve gerektiğinde TOTP ya da kurtarma koduyla giriş yapar.
    /// Bilinmeyen ad, kilitli/devre dışı hesap ve yanlış bilgi aynı hatayı verir.
    /// 2FA açık hesapta parola doğru ve kod verilmemişse (`None` ya da boş)
    /// [`AuthError::SecondFactorRequired`] döner; kod, parolayla birlikte
    /// yeniden gönderilir.
    /// Oturum bağsız/loopback bağlamında açılır (`device = None`).
    pub fn login(
        &mut self,
        username: &str,
        value: &str,
        factor: Option<&str>,
    ) -> Result<Secret, AuthError> {
        self.login_for_device(username, value, factor, None)
    }

    /// Parola ve gerektiğinde ikinci etkenle giriş yapıp oturumu cihaza bağlar.
    /// `None`, yalnız bağsız/loopback bağlamında kullanılabilen oturum açar.
    /// Kimlik doğrulama ve ikinci etken davranışı [`Self::login`] ile aynıdır.
    pub fn login_for_device(
        &mut self,
        username: &str,
        value: &str,
        factor: Option<&str>,
        device: Option<&str>,
    ) -> Result<Secret, AuthError> {
        let now = self.now()?;
        self.prune(now);
        let normalized = normalize_username(username).ok();
        // Rastgelelik hatası oluşursa tek kullanımlık ikinci etken tüketilmez.
        let token = totp::random_text(32)?;
        let authenticated = self
            .store
            .modify(|users| -> Result<Option<String>, AuthError> {
                let Some(user) = users
                    .iter_mut()
                    .find(|u| normalized.as_ref() == Some(&u.username))
                else {
                    let _ = password::verify(value, &self.dummy_hash)?;
                    return Ok(None);
                };
                if !authenticate(user, value, factor, now, true)? {
                    return Ok(None);
                }
                Ok(Some(user.id.clone()))
            })?;
        let user_id = authenticated.ok_or(AuthError::Unauthorized)?;
        self.sessions.insert(
            totp::digest(token.expose()),
            Session {
                user_id,
                device: device.map(str::to_owned),
                created_at: now,
                last_seen: now,
            },
        );
        Ok(token)
    }

    fn prune(&mut self, now: i64) {
        self.sessions.retain(|_, s| valid_session(s, now));
        self.pending.retain(|_, p| now < p.expires_at);
    }

    /// Süresi dolan oturumları ayıklayıp belirtecin cihaz bağlamını denetler.
    /// Bağsız oturum yalnız `None` ile eşleşir; bilinmeyen veya farklı cihaza bağlı
    /// belirteçte [`AuthError::Unauthorized`] döner. Boşta kalma süresini yenilemez
    /// ve kullanıcının varlığını ya da etkinliğini denetlemez.
    pub fn session_matches_device(
        &mut self,
        token: &str,
        device: Option<&str>,
    ) -> Result<(), AuthError> {
        let now = self.now()?;
        self.prune(now);
        let session = self
            .sessions
            .get(&totp::digest(token))
            .ok_or(AuthError::Unauthorized)?;
        if session.device.as_deref() != device {
            return Err(AuthError::Unauthorized);
        }
        Ok(())
    }

    /// Yalnız verilen cihaza bağlı oturumları sonlandırır; bağsız oturumlar kalır.
    pub fn drop_device_sessions(&mut self, device: &str) {
        self.sessions
            .retain(|_, session| session.device.as_deref() != Some(device));
    }

    /// Belirteci güncel kullanıcı ve role çözer; boşta kalma süresini yeniler.
    /// Cihaz denetimi `session_matches_device` ile ayrıca yapılır.
    pub fn resolve(&mut self, token: &str) -> Result<User, AuthError> {
        let now = self.now()?;
        self.prune(now);
        let key = totp::digest(token);
        let session = self.sessions.get(&key).ok_or(AuthError::Unauthorized)?;
        let user = self.store.get(&session.user_id)?.filter(|u| !u.disabled);
        let Some(user) = user else {
            self.sessions.remove(&key);
            return Err(AuthError::Unauthorized);
        };
        let result = view(&user)?;
        if let Some(session) = self.sessions.get_mut(&key) {
            session.last_seen = now;
        }
        Ok(result)
    }

    /// Güncel oturuma bir izin denetimi uygular.
    /// Cihaz denetimi `session_matches_device` ile ayrıca yapılır.
    pub fn authorize(&mut self, token: &str, permission: Permission) -> Result<User, AuthError> {
        let user = self.resolve(token)?;
        if !user.role.allows(permission) {
            return Err(AuthError::Forbidden);
        }
        Ok(user)
    }

    /// Verilen oturumu sonlandırır; bilinmeyen belirteçte de başarılıdır.
    /// Cihaz denetimi `session_matches_device` ile ayrıca yapılır.
    pub fn logout(&mut self, token: &str) {
        self.sessions.remove(&totp::digest(token));
    }

    fn revoke(&mut self, id: &str) {
        self.sessions.retain(|_, session| session.user_id != id);
        self.pending.remove(id);
    }

    /// Yönetici olarak gizli alan içermeyen kullanıcı listesini okur.
    pub fn list_users(&mut self, token: &str) -> Result<Vec<User>, AuthError> {
        self.authorize(token, Permission::ManageUsers)?;
        self.store.list()?.iter().map(view).collect()
    }

    /// Yönetici olarak kullanıcı oluşturur; adlar normalize edilerek benzersizdir.
    pub fn create_user(
        &mut self,
        token: &str,
        username: &str,
        display_name: &str,
        role: Role,
        password: &str,
    ) -> Result<User, AuthError> {
        self.authorize(token, Permission::ManageUsers)?;
        let record = self.make_user(username, display_name, role, password)?;
        self.store.modify(|users| {
            if users.iter().any(|u| u.username == record.username) {
                return Err(AuthError::Conflict);
            }
            users.push(record.clone());
            view(&record)
        })
    }

    /// Rol ve etkinliği yönetir; son etkin yöneticinin yetkisini korur.
    /// Kullanıcının tüm oturumları düşer (kendini güncelleyen yöneticininki de).
    pub fn update_user(
        &mut self,
        token: &str,
        id: &str,
        role: Role,
        disabled: bool,
    ) -> Result<User, AuthError> {
        self.authorize(token, Permission::ManageUsers)?;
        let now = self.now()?;
        let result = self.store.modify(|users| {
            let index = users
                .iter()
                .position(|u| u.id == id)
                .ok_or(AuthError::NotFound)?;
            if is_admin(&users[index]) && (role != Role::Admin || disabled) {
                protect_admin(users)?;
            }
            let user = &mut users[index];
            user.role = role.as_str().to_owned();
            user.disabled = disabled;
            user.updated_at = now;
            view(user)
        })?;
        self.revoke(id);
        Ok(result)
    }

    /// Kullanıcıyı siler; son etkin yöneticiyi korur.
    pub fn delete_user(&mut self, token: &str, id: &str) -> Result<(), AuthError> {
        self.authorize(token, Permission::ManageUsers)?;
        self.store.modify(|users| {
            let index = users
                .iter()
                .position(|u| u.id == id)
                .ok_or(AuthError::NotFound)?;
            if is_admin(&users[index]) {
                protect_admin(users)?;
            }
            users.remove(index);
            Ok::<_, AuthError>(())
        })?;
        self.revoke(id);
        Ok(())
    }

    /// Kendi parolasını mevcut parolayla değiştirir ve tüm oturumlarını düşürür.
    pub fn change_password(
        &mut self,
        token: &str,
        current: &str,
        new_password: &str,
    ) -> Result<(), AuthError> {
        let user = self.resolve(token)?;
        password::validate(new_password)?;
        let hash = Zeroizing::new(password::hash(new_password)?);
        let now = self.now()?;
        let changed = self.store.modify(|users| {
            let record = find_mut(users, &user.id)?;
            if !authenticate(record, current, None, now, false)? {
                return Ok::<_, AuthError>(false);
            }
            record.password_hash = hash.to_string();
            record.updated_at = now;
            Ok(true)
        })?;
        if !changed {
            return Err(AuthError::Unauthorized);
        }
        self.revoke(&user.id);
        Ok(())
    }

    /// Yönetici olarak başka kullanıcıya yeni parola belirler; hedefin oturumları
    /// düşer, kilidi ve hatalı deneme sayacı sıfırlanır, ikinci etkeni değişmez.
    /// Kendi parolası [`Self::change_password`] ile değiştirilir.
    pub fn reset_password(
        &mut self,
        token: &str,
        id: &str,
        new_password: &str,
    ) -> Result<(), AuthError> {
        let actor = self.authorize(token, Permission::ManageUsers)?;
        if actor.id == id {
            return Err(AuthError::Conflict);
        }
        password::validate(new_password)?;
        let hash = Zeroizing::new(password::hash(new_password)?);
        let now = self.now()?;
        self.store.modify(|users| {
            let record = find_mut(users, id)?;
            record.password_hash = hash.to_string();
            succeeded(record, now);
            Ok::<_, AuthError>(())
        })?;
        self.revoke(id);
        Ok(())
    }

    /// Mevcut parolayla beş dakika geçerli TOTP kurulumunu başlatır.
    /// Etkin ikinci etken önce kapatılmalıdır; sır onaydan önce kalıcılaşmaz.
    pub fn begin_totp(&mut self, token: &str, current: &str) -> Result<TotpSetup, AuthError> {
        let user = self.resolve(token)?;
        let now = self.now()?;
        let accepted = self.store.modify(|users| {
            let record = find_mut(users, &user.id)?;
            if !authenticate(record, current, None, now, false)? {
                return Ok::<_, AuthError>(false);
            }
            if record.totp_enabled {
                return Err(AuthError::Conflict);
            }
            Ok(true)
        })?;
        if !accepted {
            return Err(AuthError::Unauthorized);
        }
        let mut secret = Zeroizing::new(vec![0; 20]);
        getrandom::fill(&mut secret).map_err(|_| AuthError::Crypto)?;
        let setup = totp::setup(&secret, &user.username);
        self.pending.insert(
            user.id,
            PendingTotp {
                secret,
                expires_at: now.saturating_add(300),
            },
        );
        Ok(setup)
    }

    /// TOTP kurulumunu bir kodla onaylar; sekiz kurtarma kodunu bir kez döndürür.
    /// Başarıda çağıranınki dahil tüm oturumlar düşer.
    pub fn confirm_totp(&mut self, token: &str, code: &str) -> Result<Vec<Secret>, AuthError> {
        let user = self.resolve(token)?;
        let now = self.now()?;
        let pending = self.pending.get(&user.id).ok_or(AuthError::Conflict)?;
        let (codes, hashes) = totp::recovery_codes()?;
        let accepted = self.store.modify(|users| {
            let record = find_mut(users, &user.id)?;
            if record.disabled || locked(record, now) {
                return Ok::<_, AuthError>(false);
            }
            if record.totp_enabled {
                return Err(AuthError::Conflict);
            }
            let Some(step) = totp::verify(&pending.secret, code, now, None)? else {
                failed(record, now);
                return Ok(false);
            };
            record.totp_secret = Some(pending.secret.to_vec());
            record.totp_enabled = true;
            record.last_totp_step = Some(step);
            record.recovery_hashes = hashes;
            succeeded(record, now);
            Ok(true)
        })?;
        if !accepted {
            return Err(AuthError::Unauthorized);
        }
        self.revoke(&user.id);
        Ok(codes)
    }

    /// Mevcut parola ve ikinci etkenle TOTP'yi kapatır; oturumları düşürür.
    pub fn disable_totp(
        &mut self,
        token: &str,
        current: &str,
        factor: &str,
    ) -> Result<(), AuthError> {
        let user = self.resolve(token)?;
        let now = self.now()?;
        let accepted = self.store.modify(|users| {
            let record = find_mut(users, &user.id)?;
            if !authenticate(record, current, Some(factor), now, true)? {
                return Ok::<_, AuthError>(false);
            }
            if !record.totp_enabled {
                return Err(AuthError::Conflict);
            }
            clear_totp(record, now);
            Ok(true)
        })?;
        if !accepted {
            return Err(AuthError::Unauthorized);
        }
        self.revoke(&user.id);
        Ok(())
    }

    /// Yönetici olarak başka kullanıcının ikinci etkenini sıfırlar; hedefin
    /// oturumları düşer. Kendi ikinci etkeni [`Self::disable_totp`] ile kapatılır.
    pub fn reset_totp(&mut self, token: &str, id: &str) -> Result<(), AuthError> {
        let actor = self.authorize(token, Permission::ManageUsers)?;
        if actor.id == id {
            return Err(AuthError::Forbidden);
        }
        let now = self.now()?;
        self.store.modify(|users| {
            clear_totp(find_mut(users, id)?, now);
            Ok::<_, AuthError>(())
        })?;
        self.revoke(id);
        Ok(())
    }
}

#[cfg(test)]
impl<C: Clock> AuthService<C> {
    /// Testlerde başarısız girişin oturum açmadığını denetlemek için oturum sayısı.
    pub(crate) fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Testlerin kalıcı kaydı incelemesi için.
    pub(crate) fn record(&self, username: &str) -> UserRecord {
        self.store.find_by_username(username).unwrap().unwrap()
    }
}

fn valid_session(session: &Session, now: i64) -> bool {
    now >= session.last_seen
        && now.saturating_sub(session.last_seen) < 900
        && now.saturating_sub(session.created_at) < 43_200
}

fn view(record: &UserRecord) -> Result<User, AuthError> {
    let role = Role::parse(&record.role).ok_or(naso_store::StoreError::InvalidRecord)?;
    Ok(User {
        id: record.id.clone(),
        username: record.username.clone(),
        display_name: record.display_name.clone(),
        role,
        totp_enabled: record.totp_enabled,
        disabled: record.disabled,
    })
}

fn find_mut<'a>(users: &'a mut [UserRecord], id: &str) -> Result<&'a mut UserRecord, AuthError> {
    users
        .iter_mut()
        .find(|u| u.id == id)
        .ok_or(AuthError::NotFound)
}

fn is_admin(user: &UserRecord) -> bool {
    user.role == "admin" && !user.disabled
}

fn protect_admin(users: &[UserRecord]) -> Result<(), AuthError> {
    if users.iter().filter(|u| is_admin(u)).count() <= 1 {
        return Err(AuthError::LastAdmin);
    }
    Ok(())
}

fn failed(user: &mut UserRecord, now: i64) {
    user.failed_attempts = user.failed_attempts.saturating_add(1);
    if user.failed_attempts >= 5 {
        let seconds = 60i64
            .saturating_mul(1i64 << user.lock_level.min(4))
            .min(MAX_LOCK_SECONDS);
        user.lock_until = now.saturating_add(seconds);
        user.lock_level = user.lock_level.saturating_add(1);
    }
    user.updated_at = now;
}

fn succeeded(user: &mut UserRecord, now: i64) {
    user.failed_attempts = 0;
    user.lock_level = 0;
    user.lock_until = 0;
    user.updated_at = now;
}

// Saat geri alınırsa (ör. yanlış tarihte konan kilit) hesap en uzun süreden fazla
// kilitli kalmaz; kalan süre kayıtta kısaltılır.
fn locked(user: &mut UserRecord, now: i64) -> bool {
    user.lock_until = user.lock_until.min(now.saturating_add(MAX_LOCK_SECONDS));
    now < user.lock_until
}

fn authenticate(
    user: &mut UserRecord,
    value: &str,
    factor: Option<&str>,
    now: i64,
    require_factor: bool,
) -> Result<bool, AuthError> {
    // Kilitli ve devre dışı hesapta da aynı Argon2 çalışması yapılır.
    let password_valid = password::verify(value, &user.password_hash)?;
    if user.disabled || locked(user, now) {
        return Ok(false);
    }
    if !password_valid {
        failed(user, now);
        return Ok(false);
    }
    if require_factor && user.totp_enabled {
        let supplied = factor.unwrap_or_default();
        // Hiç kod verilmemesi deneme değildir: sayaç ne artar ne sıfırlanır.
        if supplied.is_empty() {
            return Err(AuthError::SecondFactorRequired);
        }
        let secret = user.totp_secret.as_deref().ok_or(AuthError::Crypto)?;
        if let Some(step) = totp::verify(secret, supplied, now, user.last_totp_step)? {
            user.last_totp_step = Some(step);
        } else {
            let hash = totp::recovery_hash(supplied);
            let position = user
                .recovery_hashes
                .iter()
                .position(|h| totp::constant_eq(h.as_bytes(), hash.as_bytes()));
            let Some(index) = position else {
                failed(user, now);
                return Ok(false);
            };
            user.recovery_hashes.remove(index);
        }
    }
    succeeded(user, now);
    Ok(true)
}

fn clear_totp(user: &mut UserRecord, now: i64) {
    use zeroize::Zeroize as _;
    if let Some(secret) = &mut user.totp_secret {
        secret.zeroize();
    }
    user.totp_secret = None;
    user.totp_enabled = false;
    user.recovery_hashes.zeroize();
    user.recovery_hashes.clear();
    user.last_totp_step = None;
    user.updated_at = now;
}
