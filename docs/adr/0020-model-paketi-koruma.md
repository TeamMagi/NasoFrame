# ADR 0020 — Model paketi koruması ve süreli anahtar yetkisi

Durum: önerildi (uygulama paket 5'e kadar tamam; CI doğrulaması, üretim anahtar işletimi ve gömülü üçüncü taraf modeller kararı açık). Tarih: 2026-12-18. Görev SAM-18, paket 1a–5.
Karar sahibi: Samet (SAM-18); nihai onay bekleniyor.
SAM-18 kabulü: paket diskte düz ONNX olarak okunamaz; yetkili çözüm bellekte yapılır.

## Bağlam

SAM-7/SAM-15 lisans ve dağıtım altyapısını, ADR 0012 lisans kararlarını,
ADR 0019 imzalı güncelleme ve geri almayı tanımlar. Manifest imzası bütünlük
sağlar; ağırlıkların kurulum dizininden doğrudan kopyalanmasını engellemez.
ADR 0003'ün FLAME istisnası bu karardan etkilenmez.

## Tehdit modeli ve sınırlar

Şifreli paket, geçerli model anahtarı olmadan ONNX olarak açılamaz. Manifest
ve paket kimliği gizli değildir. Paket değiştirme, kırpma, yeniden sıralama ve
başka kimliğe taşıma; imza, ciphertext özeti ve AEAD bağlamıyla reddedilir.
TLS gizliliği, sunucu imzası yanıt bütünlüğünü sağlar; ikisi birlikte gereklidir.

Bu tasarım **kesin koruma değildir**. Debugger, yönetici/root, değiştirilmiş
istemci, bellek/GPU dökümü, swap ve ORT'nin kendi bellek kopyaları engellenmez.
Sunucu ele geçirilmesi veya yetkili kullanıcının CEK sızdırması operasyonel
koruma gerektirir. Çevrimdışı iptal, verilmiş yetki süresi bitmeden öğrenilemeyebilir.

## Zarf v1 ve manifest

Paket 1a'daki zarf `NASOMPK1`, sürüm 1 ve XChaCha20-Poly1305 kullanır.
Little-endian başlık; 64 KiB parça kapasitesi, açık boyut, 16 bayt opak key_id
ve 16 bayt rastgele nonce öneki taşır. Nonce, önek ve artan u64 sayaçtır.
AAD; `nasoframe/model-chunk/v1\0`, tam başlık, uzunluk önekli ad/sürüm,
sayaç, parça boyu ve son bayrağını bağlar. Tek son parça ve kesin EOF zorunludur;
boş model ve 512 MiB sınırını aşan içerik reddedilir.

Manifest v1 değişmez. `file.sha256` ve `size_bytes`, başlık ve etiketler dahil
diskteki şifreli baytları ifade eder. Özet AAD'ye girmez; döngü oluşmaz.
Kimlik doğrulaması ve manifest doğrulaması, anahtar istemeden önce yapılmalıdır;
bu yükleme sırası korumalı yükleyicide (paket 3a) uygulanır.

## Paket CEK'si ve dağıtım kararı

Seçilen yöntem, her paket yayınına bağımsız rastgele 256 bit CEK ve yeni
key_id üretmektir. Kalıcı otorite sunucudur; istemci süreli şifreli kopya saklar.
CEK'yi lisans sırrından veya kurulum Ed25519 tohumundan SHA-256 ile türetmek
reddedilmiştir: ortak paket dağıtımını ve bağımsız döndürmeyi zorlaştırır,
ortak kök sırrı istemciye taşımaya yol açabilir. Ed25519 anahtarı şifreleme
anahtarı olarak kullanılmaz. Sunucu CEK kasası ve paketleme CLI'si paket 2'dedir.

## Anahtar protokolü ve yaşam döngüsü

Paket 1b, `POST /v1/model-keys` istemci protokolünü tanımlar. Kurulum imzası
`model-keys` istek türü altında sürümü, lisans/kurulum kimliğini, belirtecin
SHA-256 özetini, rastgele 16 bayt nonce'u, sıralı paket listesini ve zamanı
uzunluk önekli kodlamayla bağlar. Sunucu tarafı ±600 saniye kontrolü,
tekrar makbuzu, lisans/kurulum ve paket yetkisi denetimleri paket 2'de uygulanacaktır.

Yanıtın dolgusuz base64url payload baytları yeniden JSON üretilmeden,
`nasoframe/model-keys/v1\0` alan ayrımıyla Ed25519 doğrulanır. Bu alan ayrımı
lisans belirtecinden farklıdır. İstek nonce'u, belirteç özeti, lisans ve kurulum
kimliği ile tam paket kümesi eşleşmelidir. `issued_at` istek zamanına mevcut
FRESH_SECONDS penceresi kadar yakın olmalıdır. `not_after` gelecekte olmalıdır; istemci saklanan süreyi `min(not_after, expires_at, offline_until)` ile sınırlar (sunucu belirteç sınırını bilmez).

Anahtarlar mevcut atomik şifreli LicenseStorage kaydında tutulur. StoredState
v2 en fazla 16 anahtar ve 128 KiB kayıt kabul eder; v1 anahtarsız açılır,
ilk yazımda v2 olur. CEK ve hassas tamponlar kullanım sonunda sıfırlanır;
Debug/Display ve hata mesajları sır taşımaz. Yeni açık anahtar dosyası yoktur.

Her kiralamada güncel lisans ve anahtar süresi değerlendirilir; kiralama ağ
çağrısı yapmaz. Lease anahtarı dışarı vermez; çözmeden önce kendi süresini,
tam paket kimliğini ve zarf özetini denetler. Belirteç yenilemek anahtarın
yetkisini uzatmaz. 403/404 kesin retleri belirteçle model anahtarlarını siler.
Bırakma girişimi model anahtarlarını ağdan önce kalıcı siler; depo hatasında
ağ isteği gönderilmez, ağ hatası silmeyi geri almaz. Hasta deposu etkilenmez.

Döndürmede yeni CEK/key_id ve yeni paket sürümü gerekir; aynı ad/sürüm içeriği
değiştirilmez. Eski anahtar yalnız geçerli geri alma penceresinde tutulmalıdır.

## Sunucu CEK kasası (paket 2a)

Sunucu CEK'leri SQLite `model_keys` tablosunda yalnız sarılı tutar. XChaCha20-Poly1305
kaydı 24 bayt rastgele nonce, 32 bayt ciphertext ve 16 bayt etiketten oluşur (72 bayt).
AAD, `nasoframe/model-vault/v1\0` alanı ardından u32 little-endian uzunluk önekli
ad, sürüm, key_id ve cipher_sha256 alanlarını bağlar; sarılı kayıt başka satıra taşınamaz.
Aynı ad/sürüm yeniden kaydedilemez; döndürme yeni sürüm gerektirir.

KEK çalışma anında `--model-kek-file` dosyasından `Zeroizing<[u8;32]>` belleğine
okunur. `keygen-kek --kek-file` yalnız yeni dosyaya 64 hex karakter yazar; sır
çıktıya verilmez. Unix'te oluşturma 0600, okumada grup/diğer izinlerini ret;
Windows'ta mevcut imza anahtarı oluşturma ACL mantığı kullanılır. İmza anahtarı
ve KEK ayrı dosyalardır; KEK için mevcut dosyanın üzerine yazılmaz.

`POST /v1/model-keys` istemcinin belirtecini almaz veya saklamaz; yalnız imzalı
özeti yanıta bağlar. Otorite sunucunun veritabanıdır: istek imzası ve ±600 saniye
penceresi, etkin kurulum, lisans iptali ve süresi tek IMMEDIATE transaction içinde
denetlenir. Her etkin lisans tüm kayıtlı paketlere yetkilidir: paket başına yetki
olmaması **bilinçli sadeleştirme**dir. İstenen tam kimlik kasayla eşleşmelidir.
`issued_at = now`, `not_after = min(lisans.expires_at, now + 30 gün)` uygulanır;
istemci ayrıca kendi belirteç sınırını uygular. Başarılı yanıtın makbuzu istek
imzasıyla `timestamp + 600` zamanına kadar saklanır; tekrar 425 alır. Başarısızlık
makbuz yazmaz. Kasa verilmezse uç 404 ile kapalıdır. Hız sınırı ve `no-store`
korunur; uzun kimlikli 16 paket için yalnız model ucunun gövde sınırı 16 KiB'dır.

Yetkili üretim aktarımı ve paket 3b–4 hâlâ sonraki işlerdir. Bu bölüm sunucu
kasasını ve dağıtım ucunu kapsar; yerel üretim CLI'si aşağıda açıklanır.

## Üretim aracı (paket 2b)

`naso-model-pack` ağ kullanmadan, kasayla aynı makinedeki SQLite dosyasına
yazar. Mantık `naso_license_server::pack::pack_model` içinde, CLI ince bir
sarmalayıcıdır. Akış:

1. Sahiplik kapısı, metadata (en fazla 1 MiB), mevcut olmayan çıktı yolu,
   şema ve manifest sözleşmesi doğrulanır. İzin listesi en fazla 64 KiB UTF-8
   JSON `{"models":[...]}` biçimindedir. Düz model `--input` dosyasından veya
   `--input-stdin` okuyucusundan sıfırlanan belleğe en fazla 512 MiB + 1 bayt
   okunur; boş veya sınırı aşan model reddedilir. Model dosya yolu yalnız
   paket kökündeki güvenli `.onnx` dosyasıdır; alt dizin kabul edilmez.
2. Bağımsız rastgele CEK ve key_id araç içinde üretilir. CEK düz dosyaya,
   argv'ye, ortam değişkenine, loga veya standart çıktıya yazılmaz.
3. Aynı üst dizinde rastgele `<output>.staging-<rastgele>` dizini yalnız yeni
   oluşturma işlemiyle açılır. Model `cipher_sha256=None` kimliğiyle doğrudan
   bu dizindeki dosyaya şifrelenir. Düz model/anahtar geçici dosyası yoktur.
4. Şifreli dosyanın SHA-256 özeti ve boyutu hesaplanır; girdideki özet, boyut
   ve encrypted değerleri bunlarla ve `encrypted=true` ile değiştirilir.
   `MODEL_SCHEMA_VERSION` ve `ModelManifest::validate()` zorunludur.
5. Tam kimlik ve ciphertext özetiyle `Database::register_model` çağrılır.
   CEK yalnız KEK ile sarılı SQLite kaydı olarak kalıcılaşır. Çakışma dahil
   kayıt hatasında işlem durur; staging temizlenir, paket yayımlanmaz.
6. Manifest `serde_json::to_vec_pretty` ve son LF ile serileştirilir, 1 MiB
   sınırı denetlenir. `manifest.json` ve Ed25519 imzalı `manifest.sig` yalnız
   yeni dosyalara yazılır; imza aynı manifest baytlarından geri doğrulanır.
7. Staging dizini en son `std::fs::rename` ile çıktı adına taşınır. Yayım
   öncesinde çıktı yolunun hâlâ bulunmadığı tekrar denetlenir.

Staging ve çıktı aynı dosya sistemindedir; okuyucu son dizini ancak tamamlanan
paketle görür. Her hatada staging en iyi çabayla silinir. Çıktı önceden varsa
reddedilir ve içeriğine dokunulmaz. Bu, çökme sonrası temizlik veya eşzamanlı
başka operatörlerin hedef yolu değiştirmesine karşı bir kilit garantisi değildir;
üretim üst dizini operatörün denetiminde olmalıdır.

`--confirm-owned-model` ve `--owned-models` birlikte zorunludur; ad listede
tam eşleşmelidir, boş liste her modeli reddeder. Kod, ağırlık ve eğitim verisi
lisansları boş/yalnız boşluk olamaz; dolu üçüncü taraf attribution reddedilir.
Ad, model dosya yolu ve tüm lisans/atıf alanlarında büyük/küçük harf duyarsız
alt dize kapısı şunları reddeder: `flame`, `cc-by`, `cc by`, `ccby`,
`creative commons`, `mica`, `bfm`, `basel face`, `non-commercial`,
`noncommercial`, `research`, `agpl`, `unknown`, `belirsiz`, `tbd`.
İzin listesi ve örnek liste **repoda bulunmaz**; operatör yönetir. MediaPipe
türevi gömülü modeller kendi modelimiz değildir ve ekip onayı olmadan listeye
girmez. **Yanlış beyanı kriptografi saptayamaz**; kapı köken kanıtının veya
operatörün lisans incelemesinin yerine geçmez.

Spesifikasyon §C.2'deki miras alınmış pipe'lardan imza tohumu/KEK alma yerine,
platforma özel/unsafe pipe kodundan kaçınmak için mevcut izin denetimli
`--signing-key DOSYA` (`key_file::read`) ve `--kek-file DOSYA`
(`key_file::read_kek`) kullanılır. Argv yalnız dosya yollarını taşır; sırlar
taşınmaz. Unix dosya izinleri ve mevcut Windows ACL oluşturma yolu korunur.

Kasa kaydından sonra manifest yazımı, imza doğrulaması veya rename başarısız
olursa `PublishIncomplete` döner. Kasada zararsız yetim satır kalabilir;
ad+sürüm kullanılmıştır, yeniden üretim **yeni sürüm** gerektirir. Kayıt geri
alınmaz veya başka CEK ile değiştirilmez. Operatörün §D kapsamındaki yetkili
üretim aktarım süreci **sonraki iştir**; bu araç onu veya ağ aktarımını uygulamaz.

## Korumalı yükleyici (paket 3a)

`ModelPackage::load_protected` ve `load_version_protected`, anahtar erişimini
`pub trait ModelKeyAccess: Send + Sync` üzerinden alır. Metot imzası
`fn acquire(&self, id: &PackageIdentity) -> Result<ModelKeyLease, Error>` olur.
Spesifikasyondaki `ModelKeyError` yerine perceive `Error` döndürmek bilinçli
sapmadır: anahtar yokluğu (`KeyUnavailable`) ve lisans reddi (`LicenseDenied`)
ayrılmalıdır. P4 host adaptörü `ManagerError::ModelKeyUnavailable` ve
`ModelKeyDenied` hatalarını sırasıyla bu iki varyanta eşleyecektir.

Sıra: manifest imzası → JSON → `validate()` → yol güvenliği → derleme politikası
→ dosya boyutu ve SHA-256 → zarf başlığı → tam paket kimliğiyle anahtar kiralama
→ güncel Unix saatiyle AEAD çözme → self-contained ONNX ve boş model denetimi.
Şifreli dosyanın manifest boyutu/özeti ciphertext üzerindedir; okuma ayrıca
512 MiB + 1 MiB ile sınırlıdır. Bozuk başlık veya çözüm `Decryption`, süresi
dolmuş lease `LicenseDenied` olur; edinim hatası aynen yayılır. Düz paket için
politika izin veriyorsa mevcut boyut/özet ve ONNX denetimi uygulanır, anahtar istenmez.

`ModelPackage.bytes` artık `Zeroizing<Vec<u8>>` türündedir. Çözülmüş model
yalnız bellekte tutulur; yükleyici diske düz dosya yazmaz. Bırakılan tamponun
sıfırlanması ORT kopyalarını veya işletim sistemi takasını kapsamaz:
**kesin koruma değildir**.

Politika derleme sırasında şu sabit ifadeyle belirlenir:

```rust
match option_env!("NASO_REQUIRE_ENCRYPTED_MODELS") {
    None => !cfg!(debug_assertions),
    Some("1") => true,
    Some("0") => false,
    Some(_) => panic!("NASO_REQUIRE_ENCRYPTED_MODELS yalnız 0 veya 1 olabilir"),
}
```

Bu ifade `const` içindedir; geçersiz değer const panic ile derleme hatasıdır.
Release varsayılanı 1, debug varsayılanı 0'dır. Politika yalnız korumalı
yükleyiciye uygulanır. Eski `load`/`load_version` API'leri P4'e kadar politika
dışındadır; bu geçiş açığı P4'te çağıranların korumalı API'ye geçirilmesiyle
kapatılacaktır. FLAME deposu kapsam dışıdır.

## Korumalı oturum ve şifreli önbellek (paket 3b)

`ModelPackage.protected` yalnız şifreli zarftan bellekte çözülmüş paketlerde
`true` olur. `PerceiveStage::load_protected` ve `ModelUpdateCache` korumalı
kurulum, yükleme ve geri alma yöntemleri bu bilgiyi oturuma taşır.

CoreML dönüştürülmüş modeli geçici dizine yazdığı için korumalı modda kapalıdır:
`Auto` CoreML'i atlar, açık CoreML isteği `Gpu` hatası verir. CoreML'de korumalı
modda GPU hızlandırması yoktur; bu bilinçli bir ödündür. CUDA/DirectML/CPU
sırası korunur. ORT disk önbelleği, optimize model yolu ve TensorRT motor
önbelleği açılmaz; `commit_from_memory` kullanılır.

Şifreli paket önbelleğine yalnız indirilen ciphertext yazılır. Çift etkinleşmeden
önce iki paket de bellekte çözülür, self-contained ONNX ve manifest sözleşmesi
denetlenir. Anahtar/lisans/çözme/politika hatalarında etkin ve önceki çift korunur;
geçici taslak dizini temizlenir. Geri alma da önceki çift için güncel anahtar ve
lisans yetkisi gerektirir; doğrulama tamamlanmadan kalıcı durum yazılmaz.

Eski API'ler P4'e kadar anahtarsız kalır ve şifreli paketi `Incompatible` ile
reddeder. Sonraki paket 4'te host/masaüstü çağıranları korumalı API'lere geçecek
ve eski yollar kapatılacaktır. Süre bitiminde oturum bırakma ve her aşama öncesi
lisans denetimi de sonraki host entegrasyonundadır; çalışan native çağrı zorla kesilmez.

## Host anahtar köprüsü (paket 4a)

`LicenseControl::model_key` ve `refresh_model_keys` varsayılan gövdeleri
`ModelKeyUnavailable` döndürür; mevcut denetleyici uygulamaları uyumludur.
Gerçek `LicenseManager` uygulaması iki yöntemi doğrudan yöneticiye iletir.
`LicenseHandle::model_key` süreç içinde mevcut mutex ve `spawn_blocking`
düzenini genel dönüş tipli `call_with` üzerinden kullanır.

Tembel yenileme kuralı: önce yerel kayıt, yoksa tek ağ denemesi; lisans reddi
yenilenmez. İlk kiralama başarılıysa ağ çağrılmaz. Yenilemede `ModelKeyDenied`,
`Missing` ve `TokenRejected` aynen iletilir; diğer yenileme hataları sabit
`ModelKeyUnavailable` olur. Başarılı yenileme sonrası ikinci okumanın sonucu
aynen döner. Host HTTP taşıyıcısının izin listesi yalnız `/v1/activate`,
`/v1/refresh`, `/v1/deactivate` ve `/v1/model-keys` yollarıdır.

`HostModelKeys`, sakladığı Tokio handle ile `LicenseHandle::model_key`
çağrısını bekler; **yalnız bloklayan worker/spawn_blocking iş parçacığından**
çağrılmalıdır. Runtime iş parçacığında kullanılamaz. Lisans tutamacı yoksa
`KeyUnavailable`; `ModelKeyDenied` için `LicenseDenied`, diğer tüm yönetici
hataları için `KeyUnavailable` döndürür; sır veya hata ayrıntısı aktarılmaz.
`Host::license_handle()` tutamacı klonlar; genel HTTP/OpenAPI yanıtlarına CEK eklenmez.

Adaptörün pipeline'a bağlanması, tembel aşama ve her çalıştırmada güncel lisans
denetimi paket 4b'de; masaüstü güncellemeleri, CI ve EULA paket 4c'de sonraki
işlerdir. Paket 4a bu davranışları uygulamaz.

## Tembel host yüklemesi (paket 4b)

Host açılışında model paketleri veya ORT okunmaz. Pipeline yalnız
`LazyPerceiveStage` kurar. Bloklayan worker'daki ilk yetkili çalıştırma sırası
lisans kapısı → mevcut oturum → yükle şeklindedir. ORT başlatma aynı kitaplık
için idempotandır; başarısız yükleme önbelleğe alınmaz, sonraki çalıştırma
yeniden dener. Etkinleştirmeden sonra uygulamayı yeniden başlatmak gerekmez.

`session` mutex'i yalnız oturum klonlama/atama için tutulur; lisans veya
anahtar ağı beklenirken tutulmaz. Ayrı `load_gate` yalnız yüklemeleri sıralar.
Kapı beklemesinden ve yüklemeden sonra da lisans yeniden denetlenir.
Her çalıştırmada güncel lisans kontrol edilir; süre dolması veya bırakma
gözlendiğinde saklanan oturum boşaltılır. Devam eden native çağrı zorla
kesilmez; başka çalıştırmanın tuttuğu `Arc` çağrı sonunda bırakılır.

Etkin güncellemede `KeyUnavailable` veya `LicenseDenied` alınırsa gömülü
model denenmez. Bozuk/uyumsuz güncellemede yalnız aynı lisans ve derleme
politikasına tabi `load_protected` ile gömülü çift denenebilir; düz yükleyiciye
geçiş yoktur. Hatalar sabit, sır içermeyen `ModelUnavailable` yanıtlarıdır.
Üretimde `REQUIRE_ENCRYPTED_MODELS=true` iken `config.license=None` modelleri
açamaz: şifresiz paket yasaktır, şifreli paketin anahtarı alınamaz. Debug
politikasında izin verilen düz paketler anahtarsız kullanılabilir.

Hasta okuma uçları lisans/model anahtarı gerektirmez. Çalışan oturum belleği,
ORT kopyaları, swap ve dump sınırları nedeniyle bu **kesin koruma değildir**.
Bırakma senaryosu süre dolumunu gerçek saatle bekleyen testin yerine geçmez.
Etkinleştirme istekleri saniye çözünürlüklü zaman damgası ve belirlenimci imza
taşıdığından aynı saniyedeki ikinci özdeş istek tekrar olarak (425) reddedilir;
testler yeniden etkinleştirmeden önce 1,1 sn bekler.

## Masaüstü, CI ve EULA (paket 4c)

Masaüstü güncelleyici (`desktop/src-tauri/src/updates.rs`) artık şifreli
manifestleri reddetmez. İndirme `naso_perceive::check_model_encryption`
derleme politikasından geçer: üretimde şifresiz güncelleme
`PlaintextForbidden` ile reddedilir. Kurulum `install_protected`, geri alma
`rollback_protected` ile yapılır; diskte yalnız şifreli zarf bulunur, çözülmüş
model hiçbir önbelleğe yazılmaz. Anahtar kaynağı `HostModelKeys` (artık
`naso_host` tarafından dışa açık) ve `Host::license_handle()` ile aynı lisans
yöneticisidir; masaüstü yalnız bloklayan işçi iş parçacığında çağırır.
Kullanıcıya dönen güncelleme hataları sabit, sırsızdır: anahtar alınamaması veya
lisans reddi tek bir "lisans etkin değil veya model anahtarı alınamadı" iletisine
indirgenir.

CI: `desktop.yml` üretim paketini `NASO_REQUIRE_ENCRYPTED_MODELS=1` ile derler ve
gömülü `resources/models` ağacını `check-encrypted-models.ps1` ile denetler
(her manifest `encrypted:true`, yük `NASOMPK1` ile başlar, eşleşmeyen `.onnx`
başarısızlık sayılır; dizin yoksa uyarı). `ci.yml` politika `1` iken
`protected_packages` testini çalıştırır. Güncelleme sunucusu şifreli yükü bayt
bayt aynen sunar (`update-server/tests/encrypted_payload.rs`); lisans kaydı
deposu 128 KiB ve 128 KiB+1 kayıtları taşır (`store/tests/model_key_record.rs`).

`docs/EULA.md` bir **taslaktır**; hukuk incelemesi ve yer tutucuların
doldurulması olmadan dağıtılamaz. Tersine mühendislik yasağı yalnız
`encrypted:true` kendi modellerimiz için geçerlidir; FLAME 2023 Open ve
üçüncü taraf bileşenlerin lisans hakları kısıtlanmaz. "Kesin koruma değildir"
uyarısı metne açıkça girmiştir.

Paket 4c ile **kapanmayanlar**: eski anahtarsız yükleyici API'leri (`load`,
`install` vb.) politikanın dışındadır; kalan çağıranlar taşınınca kapatılacaktır.
CI iş akışları ve PowerShell denetim betiği bu makinede çalıştırılamadı;
Windows/macOS derlemesi ve `cargo deny` yalnız CI'da doğrulanır. Masaüstü kodu
burada derlendi ve clippy'den geçti, ancak arayüz akışı elle denenmedi.

