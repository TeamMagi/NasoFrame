//! Servis düzeyinde, sentetik verili testler.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};

use naso_store::UserStore;
use tempfile::TempDir;

use crate::{AuthError, AuthService, Clock, Permission, Role, Secret, totp};

const KEY: [u8; 32] = [7; 32];
// 30 saniyelik bir TOTP adımının başına denk gelir.
const START: i64 = 1_800_000_000;
const ADMIN: &str = "yonetici";
const PASSWORD: &str = "sentetik-parola-1";
const WRONG: &str = "sentetik-parola-2";

#[derive(Clone)]
struct TestClock(Arc<AtomicI64>);

impl TestClock {
    fn set(&self, now: i64) {
        self.0.store(now, Ordering::SeqCst);
    }

    fn advance(&self, seconds: i64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

// Alan sırası önemli: depo, dizininden önce kapanmalı.
struct Fixture {
    service: AuthService<TestClock>,
    clock: TestClock,
    dir: TempDir,
}

fn open(dir: &TempDir, clock: &TestClock) -> AuthService<TestClock> {
    let store = UserStore::open_with_key(dir.path(), &KEY).unwrap();
    AuthService::with_clock(store, clock.clone()).unwrap()
}

fn empty() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock(Arc::new(AtomicI64::new(START)));
    let service = open(&dir, &clock);
    Fixture {
        service,
        clock,
        dir,
    }
}

/// İlk yöneticisi kurulmuş servis ve yöneticinin oturum belirteci.
fn fixture() -> (Fixture, Secret) {
    let mut f = empty();
    f.service
        .setup(ADMIN, "Sentetik Yönetici", PASSWORD)
        .unwrap();
    let token = f.service.login(ADMIN, PASSWORD, None).unwrap();
    (f, token)
}

fn assert_unauthorized<T: std::fmt::Debug>(result: Result<T, AuthError>) {
    assert!(matches!(result, Err(AuthError::Unauthorized)), "{result:?}");
}

fn assert_forbidden<T: std::fmt::Debug>(result: Result<T, AuthError>) {
    assert!(matches!(result, Err(AuthError::Forbidden)), "{result:?}");
}

fn assert_factor_required<T: std::fmt::Debug>(result: Result<T, AuthError>) {
    assert!(
        matches!(result, Err(AuthError::SecondFactorRequired)),
        "{result:?}"
    );
}

fn assert_last_admin<T: std::fmt::Debug>(result: Result<T, AuthError>) {
    assert!(matches!(result, Err(AuthError::LastAdmin)), "{result:?}");
}

fn code_at(secret: &[u8], now: i64) -> String {
    totp::code(secret, u64::try_from(now).unwrap() / 30, 6).unwrap()
}

/// Penceredeki hiçbir koda uymayan altı hane.
fn wrong_code(secret: &[u8], now: i64) -> String {
    (0..)
        .map(|number| format!("{number:06}"))
        .find(|candidate| {
            [-30, 0, 30]
                .iter()
                .all(|offset| *candidate != code_at(secret, now + offset))
        })
        .unwrap()
}

/// Oturum sahibi için 2FA açar; ham sırrı ve kurtarma kodlarını döndürür.
/// Onayda kullanılan adım yeniden kabul edilmediği için saati bir adım ilerletir.
fn enable_totp(f: &mut Fixture, token: &Secret) -> (Vec<u8>, Vec<Secret>) {
    let setup = f.service.begin_totp(token.expose(), PASSWORD).unwrap();
    let secret = data_encoding::BASE32_NOPAD
        .decode(setup.secret.expose().as_bytes())
        .unwrap();
    let codes = f
        .service
        .confirm_totp(token.expose(), &code_at(&secret, f.clock.now()))
        .unwrap();
    f.clock.advance(30);
    (secret, codes)
}

#[test]
fn permissions_follow_the_adr_table() {
    use Permission::*;
    for permission in [ManageUsers, ManageLicense, ManageDevices, ViewAudit] {
        assert!(Role::Admin.allows(permission));
        assert!(!Role::Doctor.allows(permission));
        assert!(!Role::Assistant.allows(permission));
    }
    for permission in [DeleteJob, DeleteUpload, DeletePatient, ExportPatient] {
        assert!(Role::Admin.allows(permission));
        assert!(Role::Doctor.allows(permission));
        assert!(!Role::Assistant.allows(permission));
    }
    for permission in [CreateJob, ViewJob, CancelJob, ViewPatient, ManagePatient] {
        for role in [Role::Admin, Role::Doctor, Role::Assistant] {
            assert!(role.allows(permission));
        }
    }
    for role in [Role::Admin, Role::Doctor, Role::Assistant] {
        assert_eq!(Role::parse(role.as_str()), Some(role));
    }
    assert_eq!(Role::parse("root"), None);
}

#[test]
fn service_can_be_shared_behind_a_lock() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AuthService>();
}

