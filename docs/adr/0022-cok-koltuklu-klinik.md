# 0022 — Çok koltuklu klinik: işlem sunucusu ve LAN koltukları (SAM-19)

- Durum: önerildi (uygulama tamam: otomatik iki makineli kabul testi geçti; gerçek iki bilgisayarla
  elle kabul ve ekip onayı bekliyor. Tasarım iki bağımsız modelle, uygulama ayrıca bir denetçiyle
  incelendi; bulgular aşağıda işlendi)
- Tarih: 2026-12-18
- Karar verenler: Samet (SAM-19); koltuk eşleştirme ekranı için Sadık'ın görüşü gerekiyor (SAD-12)

## Bağlam

Ürün planı §8.2 ve §9: "bir makine işlem sunucusu, diğerleri LAN'dan bağlanır";
güvenlik satırı: "telefon ve diğer koltuklar için ayrı LAN ucu: yalnız eşleştirilmiş
cihazlar, sabitlenmiş anahtarlı TLS". Bugün ürün tek makinedir: depolar, kuyruk, işçi,
lisans ve kullanıcılar tek süreçte durur, API yalnız loopback dinler (ADR 0006), telefon
ucu (`naso-link`, ADR 0015) yalnız fotoğraf/video yükler.

**Koltuk**, ana bilgisayardaki hasta verisine klinik ağından erişen ikinci (üçüncü…)
klinik bilgisayarıdır. Plan §2.6 "hasta verisi ağdan yalnız klinik içinde, şifreli
geçer" der; koltuk bu kuralı ikinci bir yola (koltuk → ana bilgisayar) genişletir ve
hasta kaydı, fotoğraf ve GLB koltuğun ekranına iner. Tehditler: aynı ağdaki yetkisiz
cihaz (hasta telefonu dahil), çalınmış eşleşmiş koltuk, koltuğu kullanan yetkisiz kişi,
çalınmış kullanıcı oturumu, bozuk ya da kötü niyetli koltuk istemcisi, kaynak tüketimi,
sürümleri farklı makineler.

## Karar

### 1. Topoloji

- **Ana bilgisayar** (işlem sunucusu): bugünkü tam kurulum — depolar, kuyruk/işçi/GPU,
  lisans, kullanıcılar, `naso-link`. Hasta verisinin tek kopyası burada durur.
- **Koltuk**: aynı masaüstü uygulaması "koltuk kipinde". Depo, işçi, model ve lisans
  açılmaz; yalnız arayüz ve ana bilgisayara sabitlenmiş TLS ile bağlanan yerel bir
  vekil çalışır. Koltuk uygulaması diske hasta verisi yazmaz; diskte yalnız eşleştirme
  kaydı vardır. Kullanıcının bir dosyayı (ör. GLB) kendisinin dışa aktarması kliniğin
  kararıdır; hasta arşivi dışa aktarma ve imha koltuğa kapalıdır (bölüm 5).
- Çoğaltma ve eşitleme yok. Ana bilgisayar kapalıyken koltuk çalışmaz. Başsız
  (arayüzsüz) ana bilgisayar bu ADR'nin dışındadır.

### 2. Aynı dinleyici, aynı kimlik

Koltuklar telefonlarla aynı `naso-link` dinleyicisine bağlanır: TLS 1.3, aynı öz imzalı
sertifika ve SPKI parmak izi, aynı kapı (47821), aynı mDNS ilanı. Dinleyici bugünkü
kuralla çalışır: eşleştirme açıkken ya da etkin cihaz (telefon veya koltuk) varken.
**Koltuk yüzeyi dinleyiciden bağımsız kapanır:** etkin koltuk cihazı yoksa `/v1` istekleri
hiçbir koşulda yanıtlanmaz (belirteç kimliği doğrulayamaz). Eşleştirme yuvası tektir
(`Option<Pairing>`): yeni eşleştirme öncekini iptal eder; bekleyen koltuk kodu telefon
kodunu da iptal eder.

### 3. Cihaz türü ve eşleştirme

- Cihaz kaydına `kind` eklenir: `phone` (varsayılan) ya da `seat`. Kayıt şifreli JSON
  olduğundan eski kayıtlar `phone` okunur, şema geçişi gerekmez (güvenli yön: tür
  bilinmiyorsa `/v1` kapalı). `DevicePlatform`'a `windows` ve `macos` eklenir. Platform
  bildirimi **güvenlik kanıtı değildir**; yetkiyi yalnız `kind` belirler.
