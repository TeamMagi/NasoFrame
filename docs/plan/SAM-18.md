# SAM-18 — Model paketi koruması: uygulama spesifikasyonu

- Tarih: 2026-12-18. Önkoşullar: SAM-7 ve SAM-15 tamamlandı.
- Kaynak: `docs/URUN_PLANI.md` §9 / §11.3; ADR 0003, 0012, 0019; biçim örneği SER-15.
- Kabul: **Paket diskte düz okunamaz.** Bu belge uygulama planıdır; aşağıdaki dosyalar henüz değiştirilmez. Komutlar uygulayıcı tarafından WSL'de çalıştırılır.

## A. Tehdit modeli

| Tehdit | Sağlanan koruma / sınır |
|---|---|
| Kurulum veya güncelleme dizininden ONNX kopyalama | Ağırlıklar kimlik doğrulamalı şifreli dosyadır; lisans anahtarı olmadan doğrudan ONNX olarak açılamaz. Manifest ve paket kimliği gizli değildir. |
| Paket değiştirme, kırpma, parça sıralama, başka pakete taşıma | Ed25519 manifest imzası, şifreli dosya özeti ve bağlama bağlı AEAD doğrulaması reddeder. |
| Süresi dolmuş veya etkinleştirilmemiş lisans | Her çözme öncesi geçerlilik kontrolü; yerelde kayıtlı CEK tek başına yetki sağlamaz. |
| Ağ dinleme / yanıt değiştirme | TLS ve sunucunun alan ayrımlı Ed25519 imzası; tekrar ve kurulum bağlama denetimleri. |
| Bellek/GPU dökümü, debugger, yönetici/root, değiştirilmiş istemci | Engellenmez. ORT kendi bellek kopyalarını tutabilir; swap ve işletim sistemi dökümleri mutlak engellenemez. **Kesin koruma değildir.** |
| Lisans sunucusu ele geçirilmesi, yetkili kullanıcının CEK sızdırması | Bu tasarım tek başına engellemez; operasyonel anahtar koruması gerekir. Çevrimdışı iptal en geç verilmiş yetki süresi sonunda uygulanır. |

## B. Karar özeti

### B.1. Paket biçimi ve sözleşme

Paket üç dosya olarak kalır: `manifest.json`, `manifest.sig`, `<name>.onnx`. Son dosyanın uzantısı taşıma uyumluluğu içindir; `encrypted:true` iken içeriği ONNX değil aşağıdaki zarf olur. Güncelleme sunucusunun ve masaüstü indiricisinin mevcut dosya adı izin listesi korunur.

`ModelManifest` alanları değişmez; `MODEL_SCHEMA_VERSION = 1` kalır. `file.sha256` ve `size_bytes` **başlık ve etiketler dahil diskteki şifreli baytları** ifade eder; mevcut sözleşmenin anlamı aynıdır. İmza mevcut domain ile manifestin özgün baytlarına uygulanır; önce imza, sonra JSON/sözleşme, yol güvenliği, boyut/özet, başlık, lisans/anahtar, AEAD, self-contained ONNX, oturum sırası izlenir. İmzalanmamış başlıktan anahtar istenmez.

Zarf v1, tüm sayılar little-endian:

- Sabit başlık: magic `[u8;8] = b"NASOMPK1"`, format `u16=1`, algoritma `u16=1` (XChaCha20-Poly1305), parça kapasitesi `u32=65536`, açık boyut `u64`, rastgele opak `key_id:[u8;16]`, rastgele nonce öneki `[u8;16]`.
- Parça: açık parça uzunluğu `u32`, son bayrağı `u8` (0/1), şifreli veri ve 16 bayt etiket. Sayaç dosyada taşınmaz; okuyucu sıfırdan artırır. Nonce = önek || `u64` sayaç. Sayaç taşması reddedilir.
- AAD: `nasoframe/model-chunk/v1\0`, başlığın tam baytları, uzunluk önekli UTF-8 paket adı/sürümü, sayaç, açık parça uzunluğu, son bayrağı. Kodlama tek fonksiyondadır. Sondan önceki parçalar tam 64 KiB; son parça 1–65536 bayt; boş model yasak. Tam kat boyutta son dolu parça işaretlenir.
- Açık toplam boyut, hesaplanan parça sayısı, tek son işareti ve ardından kesin EOF zorunlu; ek bayt ve eksik son parça reddedilir. Dosya ve açık model üst sınırı 512 MiB; hesaplar checked arithmetic kullanır, ayırma öncesi sınırlar denetlenir.