#[test]
fn setup_creates_only_the_first_admin() {
    let mut f = empty();
    assert!(f.service.is_setup_mode().unwrap());
    assert_unauthorized(f.service.login(ADMIN, PASSWORD, None));
    let long_name = "a".repeat(129);
    let long_username = "a".repeat(65);
    for (username, display_name, password) in [
        (ADMIN, "Ad", "dokuz-kar"),
        (ADMIN, "   ", PASSWORD),
        (ADMIN, "Ad\nSoyad", PASSWORD),
        (ADMIN, long_name.as_str(), PASSWORD),
        ("   ", "Ad", PASSWORD),
        (long_username.as_str(), "Ad", PASSWORD),
    ] {
        let result = f.service.setup(username, display_name, password);
        assert!(matches!(result, Err(AuthError::InvalidInput)), "{result:?}");
    }
    assert!(f.service.is_setup_mode().unwrap());

    let admin = f
        .service
        .setup("  YONETICI ", "  Sentetik Yönetici ", PASSWORD)
        .unwrap();
    assert_eq!(admin.username, ADMIN);
    assert_eq!(admin.display_name, "Sentetik Yönetici");
    assert_eq!(admin.role, Role::Admin);
    assert!(!admin.disabled && !admin.totp_enabled);
    assert!(!f.service.is_setup_mode().unwrap());
    assert!(matches!(
        f.service.setup("ikinci", "İkinci", PASSWORD),
        Err(AuthError::Conflict)
    ));
    assert_unauthorized(f.service.login("ikinci", PASSWORD, None));
    assert!(f.service.login("Yonetici", PASSWORD, None).is_ok());
}

#[test]
fn login_resolves_identity_and_failures_look_alike() {
    let (mut f, token) = fixture();
    assert_eq!(token.expose().len(), 64);
    assert_eq!(format!("{token:?}"), "Secret([gizli])");
    let user = f.service.resolve(token.expose()).unwrap();
    assert_eq!((user.username.as_str(), user.role), (ADMIN, Role::Admin));
    let second = f.service.login(ADMIN, PASSWORD, None).unwrap();
    assert_ne!(token.expose(), second.expose());

    // Bilinmeyen ad, geçersiz ad ve yanlış parola aynı hatayı verir.
    assert_unauthorized(f.service.login("yok", PASSWORD, None));
    assert_unauthorized(f.service.login("", PASSWORD, None));
    assert_eq!(f.service.record(ADMIN).failed_attempts, 0);
    assert_unauthorized(f.service.login(ADMIN, WRONG, None));
    assert_eq!(f.service.record(ADMIN).failed_attempts, 1);

    f.service.logout(token.expose());
    f.service.logout("bilinmeyen-belirtec");
    assert_unauthorized(f.service.resolve(token.expose()));
    assert_unauthorized(f.service.resolve(""));
    assert!(f.service.resolve(second.expose()).is_ok());
}

#[test]
fn device_session_matches_only_its_device() {
    let (mut f, _) = fixture();
    let token = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, Some("D1"))
        .unwrap();
    assert!(
        f.service
            .session_matches_device(token.expose(), Some("D1"))
            .is_ok()
    );
    assert_unauthorized(f.service.session_matches_device(token.expose(), Some("D2")));
    assert_unauthorized(f.service.session_matches_device(token.expose(), None));
    // Reddedilen bağlam oturumu düşürmez; çözümleme cihazı ayrıca denetlemez.
    assert!(f.service.resolve(token.expose()).is_ok());
    assert!(
        f.service
            .authorize(token.expose(), Permission::ManageUsers)
            .is_ok()
    );
    f.service.logout(token.expose());
    assert_unauthorized(f.service.session_matches_device(token.expose(), Some("D1")));
}