- Tür **eşleştirmeyi açan yönetici** tarafından belirlenir: `POST /v1/link/pairings`
  gövdesi `{"kind":"seat"}` (gövde yoksa `phone`, bugünkü davranış). Tür teklif →
  kalıcı kayıt → kimliği doğrulanmış istek boyunca taşınır.
- Telefon teklifi bugünkü `v: 1` biçimidir (mobil uygulama etkilenmez). Koltuk teklifi
  `v: 2` ve zorunlu `"kind":"seat"` taşır; koltuk istemcisi `v: 2` dışını reddeder.
- İstemci `pair` isteğine kendi türünü yazar (yoksa `phone`). Sunucu, kod doğrulama,
  tür karşılaştırması, kapasite denetimi ve cihaz yazımını **aynı çekirdek kilidi
  altında** yapar; uyuşmazlıkta kod **tüketilmez**, geçersiz kod yanıtının aynısı döner
  ve deneme hız sınırına sayılır. Telefon için üretilmiş kod bir koltuk oluşturamaz;
  tersi de olamaz.
- **Parmak izi eşleştirme bağlantısında doğrulanır:** koltuk, URI'deki `spki` özetini
  eşleştirme isteğinin TLS bağlantısında denetler (kodu göndermeden önce). Özet yoksa ya
  da uyuşmazsa istek hiç gönderilmez; yoksa araya giren kodu ve belirteci alırdı.
- Akış: yönetici ana bilgisayarda "Koltuk ekle"yi seçer, tek kullanımlık 128 bit kod 5
  dakika geçerlidir; URI metni (ve QR) koltuğa aktarılır (koltukta kamera beklenmez,
  metin yapıştırılır); koltuk `pending` olur; yönetici ana bilgisayarda onaylar; koltuk
  `GET /link/v1/me` ile durumunu sorar. Belirteç 256 bit, sunucuda yalnız SHA-256 özeti.
  **Koltuk 30 gün** kullanılmazsa düşer (telefon 90 gün).

### 4. Yetki iki katmanlıdır

- **Cihaz belirteci** (`Authorization: Bearer`) bağlantının eşleşmiş bir koltuk olduğunu
  gösterir; loopback API'deki kabuk belirtecinin karşılığıdır, tek başına kullanıcı
  yetkisi vermez.
- **Kullanıcı oturumu** (`X-NasoFrame-Session`) kişiyi ve rolünü gösterir (ADR 0016).
  **Koltukta açılan oturum o koltuk cihazına bağlanır:** başka bir cihazdan ya da
  loopback'ten kullanılamaz, loopback'te açılan oturum da koltukta geçmez. Koltuk
  iptalinde cihaza bağlı bütün oturumlar düşer. Oturum ömrü ADR 0016'dır (15 dakika
  boşta, en çok 12 saat). Koltuk yüklemelerindeki oturum denetimi üç sonuç verir:
  oturum yok ya da başka cihazın oturumu → `401`, izin yok → `403`.
- Telefon belirteci `/v1/*` yollarına erişemez; yalnız `/link/v1/me` ve yüklemeler.
  Koltuk belirteci `/link/v1/me`, `/link/v1/uploads*` ve `/v1` yüzeyine erişir.
- **Koltuk yüklemeleri kullanıcı oturumu ister** (telefon yüklemeleri istemez):
  `/link/v1/uploads*` koltuk için `ManagePatient` izinli, cihaza bağlı geçerli oturum
  olmadan 401 döner. Çalınmış bir cihaz belirteci oturum olmadan depoyu dolduramaz.

### 5. Koltuk API yüzeyi (`/v1`): varsayılan ret

Aynı dinleyicide `/v1/*`, loopback API'nin aynı sözleşmesi ve aynı yönlendiricisidir;
fark **dışarıdan eklenen bir izin listesidir**: her (yöntem, yol şablonu) çiftinin
açıkça `izinli` ya da `yasak` olduğu bir tablo kodda durur, tabloda olmayan her uç
(sonradan eklenenler dahil) koltuğa 404 döner. Bir test `docs/api/openapi.json`'daki her
işlemin tabloda sınıflandırıldığını zorlar.