## KEK doğrulama ve döndürme (paket 5)

`naso-license-server verify-kek --db --kek-file` kasadaki her sarılı CEK'in verilen KEK
ile açıldığını doğrular ve yalnız kayıt sayısını yazar; yedekten dönen KEK'in
kurtarma tatbikatı bununla yapılır. `rewrap-kek --db --old-kek-file --new-kek-file`
tüm kayıtları tek `IMMEDIATE` işlemde eski KEK'ten yeni KEK'e taşır: her satır eski
KEK ile açılır, yeni KEK ve yeni rastgele nonce ile sarılır, yeniden açılıp CEK'in
değişmediği doğrulanır ve güncelleme eski blob'a koşulludur. Herhangi bir hata tüm
işlemi geri alır (kısmi dönüşüm yoktur). İki komut da var olan bir veritabanı dosyası
ister (yanlış yol yeni boş kasa yaratmaz); eski ve yeni KEK aynıysa dönüşüm reddedilir.
Paketler, CEK'ler ve `key_id`'ler değişmez; yalnız sarma katmanı değişir. Çalışan sunucu
eski KEK'i bellekte tuttuğundan dönüşümden önce durdurulmalıdır. Hata iletileri ve
çıktılar KEK/CEK baytı taşımaz (süreç testi bunu denetler).