#[test]
fn unbound_session_matches_only_loopback() {
    let (mut f, token) = fixture();
    assert!(
        f.service
            .session_matches_device(token.expose(), None)
            .is_ok()
    );
    assert_unauthorized(f.service.session_matches_device(token.expose(), Some("D1")));
    let explicit = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, None)
        .unwrap();
    assert!(
        f.service
            .session_matches_device(explicit.expose(), None)
            .is_ok()
    );
}

#[test]
fn dropping_device_sessions_preserves_other_contexts() {
    let (mut f, unbound) = fixture();
    let first = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, Some("D1"))
        .unwrap();
    let second = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, Some("D1"))
        .unwrap();
    let other = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, Some("D2"))
        .unwrap();

    f.service.drop_device_sessions("bilinmeyen-cihaz");
    assert_eq!(f.service.session_count(), 4);
    f.service.drop_device_sessions("D1");
    assert_eq!(f.service.session_count(), 2);
    assert_unauthorized(f.service.resolve(first.expose()));
    assert_unauthorized(f.service.resolve(second.expose()));
    assert!(f.service.resolve(other.expose()).is_ok());
    assert!(f.service.resolve(unbound.expose()).is_ok());
    assert!(
        f.service
            .session_matches_device(other.expose(), Some("D2"))
            .is_ok()
    );
    assert!(
        f.service
            .session_matches_device(unbound.expose(), None)
            .is_ok()
    );
}

#[test]
fn device_check_prunes_expired_sessions_without_refreshing_idle_time() {
    let (mut f, _) = fixture();
    let token = f
        .service
        .login_for_device(ADMIN, PASSWORD, None, Some("D1"))
        .unwrap();
    f.clock.advance(899);
    assert!(
        f.service
            .session_matches_device(token.expose(), Some("D1"))
            .is_ok()
    );
    f.clock.advance(1);
    assert_unauthorized(f.service.session_matches_device(token.expose(), Some("D1")));
    assert_eq!(f.service.session_count(), 0);
    assert_unauthorized(f.service.resolve(token.expose()));
}

#[test]
fn device_login_requires_second_factor_before_creating_a_session() {
    let (mut f, token) = fixture();
    let (_, codes) = enable_totp(&mut f, &token);
    assert_eq!(f.service.session_count(), 0);
    for missing in [None, Some("")] {
        assert_factor_required(
            f.service
                .login_for_device(ADMIN, PASSWORD, missing, Some("D1")),
        );
        assert_eq!(f.service.session_count(), 0);
    }
    let token = f
        .service
        .login_for_device(ADMIN, PASSWORD, Some(codes[0].expose()), Some("D1"))
        .unwrap();
    assert_eq!(f.service.session_count(), 1);
    assert!(
        f.service
            .session_matches_device(token.expose(), Some("D1"))
            .is_ok()
    );
}

#[test]
fn device_check_rejects_unknown_tokens() {
    let (mut f, _) = fixture();
    for token in ["", "bilinmeyen-belirtec"] {
        for device in [None, Some("D1")] {
            assert_unauthorized(f.service.session_matches_device(token, device));
        }
    }
}

fn fail_login(f: &mut Fixture) {
    assert_unauthorized(f.service.login(ADMIN, WRONG, None));
}

#[test]
fn lockout_doubles_from_one_to_fifteen_minutes() {
    let (mut f, _) = fixture();
    // Dört hata kilitlemez; başarılı giriş sayacı sıfırlar.
    for _ in 0..4 {
        fail_login(&mut f);
    }
    assert!(f.service.login(ADMIN, PASSWORD, None).is_ok());
    assert_eq!(f.service.record(ADMIN).failed_attempts, 0);
    for _ in 0..4 {
        fail_login(&mut f);
    }

    for seconds in [60, 120, 240, 480, 900, 900] {
        // İlk turda beşinci, sonraki turlarda tek hata kilitler.
        fail_login(&mut f);
        assert_eq!(f.service.record(ADMIN).lock_until, f.clock.now() + seconds);
        f.clock.advance(seconds - 1);
        // Kilitliyken doğru parola da reddedilir ve sayaç ilerlemez.
        let attempts = f.service.record(ADMIN).failed_attempts;
        assert_unauthorized(f.service.login(ADMIN, PASSWORD, None));
        fail_login(&mut f);
        assert_eq!(f.service.record(ADMIN).failed_attempts, attempts);
        f.clock.advance(1);
    }

    assert!(f.service.login(ADMIN, PASSWORD, None).is_ok());
    let record = f.service.record(ADMIN);
    assert_eq!(
        (record.failed_attempts, record.lock_level, record.lock_until),
        (0, 0, 0)
    );
}