| Grup | Koltuğa açık | Yalnız ana bilgisayar (koltuğa 404) |
|---|---|---|
| Sağlık, kimlik | `GET /v1/health`, `GET /v1/auth/status`, `POST /v1/auth/login`, `POST /v1/auth/logout`, `GET /v1/auth/me`, `POST /v1/auth/password`, `POST /v1/auth/totp/{begin,confirm,disable}` | `POST /v1/auth/setup`, `/v1/users*` |
| İş | `POST /v1/jobs`, `GET /v1/jobs/{id}` ve `/events`, `/glb`, `/validation`, `POST /v1/jobs/{id}/cancel` | — |
| Klinik | `GET,POST /v1/patients`, `GET,PUT /v1/patients/{id}`, `GET,POST,DELETE /v1/patients/{id}/consent`, `GET,POST /v1/patients/{id}/sessions`, `GET /v1/sessions/{id}`, `POST /v1/sessions/{id}/media`, `POST /v1/sessions/{id}/jobs`, `GET /v1/audit` | `DELETE /v1/patients/{id}` (imha), `GET /v1/patients/{id}/export` (arşiv) |
| Telefon/koltuk | `GET /v1/link/uploads` | `POST /v1/link/pairings`, `/v1/link/devices*`, `DELETE /v1/link/uploads/{id}` |
| Lisans | `GET /v1/license` | `POST /v1/license/{activate,refresh,deactivate}` |

Gerekçe: kullanıcı yönetimi, kalıcı imha, arşiv dışa aktarma ve cihaz/lisans yönetimi
çalınmış bir yönetici oturumunu kalıcı hesaba, toplu veri kaybına ya da koltuğun diskine
hasta arşivi yazmaya çevirirdi. Bunlar ana bilgisayardadır; sonradan koltuğa açılırsa
ek doğrulama (yeniden kimlik doğrulama) ile ve yeni ADR'yle açılır.

Koltuk yüzeyinin kuruluşu:

- **Kimlik denetimi olmadan kurulamaz:** kullanıcı yönetimi (`accounts`) yoksa koltuk
  yüzeyi oluşturulamaz (hata). **Kurulum modu yoktur:** `AfterSetup` yolları koltukta
  `Permission` gibi davranır (hesap kurulumu `allow_setup=false`); ana bilgisayarda hiç
  kullanıcı yokken oturum açılamadığı için bütün koltuk istekleri `401` döner. Kurulum
  yalnız ana bilgisayarda tamamlanır; koltuk bunu yapamaz.
- **Kabuk belirteci katmanı takılmaz** (cihaz belirteci dış katmanda doğrulanmıştır);
  kullanıcı oturumu ve izin denetimleri yollarda aynen durur.
- **Tarayıcı kaynaklı istek yok:** `Origin` başlığı olan istek `403`; CORS yoktur.
  **Host politikası:** `Host`, tam olarak `nasoframe-<id8>.local` (isteğe bağlı kapı)
  olmalıdır; koltuk vekili `Host`'u her zaman bu değerle yazar, asla `127.0.0.1`.
- Gövde sınırları API'nin kendisidir (1 MiB); yükleme parçaları 4 MiB sınırında kalır.
  Telefon yolundaki 16 KiB sınır `/v1` yüzeyine uygulanmaz.
- **Uygulama notu (yol şablonu):** `/v1/{*rest}` geçidi koltuk yönlendiricisini çağırmadan
  önce dıştaki `MatchedPath` uzantısını siler. Aksi hâlde axum iç içe yönlendiricilerin
  şablonlarını birleştirir (`/v1/{*rest}/v1/health`), izin tablosu hiçbir şablonu
  eşleştiremez ve her koltuk isteği 404 olurdu; erişim günlüğü de yanlış şablon yazardı.
  Geçit testi (`gateway_preserves_inner_matched_path`) bunu korur.
- `GET /v1/health` `seat_protocol` (tamsayı, bu ADR için `1`) taşır; koltuk, değerin
  tam eşitliğini ve `api_version` uyumunu bağlanırken denetler.

### 6. İptal ve kaynak bütçeleri

- **İptal anlamı:** iptal anında belirteç geçersiz olur, cihaza bağlı oturumlar düşer,
  yarım yüklemeler silinir; iptal sonrası başlayan her istek reddedilir. **Açık akışlar
  (SSE, indirme) cihaz başına iptal sinyaliyle en geç 5 saniyede kesilir.** Yazma ve
  yükleme, bugünkü kalıcı yazımdan önceki yeniden yetki denetimini korur. İptalden önce
  kabul edilmiş kısa bir istek tamamlanabilir (geri alınmaz); yıkıcı uçlar koltuğa kapalı
  olduğundan bu pencere dar tutulmuştur.