Yeni anahtar protokolünün sır içermeyen kimlik/istek metadata tipleri `contracts/model_keys.rs` içinde ayrı `MODEL_KEYS_SCHEMA_VERSION=1` alır; model manifest sürümüyle karıştırılmaz. Sır taşıyan sarmalayıcılar `license` içinde tutulur. Yeni protokol ve dosya biçimi ADR 0020 ile belgelenir.

### B.2. Anahtar dağıtımı: iki alternatif

**Seçilen:** Her paket yayınına `getrandom` ile bağımsız 256 bit CEK ve yeni `key_id`. Lisans veya kurulum sırrından CEK türetilmez. Rust paketleyici CEK'yi yalnız bellekte üretir; yetkili sunucu aktarım kanalıyla kaydeder. Kalıcı otorite lisans sunucusudur; istemcide yalnız süreli şifreli kopya vardır. TLS taşıyıcısı mevcut ring yapılandırmasını kullanır.

**Reddedilen:** Tek anahtarı lisans sırrı/kurulum Ed25519 tohumundan SHA-256 ile türetmek. Kurulum başına farklı ciphertext gerektirir veya ortak kök sırrı istemciye taşır; bağımsız paket döndürmeyi zorlaştırır. Ed25519 anahtarı şifreleme anahtarı olarak kullanılmaz. Seçilen yöntem ek uç gerektirir fakat ortak indirilebilir paketleri korur.

`POST /v1/model-keys`: RefreshRequest düzeni + taze rastgele `request_nonce`, lisans belirteci ve en fazla 16 `PackageIdentity{name,version,key_id,cipher_sha256}`. Kurulum imzası tüm alanları, belirtecin özetini ve zaman damgasını uzunluk önekli, ayrı domain altında bağlar. Sunucu ±600 saniye, tekrar makbuzu, belirteç imzası/süresi, etkin kurulum, iptal ve paket yetkisini denetler; istemcinin gönderdiği lisans kimliğine tek başına güvenmez.

Yanıt: ayrı domain ile imzalanmış **özgün payload baytları**; lisans/kurulum kimliği, istek nonce'u, belirteç SHA-256'sı, `issued_at`, `not_after`, paket kimlikleri ve CEK'ler. İstemci yeniden JSON üretip imza doğrulamaz. `not_after <= min(expires_at, offline_until)`; yanıt eşleşmesi ve boyut sınırı doğrulanmadan kabul edilmez. Sır içeren payload, serileştirme tamponları ve anahtarlar `Zeroizing`; Debug/Display içerik döndürmez. TLS imzanın gizlilik karşılığı değildir; ikisi birlikte zorunludur.

### B.3. Lisans ve anahtar yaşam döngüsü