#[test]
fn lock_survives_restart_and_is_capped_after_clock_rollback() {
    let (f, _) = fixture();
    let Fixture {
        mut service,
        clock,
        dir,
    } = f;
    // Yanlış (ileri) tarihte konan kilit.
    clock.set(START + 400 * 86_400);
    for _ in 0..5 {
        assert_unauthorized(service.login(ADMIN, WRONG, None));
    }
    drop(service);
    let mut service = open(&dir, &clock);
    assert_unauthorized(service.login(ADMIN, PASSWORD, None));
    // Saat düzeltilince kalan süre en uzun kilide kısalır.
    clock.set(START);
    assert_unauthorized(service.login(ADMIN, PASSWORD, None));
    clock.advance(899);
    assert_unauthorized(service.login(ADMIN, PASSWORD, None));
    clock.advance(1);
    assert!(service.login(ADMIN, PASSWORD, None).is_ok());
}

#[test]
fn sessions_expire_when_idle_or_after_twelve_hours() {
    let (mut f, token) = fixture();
    // Her kullanım boşta kalma süresini yeniler.
    for _ in 0..3 {
        f.clock.advance(899);
        assert!(f.service.resolve(token.expose()).is_ok());
    }
    f.clock.advance(900);
    assert_unauthorized(f.service.resolve(token.expose()));

    // Sürekli kullanılan oturum da 12 saatte biter (48 * 899 + 47 = 43199).
    let token = f.service.login(ADMIN, PASSWORD, None).unwrap();
    for _ in 0..48 {
        f.clock.advance(899);
        assert!(f.service.resolve(token.expose()).is_ok());
    }
    f.clock.advance(47);
    assert!(f.service.resolve(token.expose()).is_ok());
    f.clock.advance(1);
    assert_unauthorized(f.service.resolve(token.expose()));

    // Geri giden saat oturumu geçersiz kılar; negatif saat hiç kullanılmaz.
    let token = f.service.login(ADMIN, PASSWORD, None).unwrap();
    f.clock.advance(-1);
    assert_unauthorized(f.service.resolve(token.expose()));
    f.clock.set(-1);
    assert!(matches!(
        f.service.login(ADMIN, PASSWORD, None),
        Err(AuthError::Crypto)
    ));
}

#[test]
fn password_change_drops_every_session_of_the_user() {
    let (mut f, admin) = fixture();
    let new_password = "yeni-sentetik-parola";
    f.service
        .create_user(
            admin.expose(),
            "asistan",
            "Asistan",
            Role::Assistant,
            PASSWORD,
        )
        .unwrap();
    let first = f.service.login("asistan", PASSWORD, None).unwrap();
    let second = f.service.login("asistan", PASSWORD, None).unwrap();
    assert_unauthorized(
        f.service
            .change_password(first.expose(), WRONG, new_password),
    );
    assert!(matches!(
        f.service.change_password(first.expose(), PASSWORD, "kisa"),
        Err(AuthError::InvalidInput)
    ));
    assert!(f.service.resolve(second.expose()).is_ok());

    f.service
        .change_password(first.expose(), PASSWORD, new_password)
        .unwrap();
    assert_unauthorized(f.service.resolve(first.expose()));
    assert_unauthorized(f.service.resolve(second.expose()));
    // Başkasının oturumu etkilenmez.
    assert!(f.service.resolve(admin.expose()).is_ok());
    assert_unauthorized(f.service.login("asistan", PASSWORD, None));
    assert!(f.service.login("asistan", new_password, None).is_ok());
}