- **Bütçeler** (başlangıç değerleri; yük testiyle doğrulanır): cihaz başına en çok 12
  eşzamanlı istek (akışlar dahil), bunların en çok 4'ü SSE; aşımda `429` +
  `Retry-After: 1`. Ana bilgisayar geçidi ve koltuk vekili aynı değerleri uygular (vekil
  kendi önünde de 12/4 semaforu tutar; bütçe yanıt gövdesi bitene ya da bırakılana kadar
  sürer).
  Kimlik doğrulama başarısızlıkları için kaynak başına dakikada 30 sınırı: yalnız eksik,
  bozuk ya da bilinmeyen belirteç sayılır (geçerli belirteç ve eşleştirme sayılmaz);
  sınır aşılınca o kaynaktan **geçerli belirteç de** pencere bitene kadar (en çok 60 sn)
  `429` + `Retry-After: 60` alır; sayaç en çok 4096 kaynak tutar.
  Koltuk etkinken (bekleyen ya da etkin koltuk varken) bağlantı sınırı kaynak başına 16,
  toplam 64 (kimlik doğrulamadan önce de TLS 5 sn ve başlık 5 sn süreleriyle kesilir).
  Telefon ve eşleştirme için bugünkü sınırlar (8/32) koltuk yokken aynen geçerlidir.
  **Kapsam:** ana bilgisayardaki cihaz bütçesi ve iptalde yanıt kesme yalnız `/v1` yüzeyine
  uygulanır. Koltuğun `/link/v1/uploads*` istekleri bu bütçeye girmez; onları bağlantı
  sınırları (kaynak başına 16, toplam 64), gövde sınırları ve koltuk vekilinin kendi 12'lik
  semaforu sınırlar; iptalde yazım yetkisi diske yazmadan önce yeniden denetlenir (bölüm 4).
  Uyumlu bir koltuk vekili 12'yi aşmaz; bütçeyi yüklemelere de genişletmek açık karardır.

### 7. Koltuk istemcisi (`naso-seat`)

- **Kayıt:** sunucu kimliği, adresler, parmak izi, cihaz kimliği ve belirteç, işletim
  sistemi anahtar deposuyla korunan şifreli tek dosyada (`seat.bin`, `license.bin`
  deseni). Hasta verisi yazılmaz, günlüğe belirteç girmez.
- **Yerel vekil:** `127.0.0.1`'de rastgele kapı ve rastgele kabuk belirteci; arayüz
  bugünkü `__NASOFRAME_API__` ile ona bağlanır, arayüz kodu değişmez. WebView öz imzalı
  sertifikayı sabitleyemeyeceğinden TLS vekilde sonlanır.
  - **Önce yerel doğrulama, sonra iletme:** Host/Origin/CORS/kabuk belirteci
    korumaları loopback API ile aynı kod yolundan geçer (`naso-api` içinde yeniden
    kullanılabilir katman; kural çoğaltılmaz); doğrulanmamış istek asla ana bilgisayara
    cihaz belirteciyle gitmez.
  - **İstek yeniden kurulur, aktarılmaz:** hedef sabittir. Mutlak URI, `CONNECT`,
    `Upgrade`, çelişkili çerçeveleme (`Content-Length` + `Transfer-Encoding`), yinelenen
    güvenlik başlıkları reddedilir. `Authorization`, `Host`, `Origin`, `Referer`, çerez,
    hop-by-hop ve `Connection`'da adı geçen başlıklar atılır; cihaz belirteci ve sabit
    `Host` vekilce yazılır. Yalnız izinli başlıklar (`Content-Type`, `Content-Length`,
    `Accept`, `Last-Event-ID`, `X-NasoFrame-Session`, `Upload-Offset`) geçer. Yanıt
    başlıkları da süzülür. Gövdeler akış olarak iletilir (SSE, GLB, yükleme parçaları).
    Yönlendirme izlenmez.
  - Hata gövdeleri `ErrorInfo`'dur; iç ayrıntı ve adres sızmaz.