- Etkinleştirme: önce mevcut token doğrulanır; gerekli gömülü paketler için anahtar alınır. Anahtar alma başarısızsa etkinleştirme geri alınmaz; algılama hazır değildir ve tekrar denenebilir.
- Yenileme: token yenileme anahtar yetkisini kendiliğinden uzatmaz; yeni imzalı anahtar yanıtı alınır. Ağ hatasında eski yetki yalnız kendi süresine kadar kullanılır.
- Çevrimdışı: mevcut `evaluate` ve kalıcı saat üst sınırı kullanılır. Her yüklemede hem güncel token hem anahtar yanıtı doğrulanır. `Disabled`, `Missing`, `Expired`, `OfflineTooLong`, saat geri alma ve yanlış kurulum şifreli yüklemeyi reddeder.
- Bırakma/iptal: bırakma girişiminde yerel model yetkisi hemen temizlenir; ağ başarısızlığı bu yerel kilidi kaldırmaz. Kalıcı temizleme başarısızsa yeniden yükleme kapalı kalır. Sunucu iptali çevrimdışı istemcide anında öğrenilemez.
- Geçerlilik bitişi: yeni çözme ve yeni aşama çalıştırma engellenir; önbellekteki oturumlar bırakılır. Çalışan native çağrı zorla kesilmez; sonraki çağrıdan önce kontrol edilir. Hasta deposu anahtarı/saklama mantığı değiştirilmez.
- Döndürme: yeni CEK/key_id ve **yeni paket sürümü**, yeniden şifreleme ve imza. Eski CEK yalnız geçerli geri alma penceresi için tutulur; aynı ad/sürüm içeriği değiştirilmez. Manifest, lisans yanıtı ve CEK anahtarlarının döndürülmesi ayrı süreçlerdir.

Anahtar yanıtı mevcut `LicenseStorage` üzerinden `LicenseStore`'un atomik şifreli kaydına konur; yeni açık dosya yoktur. `StoredState` v2'ye açık göç yapılır; v1 anahtarsız açılır. En fazla 16 kayıt ve mevcut 128 KiB kayıt sınırı korunur. Anahtar kaldırmak hasta verisini veya ortak depo anahtarını silmez.

### B.4. FLAME ve dağıtım politikası

Paketleyici `--confirm-owned-model` olmadan şifrelemez; lisans alanlarında FLAME/CC-BY kökeni, boş/belirsiz bilgi veya onaysız bileşim varsa bayrak olsa bile reddeder. Manifest kimliği + açık köken beyanı, gözden geçirilmiş kendi model kimlikleri izin listesiyle eşleşmelidir. Yalnız metin eşleştirme köken kanıtı değildir; yanlış beyanı kriptografi saptayamaz. FLAME 2023 Open, şablon/topoloji ve bunların doğrudan türevleri bu hatta hiç girmez; açık geometri yolu ve EULA istisnası korunur. Üçüncü taraf gömülü modeller kendi modellerimiz sayılmaz; yeniden dağıtım/şifreleme onayı olmadan üretim paketi çıkarılmaz.

`option_env!("NASO_REQUIRE_ENCRYPTED_MODELS")`: release derlemede varsayılan `1`, yalnız açık `0` geliştirme/CI kaçışı; diğer değer yapılandırma hatası. Debug varsayılan `0`. Ortamın çalışma anında değişmesi etkisizdir. Üretim CI `1` sabitler; politika yalnız ONNX yükleyicisine uygulanır, FLAME deposuna uygulanmaz. Gömülü paketler de aynı Rust paketleyiciden geçer.

## C. İş paketleri

Sıra **1 → 2 → 3 → 4**. Aşağıdaki köke göre yollar tam dosya yollarıdır; dizin kısaltması/glob yoktur. Dosya sahipliği paketler arasında ayrıdır. Ek API'ler mevcut çağrıları korur; eski API şifreli pakette anahtarsız kaldığında açık hata verir. Her paket mevcut workspace'i derlenebilir bırakır. Tüm testler sentetik anahtar ve bellekte üretilen küçük self-contained ONNX kullanır.

### C.1. Biçim, protokol ve lisans çekirdeği

**Değişen:** `Cargo.lock`, `crates/contracts/src/lib.rs`, `crates/license/Cargo.toml`, `crates/license/src/lib.rs`, `crates/license/src/activation.rs`, `crates/license/src/manager.rs`, `docs/LISANS_KAYDI.md`.
**Yeni:** `crates/contracts/src/model_keys.rs`, `crates/license/src/model_crypto.rs`, `crates/license/src/model_keys.rs`, `crates/license/tests/model_protection.rs`, `docs/adr/0020-model-paketi-koruma.md`.