İşletim adımları, saklama kuralları ve olay senaryoları
[işletim kılavuzundadır](../operasyon/model-koruma-uretim.md). Kılavuzdaki komutlar atılacak
anahtarlarla uçtan uca denenmiştir. Gömülü üçüncü taraf modellerin kararı
[ADR 0021](0021-gomulu-ucuncu-taraf-modeller.md)'dedir.

## FLAME istisnası, köken ve EULA

ADR 0003 uyarınca FLAME 2023 Open, şablon/topoloji ve doğrudan türevleri bu
şifreleme hattına girmez; açık geometri yolu ve EULA istisnası korunur.
Yalnız onaylanmış kendi modelleri paketlenebilir. Köken beyanı, izin listesi ve
`--confirm-owned-model` kapısı paket 2b'dedir; EULA taslağı paket 4c'dedir.
Üçüncü taraf model onayı kendiliğinden varsayılmaz; kriptografi yanlış köken
beyanını saptayamaz.

## Release politikası, kabul ve açık riskler

`NASO_REQUIRE_ENCRYPTED_MODELS` derleme politikası paket 3a'da korumalı yükleyiciye
uygulanır: release varsayılanı `1`, debug varsayılanı `0`; yalnız açık
`0` geliştirme/CI kaçışıdır, başka değer hatadır. Üretim CI `1` sabitler.
Çalışma anındaki ortam değişimi etkisizdir; politika FLAME deposunu kapsamaz.