#[test]
fn disabling_changing_role_and_deleting_drop_sessions() {
    let (mut f, admin) = fixture();
    let admin = admin.expose();
    let user = f
        .service
        .create_user(admin, "hekim", "Hekim", Role::Doctor, PASSWORD)
        .unwrap();
    assert!(matches!(
        f.service
            .create_user(admin, " HEKIM", "Başka", Role::Doctor, PASSWORD),
        Err(AuthError::Conflict)
    ));

    let token = f.service.login("hekim", PASSWORD, None).unwrap();
    let updated = f
        .service
        .update_user(admin, &user.id, Role::Doctor, true)
        .unwrap();
    assert!(updated.disabled);
    assert_unauthorized(f.service.resolve(token.expose()));
    assert_unauthorized(f.service.login("hekim", PASSWORD, None));
    assert_unauthorized(f.service.login("hekim", WRONG, None));
    // Devre dışı hesaba yapılan denemeler kilit sayacını ilerletmez.
    assert_eq!(f.service.record("hekim").failed_attempts, 0);

    f.service
        .update_user(admin, &user.id, Role::Doctor, false)
        .unwrap();
    let token = f.service.login("hekim", PASSWORD, None).unwrap();
    f.service
        .update_user(admin, &user.id, Role::Assistant, false)
        .unwrap();
    assert_unauthorized(f.service.resolve(token.expose()));

    let token = f.service.login("hekim", PASSWORD, None).unwrap();
    assert_eq!(
        f.service.resolve(token.expose()).unwrap().role,
        Role::Assistant
    );
    f.service.delete_user(admin, &user.id).unwrap();
    assert_unauthorized(f.service.resolve(token.expose()));
    assert_unauthorized(f.service.login("hekim", PASSWORD, None));
    assert!(matches!(
        f.service.delete_user(admin, &user.id),
        Err(AuthError::NotFound)
    ));
    assert!(matches!(
        f.service.update_user(admin, &user.id, Role::Doctor, false),
        Err(AuthError::NotFound)
    ));
    assert!(matches!(
        f.service.reset_totp(admin, &user.id),
        Err(AuthError::NotFound)
    ));
    assert_eq!(f.service.list_users(admin).unwrap().len(), 1);
}

#[test]
fn only_admins_manage_users() {
    let (mut f, admin) = fixture();
    let admin_id = f.service.resolve(admin.expose()).unwrap().id;
    for (name, role) in [("hekim", Role::Doctor), ("asistan", Role::Assistant)] {
        f.service
            .create_user(admin.expose(), name, "Sentetik", role, PASSWORD)
            .unwrap();
        let token = f.service.login(name, PASSWORD, None).unwrap();
        let token = token.expose();
        assert_forbidden(f.service.list_users(token));
        assert_forbidden(
            f.service
                .create_user(token, "yeni", "Yeni", Role::Admin, PASSWORD),
        );
        assert_forbidden(
            f.service
                .update_user(token, &admin_id, Role::Assistant, true),
        );
        assert_forbidden(f.service.delete_user(token, &admin_id));
        assert_forbidden(f.service.reset_totp(token, &admin_id));
        assert_forbidden(f.service.reset_password(token, &admin_id, PASSWORD));
        assert_forbidden(f.service.authorize(token, Permission::ManageDevices));
        assert!(f.service.authorize(token, Permission::CreateJob).is_ok());
        let delete = f.service.authorize(token, Permission::DeleteJob);
        assert_eq!(delete.is_ok(), role == Role::Doctor);
    }
    assert_unauthorized(f.service.list_users("bilinmeyen"));
    assert_eq!(f.service.list_users(admin.expose()).unwrap().len(), 3);
}

#[test]
fn last_active_admin_is_protected() {
    let (mut f, admin) = fixture();
    let admin = admin.expose();
    let first = f.service.resolve(admin).unwrap().id;
    assert_last_admin(f.service.update_user(admin, &first, Role::Doctor, false));
    assert_last_admin(f.service.update_user(admin, &first, Role::Admin, true));
    assert_last_admin(f.service.delete_user(admin, &first));
    // Reddedilen işlem oturumu ve kaydı değiştirmez.
    assert_eq!(f.service.resolve(admin).unwrap().role, Role::Admin);

    // Devre dışı yönetici sayılmaz ve serbestçe düşürülebilir.
    let second = f
        .service
        .create_user(admin, "ikinci", "İkinci", Role::Admin, PASSWORD)
        .unwrap()
        .id;
    f.service
        .update_user(admin, &second, Role::Admin, true)
        .unwrap();
    assert_last_admin(f.service.delete_user(admin, &first));
    f.service
        .update_user(admin, &second, Role::Doctor, true)
        .unwrap();
    f.service
        .update_user(admin, &second, Role::Admin, false)
        .unwrap();

    // İki etkin yönetici varken biri silinebilir; kalan yine korunur.
    f.service.delete_user(admin, &first).unwrap();
    assert_unauthorized(f.service.resolve(admin));
    let token = f.service.login("ikinci", PASSWORD, None).unwrap();
    assert_last_admin(f.service.delete_user(token.expose(), &second));
}