`license` yalnız `contracts` ve mevcut kripto crate'lerine bağlanır; `store` bağımlılığı eklenmez (`store → license` zaten var). `chacha20poly1305 0.11` alloc/zeroize ve `naso-contracts` eklenir; yeni dış paket yoktur. Lisans kaydında mevcut bileşenin yeni kullanımı belirtilir.

Genel API (`io`, `Zeroizing` adları ilgili standart/mevcut crate tipleridir):

```rust
pub fn seal_model(input: impl Read, output: impl Write,
    id: &PackageIdentity, key: &Zeroizing<[u8;32]>) -> Result<(), ModelCryptoError>;
pub fn open_model(envelope: &[u8], id: &PackageIdentity,
    key: &Zeroizing<[u8;32]>) -> Result<Zeroizing<Vec<u8>>, ModelCryptoError>;
pub fn sign_model_keys(payload: &[u8], key: &SigningKey) -> Vec<u8>;
pub fn verify_model_keys(payload: &[u8], sig: &[u8], keys: &TrustedKeys)
    -> Result<VerifiedModelKeys, ModelKeyError>;
// LicenseManager<S,T> yöntemleri:
pub fn model_key(&mut self, id: &PackageIdentity, now: i64)
    -> Result<ModelKeyLease, ManagerError>;
pub fn refresh_model_keys(&mut self, ids: &[PackageIdentity], now: i64)
    -> Result<(), ManagerError>;
// ModelKeyLease: CEK'yi dışarı vermeden, süre ve kimlik denetimiyle çözer.
pub fn decrypt_model(&self, envelope: &[u8], id: &PackageIdentity, now: i64)
    -> Result<Zeroizing<Vec<u8>>, ModelKeyError>;
```

Şifreleme öncesi kimlikte özet henüz yoktur; `cipher_sha256: Option<String>` yalnız üretimde `None`, dağıtım/çözmede `Some` zorunludur. AAD özet alanını içermez (döngü oluşmaz); sunucu kaydı son ciphertext özetine bağlanır. `ModelKeyLease` alanları özel; sadece doğrulanmış yönetici üretir, CEK `Zeroizing`, kimlik/süre erişimi salt okunur. Protokol istek oluşturma/doğrulama metotları InstallKey imzasını bu modüle açar; ham imzalama API'si dışa verilmez.

Hatalar: `ModelCryptoError::{Format,Limit,Authentication,Io,RandomUnavailable}`, `ModelKeyError::{Signature,Binding,Expired,Format}`, yöneticiye `ModelKeyUnavailable` ve `ModelKeyDenied`. Hata içerikleri sabittir.

Testler: `chunk_roundtrip_boundaries` (1/65535/65536/65537), `truncation_reorder_wrong_key_wrong_package_rejected` (doğrudan AEAD; son işareti/ek bayt dahil), `key_response_binding_and_replay`, `license_expiry_denies_cached_key`, `v1_record_migrates_without_keys`, `deactivate_clears_keys_even_when_transport_fails`.

Kabul: `cargo test -p naso-contracts -p naso-license`.

### C.2. Sunucu CEK kasası ve Rust üretim CLI

**Değişen:** `crates/license-server/src/lib.rs`, `crates/license-server/src/database.rs`, `crates/license-server/src/http.rs`, `crates/license-server/src/main.rs`, `crates/license-server/Cargo.toml`.
**Yeni:** `crates/license-server/src/model_vault.rs`, `crates/license-server/src/bin/naso-model-pack.rs`, `crates/license-server/tests/model_keys.rs`.

Genel API:

```rust
pub fn register_model(&self, id: &PackageIdentity,
    key: &Zeroizing<[u8;32]>) -> Result<(), Error>; // ModelVault
pub fn issue_model_keys(&self, request: &ModelKeysRequest,
    now: i64) -> Result<SignedModelKeys, Error>; // AppState
```