- **Sabitlenmiş TLS:** doğrulayıcı yalnız TLS 1.3 imzasını ve sertifikanın SPKI SHA-256
  özetini denetler; ad ve CA denetimi yoktur (`Host`/SNI `nasoframe-<id8>.local`). Özet
  uyuşmazsa bağlantı kurulmaz ve belirteç **hiçbir zaman gönderilmez**
  (`identity_changed`); **güven otomatik yenilenmez**: yeni bir parmak izi kabul edilmez,
  yeniden eşleştirme gerekir. Durum, uyuşmazlık sürdükçe kalır; özgün kimlik geri gelirse
  (ör. adresi başka bir makine geçici kullanmıştı) bir sonraki yoklamada kendiliğinden
  düzelir. Vekil her istek için yeni bir TLS bağlantısı kurar (`Connection: close`).
- **Adres bulma:** eşleştirmedeki adresler sırayla denenir; çalışmazsa mDNS ile sunucu
  kimliği (`id`) eşleşen ana bilgisayar aranır (yalnız özel/yerel adresler, en çok 8).
  **Adres yalnız başarılı sabitlenmiş TLS el sıkışmasından sonra** kaydedilir (sahte ilan
  kalıcı yanlış adres bırakamaz). mDNS yalnız adres bulur; güven parmak izindedir:
  **bulunan adreste parmak izi tutmazsa o adres yok sayılır** (sahte ilan ya da yeniden
  kullanılan adres, koltuğu `identity_changed`'a kilitleyemez; durum `unreachable` kalır).
  `identity_changed` yalnız kayıtlı adreslerden bildirilir.
- **Yerel uçlar** (yalnız `127.0.0.1`; ağa gitmezler): `GET /seat/v1/status` →
  `{status, device_name, server_id}`; `POST /seat/v1/pair {uri, device_name}` (eşleştirme
  teklifini işler, koltuğu `pending` yapar); `POST /seat/v1/forget` (kaydı siler,
  `unpaired`). Hepsi kabuk belirteci ister. `GET /seat/pairing` kendi eşleştirme sayfasını
  verir (belirteçsiz; yalnız Host/Origin korumalı; hiçbir sır içermez).
- **Durumlar:** `unpaired | pending | connected | unreachable | identity_changed |
  revoked | version_mismatch`. `revoked` yapışkandır (belirteç kalıcı geçersizdir;
  yalnız "eşleşmeyi kaldır" ve yeniden eşleştirme çıkarır); `unreachable` ve
  `identity_changed` yoklamayla düzelir. Vekil yalnız `connected` ve `unreachable`
  iken ana bilgisayara istek gönderir; diğer durumlarda yerel `ErrorInfo` döner.
  Yoklama 5 sn'de bir `GET /link/v1/me` (ve bağlanırken `GET /v1/health`) sorar;
  `api_version` ve `seat_protocol` tam eşit değilse `version_mismatch`.
- **Kip işareti:** koltuk kipi açık bir `mode.json` işaretiyle belirlenir; işaret
  bozuksa ya da okunamazsa uygulama sessizce ana bilgisayar kipine **geçmez**
  (başlatma hatası). `seat.bin` kaybolursa ya da çözülemezse (bozuk dosya, başka anahtar,
  kaybolmuş anahtar deposu girdisi) koltuk `unpaired` açılır ve yeniden eşleştirme istenir;
  çözülemeyen dosya silinmez, `seat.bin.invalid` adıyla kenara alınır.

### 8. Masaüstü kabuğu

İki kip: `mode.json` koltuk diyorsa koltuk kipi (`Host::start` çağrılmaz; depo, işçi,
model ve lisans açılmaz; yalnız vekil ve eşleştirme sayfası çalışır); dosya yoksa bugünkü
ana bilgisayar kipi (eski kurulumlar etkilenmez); dosya bozuksa başlatma hatası.

- **Kip seçimi:** `NasoFrame --seat` kipi koltuğa çevirir, `NasoFrame --host` ana
  bilgisayara döndürür (ikisi birlikte verilemez); kip işareti kalıcıdır. `--seat`,
  veri dizininde ana bilgisayar depolarının kilit dosyalarından (`jobs`, `clinic`,
  `files`, `users`, `link` `.lock`) biri varsa **reddedilir** ("Bu bilgisayarda ana
  bilgisayar verisi var"): dolu bir ana bilgisayar yanlışlıkla koltuğa çevrilemez.
  (Veri dizini boş mu diye bakılmaz: WebView profili dizini zaten doldurur.) `--host`
  koltuk eşleştirme kaydını diskte bırakır; kaydı kaldırmak "Eşleşmeyi kaldır" ile
  (`seat.bin` silinir) yapılır. Kip değişimi açık, onaylı bir kullanıcı işlemidir.
- **Pencereler (koltuk kipi):** `seat-pairing` (vekilin `GET /seat/pairing` sayfası) ve
  `main` (uygulama arayüzü; kurulumda **gizli** oluşturulur, çünkü Windows'ta pencere
  olay işleyicisinden WebView kurmak risklidir). Eşleştirme sayfası kabuğun Tauri
  komutları değil, vekilin sunduğu küçük bağımsız bir HTML sayfasıdır (dış kaynak yok;
  CSP `script-src`/`style-src` için sha256 özetleri; `connect-src 'self'`); arayüz
  ekibinin (SAD-12) ekranı gelince onun yerini alır, yerel uçlar aynı kalır. Her iki
  pencerenin `window.__NASOFRAME_API__` nesnesi yalnız kendi kaynağı için tanımlanır
  (`seat-pairing` için vekil kaynağı, `main` için uygulama kaynakları); eşleştirme
  penceresi yalnızca tam `http://127.0.0.1:<kapı>/seat/pairing` adresine gezinebilir ve
  yeni pencere açamaz.
- **Durum → pencere:** `connected`: ana pencere gösterilir (gizliyse önce yeniden
  yüklenir; gizli yüklenen arayüz vekil hazır olmadan istek atmış olabilir), sonra
  eşleştirme penceresi gizlenir. `unreachable`: pencerelere dokunulmaz (arayüz kendi
  hata durumunu gösterir). `unpaired | pending | identity_changed | revoked |
  version_mismatch`: eşleştirme penceresi gösterilir, sonra ana pencere gizlenir
  (hiçbir anda iki pencere birden görünmez kalmaz).
- **Yaşam döngüsü:** ikinci başlatma görünür `main`'i, yoksa `seat-pairing`'i öne
  getirir (bağlantı yokken gizli ana pencere açılmaz). Koltuk kipinde son görünür pencere
  kapanınca uygulama çıkar (gizli pencere yüzünden süreç görünmez kalmaz). Çıkışta vekil
  ve yoklama durdurulur, depo kilidi bırakılır.

### 9. Lisans

Yalnız ana bilgisayar etkinleştirilir. **Etkin + bekleyen koltuk sayısı `seats − 1`'i
aşamaz** (ana bilgisayar da bir koltuktur; çıkarma taşmasızdır). Sınır, eşleştirme
açılırken, bekleyen koltuk oluşurken ve onay anında, çekirdek kilidi altında sayılır;
süresi dolan bekleyen kayıtlar sayımdan önce temizlenir. Lisans denetimi kapalıysa
(geliştirme derlemesi) sınır yoktur; lisans yok/süresi dolmuşsa yeni koltuk
**onaylanmaz** (var olanlar çalışır, yeni iş zaten lisansla engellenir); lisans
küçülürse var olan erişim korunur, yeni onay durur. `seats = 1` lisansta koltuk
eşleştirmesi açılmaz.

Bilinçli sadeleştirme: sınır yerelde uygulanır; aynı lisansla birden çok ana bilgisayar
kuran bir klinik toplamda `seats`'i aşabilir. Sunucu tarafı koltuk sayımı (kullanım
sayacıyla birlikte) SAM-20 kapsamındadır.

### 10. Denetim ve günlük

Denetim kaydına koltuk kimliği bu sürümde **eklenmez** (sözleşme alanı = yeni sürüm +
ADR); erişim günlüğü yalnız yol şablonu, yöntem, durum ve süreyi yazar (hasta verisi ve
belirteç yok). Denetim kaydına koltuk kimliği açık iştir.

## Sonuçlar

- Koltuk eklemek ana bilgisayarda yeni bir ağ yüzeyi açar: kimlik doğrulamadan önceki
  yüzey bugünküyle aynıdır (`pair` ve belirteç denetimi); sonrası, izin listesiyle
  daraltılmış API'dir. Koruma katmanları: etkin koltuk, cihaz belirteci, cihaza bağlı
  kullanıcı oturumu, rol, varsayılan ret, bütçeler ve hızlı iptal.
- Hasta verisi koltuğun belleğine ve WebView'ine iner. Koltuk bilgisayarının fiziksel
  güvenliği (ekran kilidi, disk şifreleme) kliniğin sorumluluğudur; EULA ve KVKK
  kılavuzuna yazılmalıdır. Yanıtlar `Cache-Control: no-store` taşır; WebView
  profilinin diske hasta verisi yazmadığı gerçek makinede doğrulanmalıdır (doğrulanmadı).
- İki koltuk aynı hastayı aynı anda düzenlerse son yazan kazanır; API'de sürüm denetimi
  yok (açık iş). GPU ve kuyruk tektir; işler sıraya girer.
- Çalınmış koltuk: belirteç tek başına veri okutmaz (oturum şart ve cihaza bağlı);
  yönetici iptal eder, akışlar kapanır. Çalınmış koltukta açık kullanıcı oturumu 15
  dakika boşta düşer.
- Son eşleşmiş cihaz iptal edilince dinleyici kapanır (bölüm 2'deki kural; telefonlarda da
  böyledir). Başka cihaz ya da açık eşleştirme yoksa iptal edilen tek koltuk `revoked`
  yerine `unreachable` görür ve yeni bir eşleştirme dinleyiciyi açana kadar böyle kalır;
  erişimi yine de yoktur. İptal bildiriminin görünmesi için kısa bir bekleme süresi
  eklemek ayrı bir iyileştirmedir (açık kararlar).
- Ana bilgisayarın kimliği (sertifika) yedekten geri yüklenmez (ADR 0015); geri yükleme
  sonrası koltuklar yeniden eşleşir.
- Güvenlik duvarında yeni kural gerekmez (aynı kapı); macOS koltukta "yerel ağ" izni
  isteyebilir. Klinik Wi-Fi'ı istemci yalıtımı yapıyorsa koltuk bağlanamaz (kablolu ağ).
- Doğrulanmayan: gerçek iki makine, Windows güvenlik duvarı ve mDNS, kabuğun koltuk kipi
  (derlenir ve clippy'den geçer; çalıştırılamaz), WebView diski, bütçe değerlerinin
  yük altındaki davranışı.

## Açık kararlar

- Sunucu tarafı koltuk sayımı ve kullanım sayacı (SAM-20).
- Denetim kaydına koltuk kimliği (`contracts` sürüm artışı).
- Eşzamanlı yazma için sürüm denetimi (`If-Match`) ve çatışma yanıtı — API işi.
- HTTP/2 ile tek bağlantıda çoklama (bugün HTTP/1.1; bütçeler bunun için konuldu).
- Koltuktan imha/arşiv dışa aktarma gerekirse yeniden kimlik doğrulamalı ayrı ADR.
- Koltuktan yüklemenin arayüzü (SAD-12): protokol hazır, ekran yok.
- Cihaz belirteci için bellek içi arama önbelleği (bugün her istek cihaz kayıtlarını
  çözerek tarar; koltuk sayısı küçük, yük testinde ölçülecek).
- Vekil her istek için yeni TLS bağlantısı kurar (bağlantı havuzu yok); LAN'da maliyeti
  küçüktür, yük testinde ölçülecek.
- Kayıtlı bir koltuk açılırken ilk yoklama bitene kadar eşleştirme penceresi kısa süre
  ("bekleniyor") görünür; açılışta pencereyi geciktirmek cilâ işidir.
- Koltukta yıkıcı uçlar (imha, arşiv dışa aktarma) gerekirse yeniden kimlik doğrulamalı
  adım ve yeni ADR gerekir (yukarıdaki "Koltuktan imha" maddesi).
- Son cihaz iptalinden sonra dinleyiciyi kısa bir süre açık tutmak (iptal edilen tek koltuk
  `revoked` görsün diye): `reconcile` kuralını değiştirir, telefonları da etkiler.
- Koltuk yüklemelerini (`/link/v1/uploads*`) ana bilgisayardaki cihaz başına 12 istek
  bütçesine ve iptalde yanıt kesmeye katmak (bugün yalnız `/v1` yüzeyi kapsanır, bölüm 6).

## Değerlendirilen alternatifler

- **Her koltuk kendi deposu + eşitleme:** reddedildi. Çakışma çözümü, hasta verisinin
  çoğalması ve KVKK imhasının zorlaşması; plan "bir makine işlem sunucusu" der.
- **Koltukta WebView'in doğrudan ana bilgisayara bağlanması:** reddedildi. Öz imzalı
  sertifikanın parmak izi tarayıcı katmanında sabitlenemez; kullanıcıya sertifika
  güvenme ya da işletim sistemi güven deposuna ekleme yaptırmak gerekir.
- **Karşılıklı TLS (istemci sertifikası):** ADR 0015 ile aynı gerekçeyle reddedildi;
  cihaz belirteci, masaüstü onayı, iptal ve cihaza bağlı oturum yeterli.
- **Ayrı kapı/sertifika/depo:** reddedildi. Tek kimlik ve tek güvenlik duvarı kuralı
  daha sade; yüzey ayrımı zaten cihaz türüyle yapılıyor.
- **"Tüm API − yasak liste":** reddedildi (inceleme bulgusu). Yeni bir uç kendiliğinden
  LAN'a çıkardı; bunun yerine varsayılan ret ve OpenAPI'ye karşı tablo testi.
- **Koltuk yüklemelerini yalnız cihaz belirteciyle bırakmak:** reddedildi; çalınmış
  belirteç kullanıcı oturumu olmadan depoyu doldurabilirdi.
- **Koltuk sayısını yalnız lisans sunucusunda saymak:** SAM-20'ye bırakıldı; protokol
  değişikliği ve kullanım sayacı gerektirir.
- **Eşleştirme sayfasını Tauri komutlarıyla kabuğa gömmek:** reddedildi. Komutlar
  kabuğa yeni bir IPC yüzeyi ve yetki açar; vekilin kendi sayfası ise tek kaynaklı,
  CSP özetli ve API'yle aynı belirteç/Host/Origin korumasındadır; SAD-12 ekranı da aynı
  yerel uçları kullanır.
- **Bulunan (mDNS) adreste parmak izi uyuşmazlığını `identity_changed` saymak ve
  durumu yapışkan tutmak:** reddedildi. LAN'daki sahte bir ilan ya da DHCP ile başka
  makineye geçen adres bütün koltukları kalıcı olarak kilitlerdi; güven yine
  parmak izindedir, uyuşmayan adres yalnız yok sayılır.

## Kabul testi

- **Otomatik** (`crates/seat/tests/two_machines.rs`): ayrı veri dizinleri, ayrı
  depolar ve ayrı TLS kimlikleriyle bir ana bilgisayar ile bir koltuk, gerçek TCP/TLS
  üzerinden; makinenin loopback olmayan özel (LAN) adresi varsa onun üzerinden bağlanır.
  Kapsam: koltuk eşleştirme ve onay; yanlış tür ve yanlış kod reddi (kod tüketilmez);
  parmak izi uyuşmazlığı; telefon belirtecinin `/v1`'e erişememesi; oturumsuz yüklemenin
  reddi; başka cihazın oturumunun reddi; yasak uçların 404'ü; hasta → seans → medya
  yükleme → iş → SSE ilerleme → GLB indirme; koltuk sınırı; iptalle açık akışın
  kapanması; bütçe aşımında 429; `Origin` ve yanlış `Host` reddi.
- **Elle, sürüm kapısı** (`docs/operasyon/cok-koltuk-kabul.md`): gerçek iki bilgisayar,
  klinik ağı, güvenlik duvarı ve mDNS ile aynı senaryo. Otomatik test güvenlik duvarını,
  mDNS'i, gerçek ağ kartını, WebView sabitlemesini ve anahtar deposunu sınamaz.

## İnceleme notları

Taslak iki bağımsız dış modele (GPT-6-Astra, DeepSeek V4.1 Flash) salt-okunur
eleştirtildi; ikisi de ince vekil mimarisini doğru buldu. Bulgular bu metne işlendi:
`/v1` için varsayılan ret izin listesi ve kurulum modunun kapatılması; türün teklif →
kayıt → istek boyunca taşınması ve kodun tüketilmeden önce karşılaştırılması; cihaza
bağlı oturumlar ve koltuk yüklemelerinde oturum şartı; iptal sinyali ve akış kesme;
yıkıcı uçların yalnız ana bilgisayara alınması; LAN `Host` politikası; eşleştirmede
SPKI doğrulaması; koltuk için 30 gün boşta süresi; lisans sınırının kilit altında
sayılması; vekil istek yeniden kurma kuralları; kaynak bütçeleri; kip işareti.