#[test]
fn totp_enrolment_needs_password_and_a_valid_code() {
    let (mut f, token) = fixture();
    assert_unauthorized(f.service.begin_totp(token.expose(), WRONG));
    assert!(matches!(
        f.service.confirm_totp(token.expose(), "000000"),
        Err(AuthError::Conflict)
    ));

    let setup = f.service.begin_totp(token.expose(), PASSWORD).unwrap();
    let encoded = setup.secret.expose();
    let secret = data_encoding::BASE32_NOPAD
        .decode(encoded.as_bytes())
        .unwrap();
    assert_eq!(secret.len(), 20);
    assert_eq!(
        setup.uri.expose(),
        format!(
            "otpauth://totp/NasoFrame:{ADMIN}?secret={encoded}&issuer=NasoFrame&algorithm=SHA1&digits=6&period=30"
        )
    );
    assert!(!format!("{setup:?}").contains(encoded));
    // Onaylanmamış kurulum girişte istenmez.
    assert!(f.service.login(ADMIN, PASSWORD, None).is_ok());
    assert_unauthorized(
        f.service
            .confirm_totp(token.expose(), &wrong_code(&secret, START)),
    );
    assert!(!f.service.resolve(token.expose()).unwrap().totp_enabled);
    // Bekleyen sır beş dakika sonra düşer.
    f.clock.advance(300);
    assert!(matches!(
        f.service
            .confirm_totp(token.expose(), &code_at(&secret, START + 300)),
        Err(AuthError::Conflict)
    ));

    let (secret, codes) = enable_totp(&mut f, &token);
    let unique: HashSet<&str> = codes.iter().map(Secret::expose).collect();
    assert_eq!((codes.len(), unique.len()), (8, 8));
    assert!(unique.iter().all(|code| code.len() == 32));
    // Onay tüm oturumları düşürür.
    assert_unauthorized(f.service.resolve(token.expose()));
    let code = code_at(&secret, f.clock.now());
    let token = f.service.login(ADMIN, PASSWORD, Some(&code)).unwrap();
    assert!(f.service.resolve(token.expose()).unwrap().totp_enabled);
    assert!(matches!(
        f.service.begin_totp(token.expose(), PASSWORD),
        Err(AuthError::Conflict)
    ));
}

#[test]
fn totp_codes_are_windowed_and_never_reused() {
    let (mut f, token) = fixture();
    let (secret, _) = enable_totp(&mut f, &token);
    let now = f.clock.now();
    let confirmed = code_at(&secret, now - 30);
    let too_far = code_at(&secret, now + 60);
    let next = code_at(&secret, now + 30);
    let login = |f: &mut Fixture, code: Option<&str>| f.service.login(ADMIN, PASSWORD, code);

    // Eksik kod istenir; yanlış, onayda kullanılmış ve pencere dışı kod reddedilir.
    assert_factor_required(login(&mut f, None));
    assert_unauthorized(login(&mut f, Some(&wrong_code(&secret, now))));
    assert_unauthorized(login(&mut f, Some(&confirmed)));
    assert_unauthorized(login(&mut f, Some(&too_far)));
    // Bir sonraki adım kabul edilir; ardından o ve daha eskisi geçmez.
    assert!(login(&mut f, Some(&next)).is_ok());
    assert_unauthorized(login(&mut f, Some(&next)));
    assert_unauthorized(login(&mut f, Some(&code_at(&secret, now))));
    // Kullanılmamış bir önceki adım hâlâ geçerlidir.
    f.clock.advance(90);
    assert_unauthorized(login(&mut f, Some(&next)));
    assert!(login(&mut f, Some(&too_far)).is_ok());
}