Kasada CEK'ler mevcut XChaCha algoritmasıyla sarılı tutulur; KEK yalnız servis yöneticisinin sağladığı bellek/pipe girdisinden alınır. SQLite'a açık CEK girmez. Kayıt kimliği değiştirilerek CEK ikamesi AEAD bağlamıyla engellenir. Yetki ve tekrar makbuzu aynı DB transaction içinde denetlenir; mevcut guard/rate-limit/yanıt sınırları yeni uçta korunur. `AppState::new` uyumlu kalır; kasa yoksa yeni uç kapalıdır.

CLI: `naso-model-pack --manifest <metadata> --input-stdin --output <yeni-dizin> --confirm-owned-model`. Düz ONNX stdin/pipe'dan gelir; araç geçici açık model veya anahtar dosyası üretmez. İmza tohumu ve KEK ayrı miras alınmış pipe'lardan gelir; argv/env/log sırrı taşımaz. Önce ciphertext üretilir, özeti manifeste yazılır, tam manifest bellekte imzalanır; CEK kasaya aktarımı başarılı olmadan yayın tamamlanmaz. Yerel kontrollü üretim sunucu kasasıyla aynı bileşeni kullanır; operatörün yetkili aktarım süreci D'dedir. Hatalı çalışmada yalnız şifreli taslak kalabilir; katalog yayımlanmaz. Eski `naso-model-sign` düz anahtar dosyası yolu bu üretim akışında kullanılmaz.

Hatalar: `KeyDenied`, `KeyUnknown`, `Replay`, `VaultUnavailable`, `Crypto`, `OwnershipRejected`, `PublishIncomplete`; HTTP sabit kodlar, sır içermeyen gövdeler.

Testler: `disk_package_is_not_plain_onnx` (benzersiz sentetik tensor baytları dosyalarda yok, ham ONNX açılışı başarısız, yetkili bellek çözümü eşit), `vault_never_persists_raw_cek`, `inactive_expired_revoked_install_denied`, `flame_and_cc_by_rejected_despite_confirmation`, `missing_confirmation_rejected`, `failed_registration_never_publishes`.

Kabul: `cargo test -p naso-license-server`.

### C.3. Bellekte yükleyici ve şifreli güncelleme önbelleği

**Değişen:** `crates/perceive/Cargo.toml`, `crates/perceive/src/lib.rs`, `crates/perceive/src/error.rs`, `crates/perceive/src/package.rs`, `crates/perceive/src/stage.rs`, `crates/perceive/src/session.rs`, `crates/perceive/src/model_update.rs`, `crates/perceive/src/model_update_tests.rs`.
**Yeni:** `crates/perceive/tests/protected_packages.rs`.

Genel API:

```rust
pub trait ModelKeyAccess: Send + Sync {
    fn acquire(&self, id: &PackageIdentity) -> Result<ModelKeyLease, ModelKeyError>;
}
pub fn load_protected(directory: impl AsRef<Path>, keys: &TrustedKeys,
    access: &dyn ModelKeyAccess) -> Result<ModelPackage, Error>; // ModelPackage
pub fn load_version_protected(root: impl AsRef<Path>, name: &str,
    version: &str, keys: &TrustedKeys, access: &dyn ModelKeyAccess)
    -> Result<ModelPackage, Error>;
pub fn load_protected(root: impl AsRef<Path>, keys: &TrustedKeys,
    provider: Provider, access: &dyn ModelKeyAccess) -> Result<PerceiveStage, Error>;
```

`ModelUpdateCache` için mevcut parametrelere `access: &dyn ModelKeyAccess` ekleyen `install_protected`, `rollback_protected`, `load_active_protected` kardeşleri eklenir. Eski API'ler anahtarsız adaptörle çalışır; masaüstü P4'e kadar derlenir. `zeroize 1.9` mevcut paket olarak eklenir. `ModelPackage.bytes` açık model için `Zeroizing<Vec<u8>>` olur; ORT `commit_from_memory` yolunu korur, sağlayıcı denemelerinde dosyaya yazmaz. Optimized model/CoreML/TensorRT disk cache yolları kapalı tutulur; bunu garanti edemeyen sağlayıcı korumalı modda kullanılmaz.