Paket 1b kabul testleri sentetik anahtarlarla istek alanlarının imza kapsamını,
yanıt bağlamını/tekrarı, süreleri, kayıt göçünü, ağ hatasında bırakmayı,
yenilemenin süreyi uzatmamasını ve lease çözümünü kapsar. Test ve clippy'nin
çalıştırılmış olması ayrıca doğrulanmalıdır; test kodunun varlığı tek başına kabul değildir.

Üretim anahtarlarının üretimi ve saklanması operatör işidir; kılavuz ve KEK
döndürme aracı hazırdır, ama gerçek üretim anahtarları, sorumlular ve yedekleme
yerleri henüz belirlenmemiştir. Gerçek TLS dağıtımı, sahiplik izin listesinin
operatörce yönetimi, EULA'nın hukuk incelemesi ve gömülü MediaPipe türevi modeller
için ekip kararı ([ADR 0021](0021-gomulu-ucuncu-taraf-modeller.md)) da henüz
tamamlanmamıştır; bunlar kapanmadan üretim koruması tamamlanmış sayılmaz. Paket 4c
ve paket 5 kodu ve testleri bitmiştir; CI doğrulaması bekler. Verilmiş lease bellek kopyasıdır; sonraki
host çağrıları güncel lisansı tekrar denetler (paket 4b). Bu mekanizma bir
caydırıcıdır, **kesin koruma değildir**.