#[test]
fn recovery_codes_work_once_and_totp_can_be_disabled() {
    let (mut f, token) = fixture();
    let (_, codes) = enable_totp(&mut f, &token);
    let first = codes[0].expose();
    let second = codes[1].expose();
    let token = f.service.login(ADMIN, PASSWORD, Some(first)).unwrap();
    assert_eq!(f.service.record(ADMIN).recovery_hashes.len(), 7);
    assert_unauthorized(f.service.login(ADMIN, PASSWORD, Some(first)));
    // Yanlış parola kurtarma kodunu tüketmez.
    assert_unauthorized(f.service.login(ADMIN, WRONG, Some(second)));
    assert_eq!(f.service.record(ADMIN).recovery_hashes.len(), 7);

    // Kapatma hem parola hem ikinci etken ister.
    assert_unauthorized(f.service.disable_totp(token.expose(), PASSWORD, first));
    assert_unauthorized(f.service.disable_totp(token.expose(), WRONG, second));
    f.service
        .disable_totp(token.expose(), PASSWORD, second)
        .unwrap();
    assert_unauthorized(f.service.resolve(token.expose()));
    let record = f.service.record(ADMIN);
    assert!(!record.totp_enabled && record.totp_secret.is_none());
    assert!(record.recovery_hashes.is_empty());

    let token = f.service.login(ADMIN, PASSWORD, None).unwrap();
    assert!(matches!(
        f.service.disable_totp(token.expose(), PASSWORD, ""),
        Err(AuthError::Conflict)
    ));
    assert!(f.service.resolve(token.expose()).is_ok());
}

#[test]
fn admin_resets_only_another_users_second_factor() {
    let (mut f, admin) = fixture();
    let admin = admin.expose();
    let admin_id = f.service.resolve(admin).unwrap().id;
    let doctor = f
        .service
        .create_user(admin, "hekim", "Hekim", Role::Doctor, PASSWORD)
        .unwrap();
    let token = f.service.login("hekim", PASSWORD, None).unwrap();
    let (secret, _) = enable_totp(&mut f, &token);
    let code = code_at(&secret, f.clock.now());
    let token = f.service.login("hekim", PASSWORD, Some(&code)).unwrap();

    assert_forbidden(f.service.reset_totp(admin, &admin_id));
    f.service.reset_totp(admin, &doctor.id).unwrap();
    assert_unauthorized(f.service.resolve(token.expose()));
    let record = f.service.record("hekim");
    assert!(!record.totp_enabled && record.totp_secret.is_none());
    assert!(f.service.login("hekim", PASSWORD, None).is_ok());
}

#[test]
fn missing_second_factor_is_requested_without_counting() {
    let (mut f, token) = fixture();
    let (secret, _) = enable_totp(&mut f, &token);
    // Yanlış parola, kod verilmese de sayılan bir denemedir.
    assert_unauthorized(f.service.login(ADMIN, WRONG, None));
    assert_eq!(f.service.record(ADMIN).failed_attempts, 1);
    // Eksik kod ne sayılır ne de sayacı sıfırlar.
    for missing in [None, Some("")] {
        for _ in 0..6 {
            assert_factor_required(f.service.login(ADMIN, PASSWORD, missing));
        }
    }
    assert_eq!(f.service.record(ADMIN).failed_attempts, 1);
    // Yanlış kod hatalı denemedir; beşincisi kilitler.
    let wrong = wrong_code(&secret, f.clock.now());
    for _ in 0..4 {
        assert_unauthorized(f.service.login(ADMIN, PASSWORD, Some(&wrong)));
    }
    assert_eq!(f.service.record(ADMIN).lock_until, f.clock.now() + 60);
    // Kilitli hesap, parola doğru olsa da ikinci etken istemez.
    assert_unauthorized(f.service.login(ADMIN, PASSWORD, None));
    f.clock.advance(60);
    assert_factor_required(f.service.login(ADMIN, PASSWORD, None));
    let code = code_at(&secret, f.clock.now());
    let token = f.service.login(ADMIN, PASSWORD, Some(&code)).unwrap();
    // Kapatma da aynı kurala uyar ve oturum sürer.
    assert_factor_required(f.service.disable_totp(token.expose(), PASSWORD, ""));
    assert!(f.service.resolve(token.expose()).unwrap().totp_enabled);
}