İndirme/önbellek yalnız ciphertext yazar. Çift etkinleşmeden önce iki paket de bellekte çözülür, self-contained ONNX ve mevcut manifest uyumluluğu denetlenir. Anahtar yoksa indirme taslağı taşınabilir ama etkin durum değişmez. Geri alma da güncel lisans/anahtarı gerektirir; eski çiftin yetkisi yoksa hata verir. `onnx.rs` değişmez; çözülmüş baytlarda external-data reddi sürer.

Hatalar: `KeyUnavailable`, `LicenseDenied`, `Decryption`, `PlaintextForbidden`; mevcut Signature/Integrity/Incompatible korunur, worker'a tekrar denenmeyen sabit model hatası olarak çevrilir.

Testler: `protected_package_memory_session` (sentetik ONNX gerçekten çalışır), `ciphertext_cache_and_rollback_roundtrip`, `missing_key_does_not_activate_pair`, `expired_license_blocks_load`, `plaintext_build_policy`, `external_data_after_decryption_rejected`, `provider_does_not_create_plaintext_cache`. ORT gerektiren kabul testleri runtime yoksa kabul sayılmaz; diğer bozulma testleri ORT'siz çalışır.

Kabul: `cargo test -p naso-perceive` (ORT_DYLIB_PATH ayarlı).

### C.4. Tembel host entegrasyonu ve dağıtım kapısı

**Değişen:** `crates/api/src/license.rs`, `crates/host/src/lib.rs`, `crates/host/src/license.rs`, `crates/host/src/pipeline.rs`, `desktop/src-tauri/src/updates.rs`, `.github/workflows/desktop.yml`.
**Yeni:** `crates/host/tests/protected_startup.rs`, `crates/store/tests/model_key_record.rs`, `crates/update-server/tests/encrypted_payload.rs`, `docs/EULA.md`.

Genel API:

```rust
// LicenseControl: varsayılan uygulama ModelKeyUnavailable döndürür.
fn model_key(&mut self, id: &PackageIdentity, now: i64)
    -> Result<ModelKeyLease, ManagerError>;
// LicenseHandle: mevcut mutex + spawn_blocking düzeniyle, yalnız süreç içi.
pub async fn model_key(&self, id: PackageIdentity)
    -> Result<ModelKeyLease, ManagerError>;
// Host: masaüstü güncelleme işi için süreç içi erişim.
pub fn license_handle(&self) -> Option<naso_api::LicenseHandle>;
```

`LicenseControl` manager uygulaması yeni metodu iletir; genel HTTP lisans yanıtına CEK eklenmez. Mevcut `LicenseStore` opak kaydı şifrelediğinden üretim kodu değişmez; entegrasyon testi yeterlidir. Update-server dosyaları zaten aynen sunduğundan yalnız taşıma testi eklenir.

Bugünkü sıra `license::open → depolar → pipeline::build → API/renewal/worker`. Sıra korunur; pipeline içine açılışta model okumayan `LazyPerceiveStage` konur. İlk yetkili `run` içinde ORT, etkin çift veya `BUNDLED_MODEL_VERSION` paketleri açılır. Anahtar erişim adaptörü mevcut Tokio handle'ı ile yalnız bloklayan worker'dan async LicenseHandle çağırır; runtime iş parçacığında `block_on` yapılmaz. Model/anahtar kilitleri ağ beklerken tutulmaz. Bir kez başarısız olan açılış kalıcı unavailable aşamasına dönüşmez; etkinleştirmeden sonra tekrar denenir. Her çalıştırmada lisans kontrol edilir; süre dolması veya bırakma oturumları boşaltır.