#[test]
fn admin_resets_another_users_password_but_not_the_second_factor() {
    let (mut f, admin) = fixture();
    let admin = admin.expose();
    let admin_id = f.service.resolve(admin).unwrap().id;
    let new_password = "yeni-sentetik-parola";
    let doctor = f
        .service
        .create_user(admin, "hekim", "Hekim", Role::Doctor, PASSWORD)
        .unwrap();
    let token = f.service.login("hekim", PASSWORD, None).unwrap();
    let (secret, codes) = enable_totp(&mut f, &token);
    let code = code_at(&secret, f.clock.now());
    let token = f.service.login("hekim", PASSWORD, Some(&code)).unwrap();

    assert!(matches!(
        f.service.reset_password(admin, &admin_id, new_password),
        Err(AuthError::Conflict)
    ));
    assert!(matches!(
        f.service.reset_password(admin, &doctor.id, "kisa"),
        Err(AuthError::InvalidInput)
    ));
    assert!(matches!(
        f.service
            .reset_password(admin, &"0".repeat(32), new_password),
        Err(AuthError::NotFound)
    ));
    // Reddedilen istekler hedefin oturumuna dokunmaz.
    assert!(f.service.resolve(token.expose()).is_ok());

    for _ in 0..5 {
        assert_unauthorized(f.service.login("hekim", WRONG, None));
    }
    assert!(f.service.record("hekim").lock_until > f.clock.now());
    f.service
        .reset_password(admin, &doctor.id, new_password)
        .unwrap();
    assert_unauthorized(f.service.resolve(token.expose()));
    let record = f.service.record("hekim");
    assert_eq!(
        (record.failed_attempts, record.lock_level, record.lock_until),
        (0, 0, 0)
    );
    assert!(record.totp_enabled);
    assert_eq!(record.totp_secret.as_deref(), Some(secret.as_slice()));
    assert_eq!(record.recovery_hashes.len(), codes.len());

    // Yönetici oturumu sürer; eski parola geçmez, ikinci etken hâlâ istenir.
    assert!(f.service.resolve(admin).is_ok());
    assert_unauthorized(f.service.login("hekim", PASSWORD, None));
    assert_factor_required(f.service.login("hekim", new_password, None));
    f.clock.advance(30);
    let code = code_at(&secret, f.clock.now());
    assert!(f.service.login("hekim", new_password, Some(&code)).is_ok());

    // Devre dışı hesap ikinci etken de istemez.
    f.service
        .update_user(admin, &doctor.id, Role::Doctor, true)
        .unwrap();
    assert_unauthorized(f.service.login("hekim", new_password, None));
}

#[test]
fn turkish_i_variants_are_the_same_account() {
    let mut f = empty();
    let admin = f.service.setup("İbrahim", "İbrahim", PASSWORD).unwrap();
    assert_eq!(admin.username, "ibrahim");
    let token = f.service.login("IBRAHIM", PASSWORD, None).unwrap();
    for variant in ["ibrahim", "ıbrahim", "İBRAHİM"] {
        assert!(f.service.login(variant, PASSWORD, None).is_ok());
    }
    assert!(matches!(
        f.service
            .create_user(token.expose(), "ıbrahim", "Başka", Role::Doctor, PASSWORD),
        Err(AuthError::Conflict)
    ));
}

#[test]
fn users_and_second_factor_survive_restart_but_sessions_do_not() {
    let (mut f, token) = fixture();
    let (secret, codes) = enable_totp(&mut f, &token);
    let used = code_at(&secret, f.clock.now());
    let token = f.service.login(ADMIN, PASSWORD, Some(&used)).unwrap();
    let Fixture {
        service,
        clock,
        dir,
    } = f;
    drop(service.into_store());

    let mut service = open(&dir, &clock);
    assert!(!service.is_setup_mode().unwrap());
    assert_unauthorized(service.resolve(token.expose()));
    // Kullanılmış adım yeniden başlatmadan sonra da reddedilir.
    assert_unauthorized(service.login(ADMIN, PASSWORD, Some(&used)));
    let recovery = codes[0].expose();
    assert!(service.login(ADMIN, PASSWORD, Some(recovery)).is_ok());

    // Diskte ad, parola ve sır düz metin değildir.
    let mut disk = std::fs::read(dir.path().join("users.sqlite3")).unwrap();
    disk.extend(std::fs::read(dir.path().join("users.sqlite3-wal")).unwrap_or_default());
    for needle in [ADMIN.as_bytes(), PASSWORD.as_bytes(), secret.as_slice()] {
        assert!(!disk.windows(needle.len()).any(|window| window == needle));
    }
}