Lisans/anahtar hatalarında gömülü modele fallback yapılmaz; bozuk güncellemede yalnız yine aynı lisans/politikaya tabi gömülü model denenebilir. Masaüstü install/rollback çağrıları korumalı API'lere ve host lisans tutamacına geçirilir. Geçerli önbellek yetkisi varsa ağ gerekmez. Mevcut hasta okuma API'leri lisans/model anahtarı gerektirmez.

CI üretim derlemesinde `NASO_REQUIRE_ENCRYPTED_MODELS=1` uygular, gömülü manifest/payload'ları denetler; yalnız şifreli artefaktları bundle eder. EULA tersine mühendislik yasağını kendi korunan modelleriyle sınırlar; FLAME ve üçüncü taraf lisanslarının verdiği hakları açıkça istisna tutar.

Hatalar: mevcut HostError::License ve model hata kodları; yeni sır taşıyan hata ayrıntısı yoktur.

Testler: `unactivated_start_does_not_open_models`, `activation_enables_without_restart`, `expiry_and_deactivation_clear_sessions`, `patient_read_survives_license_expiry`, `license_store_contains_no_raw_key`, `update_server_preserves_ciphertext`, `license_error_never_falls_back_to_plaintext`.

Kabul: `cargo test -p naso-api -p naso-host -p naso-store -p naso-update-server`; üretim politika testi ayrıca `NASO_REQUIRE_ENCRYPTED_MODELS=1 cargo test -p naso-perceive --test protected_packages`. Uygulama sonunda workspace fmt/clippy/test ve bağımlılık bağlantıları nedeniyle deny kapısı ayrıca geçer; bu spesifikasyon sırasında cargo çalıştırılmaz.

## D. Açık riskler ve ekip kararları

1. Üretim manifest/lisans imza anahtarlarının sorumlusu, KEK üretimi, pipe ile servis besleme, şifreli yedekleme/kurtarma ve kasa erişim denetimi belirlenmeli. Gerçek sır belgeye/repo'ya girmez.
2. Paketleyici ile üretim kasası arasındaki yetkili aktarım ve atomik katalog yayını operasyonu tanımlanmalı; istemcilere açık CEK kayıt ucu açılmaz. Yayın öncesi bu süreç zorunludur.
3. Sızma halinde yeni paket sürümü yayımlama, eski key_id'leri reddetme, geri alma penceresi ve çevrimdışı toleransın en kötü iptal gecikmesi onaylanmalı. Sızmış açık model geri alınamaz.
4. Mevcut üçüncü taraf detector/landmarker için şifreleme hakkı ve köken kaydı gözden geçirilmeli; gerekirse kendi modelleriyle değiştirilmesi üretim önkoşuludur. EULA hukuki incelemesi ve ADR 0003'ün bekleyen teyidi takip edilir; FLAME yasağı gevşetilmez.
5. ORT/sağlayıcıların disk cache davranışı üç platformda doğrulanmalı. OS swap/dump ve native allocator sıfırlaması garanti edilemez; uygulama kendi sır/model tamponlarını sıfırlar, crash bildirimi yalnız mevcut izinli metadata'yı taşır.

## E. ADR 0020 taslak başlıkları

Hedef: `docs/adr/0020-model-paketi-koruma.md` (P1).

- Durum, tarih, karar sahipleri ve SAM-18 kabulü
- Bağlam: SAM-7/SAM-15, ADR 0003/0012/0019
- Tehdit modeli ve kesin koruma olmayan sınırlar
- Zarf v1, AAD/nonce kuralları ve değişmeyen manifest v1
- Paket CEK'si: seçilen dağıtım ve reddedilen türetme
- Lisans yaşam döngüsü, şifreli kayıt göçü ve anahtar döndürme
- Tembel yükleme, sağlayıcı cache politikası ve güncelleme/geri alma
- FLAME istisnası, köken kapısı ve EULA kapsamı
- Release politikası, kabul testleri ve operasyonel sonuçlar
