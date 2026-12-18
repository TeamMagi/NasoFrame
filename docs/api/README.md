# Yerel API

`GET /v1/health` yanıtı `status`, `api_version`, `schema_version` ve
`seat_protocol` alanlarını içerir. Koltuk protokol sürümü bu sürümde 1'dir.
Kullanıcı oturumları açıldıkları cihazla sınırlıdır; loopback ve diğer
koltuklarda kullanılamaz. Cihaz iptali o cihazın kullanıcı oturumlarını düşürür.
`AppState::seat_session_gate()` koltuk yüklemeleri için cihaz ve `ManagePatient`
iznini denetler; kimlik servisi yoksa `None` döner. Koltuk yüzeyinde kurulum
modu kapalıdır. Eşleştirme gövdesi 1 MiB sınırını aşarsa JSON 413 döner.
Telefon onayı lisans durumunu okumaz; koltuk onayı güncel koltuk sınırını denetler.

Lisans yönetimi `AppState::with_license(LicenseHandle::new(control))` ile açılır.
`LicenseControl`, `LicenseManager<S, T>` tarafından uygulanır; tutamaç her çağrıyı
ortak kilit altında `spawn_blocking` ile çalıştırır ve zamanı Unix saniyesi olarak
sistem saatinden alır. Lisans yöneticisi async iş parçacığında çalıştırılmaz.

| Yöntem ve yol | Kurulum sonrası kullanıcı yetkisi | Başarı yanıtı |
|---|---|---|
| `GET /v1/license` | `ViewJob` | 200 `LicenseResponse`; her zaman tanımlı |
| `POST /v1/license/activate` | `ManageLicense` | 200 `LicenseResponse` |
| `POST /v1/license/refresh` | `ManageLicense` | 200 `LicenseResponse` |
| `POST /v1/license/deactivate` | `ManageLicense` | 200 `LicenseResponse` |

Tutamaç yoksa GET yalnız `{"state":"disabled"}` döndürür, POST yolları 404 döner.
Etkinleştirme `{"license_key":"NF-XXXXX-XXXXX-XXXXX-XXXXX"}` gövdesi alır;
`LicenseActivateRequest` bilinmeyen alanları reddeder. Bozuk anahtar 400
`invalid_input` döner. Anahtar metni sıfırlanan bellekte ayrıştırılır ve loglanmaz.
Yenileme ve bırakma gövde gerektirmez. `LicenseResponse.state` değerleri:
`disabled`, `missing`, `valid`, `expired`, `offline_too_long`, `clock_rolled_back`,
`wrong_install`, `invalid`. Yalnız `valid` yanıtında `clinic_name`, `seats`,
`expires_at`, `offline_until` bulunur; zamanlar Unix saniyesidir. Lisans kimliği,
kurulum anahtarı ve belirteç hiçbir yanıtta dönmez.

Kullanıcı yönetimi kapalıyken veya kurulum modunda kullanıcı oturumu gerekmez.
Kurulumdan sonra bütün roller GET yapabilir; POST uçları yalnız adminindir.
Oturumsuz istek 401 `unauthorized`, yetkisiz rol 403 `forbidden` alır.
Kabuk belirteci, Host/Origin, CORS ve `Cache-Control: no-store` kuralları ortaktır.

`POST /v1/jobs`, tutamaç varsa kuyruk kabulü ve telefon yüklemesi bağlamadan
**önce** lisans durumunu denetler. `Disabled` ve `Valid` devam eder; diğer
durumlar 403 `forbidden`, `Lisans geçerli değil.` döndürür ve iş kuyruğa girmez.
Bu denetimde yönetici hatası 500 `internal` döner. Mevcut işlerin okunması,
GLB erişimi, iptal ve silme lisansa bağlanmaz; klinik verisine erişim korunur.

Lisans uçlarında hata eşlemesi:

| Yönetici hatası | HTTP / kod | İleti |
|---|---|---|
| `Storage`, `InvalidRecord`, `InvalidServerKey`, `RandomUnavailable` | 500 `internal` | İç hata. |
| `Transport`, `Http(5xx)` | 503 `internal`, yeniden denenebilir | Lisans sunucusuna erişilemedi, biraz sonra yeniden deneyin. |
| `Http(429)` | 429 `internal`, yeniden denenebilir | Çok fazla lisans isteği; biraz sonra yeniden deneyin. |
| `Http(404)` | 404 `not_found` | Lisans anahtarı bulunamadı. |
| `Http(403)` | 403 `forbidden` | Lisans reddedildi (iptal edilmiş ya da süresi dolmuş). |
| `Http(409)` | 409 `conflict` | Koltuk sınırı dolu. |
| `Http(425)` | 409 `conflict`, yeniden denenebilir | Aynı istek az önce işlendi; birkaç saniye sonra yeniden deneyin. |
| `AlreadyActive` | 409 `conflict` | Etkin lisans var; değiştirmek için önce bırakın. |
| Diğer `Http`, `InvalidResponse` | 502 `internal` | Lisans sunucusu isteği reddetti; bilgisayar saatini denetleyin. |
| `TokenRejected` | 409 `conflict` | Lisans belirteci kabul edilmedi; bilgisayar saatini denetleyin. |
| `Missing` | 409 `conflict` | Etkin lisans yok. |

429 ve 503 yanıtlarında `retryable: true`, `Retry-After: 5`; diğerlerinde
`retryable: false` döner. Hatalar hasta verisi, anahtar ve sunucu gövdesi içermez.

Cihaz yönetimi `AppState::with_link(Arc<LinkService>)` ile açılır; servis
verilmezse aşağıdaki yollar bulunmaz (404). Ana süreç servisi ortak medya
deposu ve veri dizinindeki şifreli `LinkStore` ile kurar, kapanışta durdurur.
`Host::start_with_link_config` testlerde `bind_addr: 127.0.0.1:0` ve
`mdns: false` enjekte etmeye izin verir; `Host::start` üretim varsayılanlarını kullanır.

| Yöntem ve yol | Kullanıcı yetkisi | Başarı yanıtı |
|---|---|---|
| `POST /v1/link/pairings` | `ManageDevices` | 200 `{uri, svg, expires_at}` |
| `GET /v1/link/devices` | `ManageDevices` | 200 `DeviceInfo[]` |
| `POST /v1/link/devices/{id}/approve` | `ManageDevices` | 204 |
| `DELETE /v1/link/devices/{id}` | `ManageDevices` | 204 |
| `GET /v1/link/uploads` | `ViewJob` | 200 `UploadInfo[]` |
| `DELETE /v1/link/uploads/{id}` | `DeleteUpload` | 204 |

`POST /v1/link/pairings` gövdesiz gönderildiğinde telefon eşleştirmesi başlatır.
İsteğe bağlı JSON gövdesindeki `kind`, `phone` veya `seat` olabilir; boş nesne
telefon kabul edilir. Dolu gövde `Content-Type: application/json` gerektirir;
geçersiz JSON, bilinmeyen alan veya geçersiz tür 400, yanlış içerik türü 415 döner.
Telefon teklifi `v: 1` olup `kind` içermez; koltuk teklifi `v: 2` ve `kind: seat`
taşır. Cihaz listesinde her kayıt zorunlu `kind` alanını (`phone`/`seat`) içerir;
platformlar `ios`, `android`, `windows`, `macos` değerleridir.

Ana bilgisayar lisansın bir koltuğunu kullanır; bekleyen ve etkin ek koltuklar
kalan sınırı paylaşır. Sınır dolduğunda koltuk eşleştirme ve onayı 409
(`conflict`, yeniden denenemez) döner. Geçersiz veya eksik lisans durumu ek
koltuğa izin vermez; lisans tutamacı yoksa ya da lisans devre dışıysa sınır yoktur.
Telefon eşleştirmesi ve onayı koltuk sınırından etkilenmez.

Kurulum modunda kullanıcı oturumu istenmez. Kullanıcı oluşturulduktan sonra
cihaz yönetimi yalnız adminindir; yüklemeleri bütün roller görür, admin ve
hekim silebilir. Kabuk belirteci, Host/Origin ve CORS denetimleri diğer
uçlarla ortaktır; bağlantı servisi açıkken CORS DELETE yöntemine izin verir.
Eşleştirme yanıtı tek kullanımlık gizli kod içeren URI ve QR SVG taşır,
`Cache-Control: no-store` ile döner. Süreler Unix saniyesidir. Cihaz ve yükleme
yanıtlarında belirteç özeti, sertifika anahtarı ve parça kimlikleri bulunmaz.
Bilinmeyen veya biçimsiz kayıt kimliği 404, kapalı servis/ağ/depo hatası
503 (`Retry-After: 5`), kripto/yapılandırma hatası ayrıntısız 500 döner.

`POST /v1/jobs`, lisans denetiminden sonra medyadaki tamamlanmış telefon
yüklemelerini `bind_for_job` ile bağlar ve kuyruğa gönderir. Kuyruk isteği
reddederse bağlama geri alınır. Bağlanan yükleme 30 günlük temizliğe girmez
ve yükleme kaydı silinse bile dosyası korunur. İstemci bağlantısı kesilse de
kabul/bağlama ve gerekirse geri alma görevi tamamlanır. İş ve telefon depoları
arasında ortak işlem yoktur; geri alma hatası API'ye yansır.

## Koltuk yüzeyi ve koltuk yerel yolları (ADR 0022)

Çok koltuklu klinikte ikinci bir bilgisayar (koltuk), ana bilgisayarın `naso-link`
dinleyicisine `kind: seat` cihazı olarak eşleşir ve aynı `/v1` sözleşmesini klinik ağı
üzerinden kullanır. Koltuk yüzeyi loopback API'nin aynı yönlendiricisidir; fark, dışarıdan
eklenen **varsayılan ret izin listesidir**: `openapi.json`'daki her işlem koltuğa `izinli`
ya da `yasak` olarak sınıflandırılır (bir test bunu zorlar); yasak ve tabloda olmayan uçlar
koltuğa 404 döner. Yalnız ana bilgisayara ait uçlar: `POST /v1/auth/setup`, `/v1/users*`,
`DELETE /v1/patients/{id}`, `GET /v1/patients/{id}/export`, `POST /v1/link/pairings`,
`/v1/link/devices*`, `DELETE /v1/link/uploads/{id}` ve `POST /v1/license/{activate,refresh,deactivate}`.

Koltuk istekleri `https://<ana-bilgisayar>:47821/v1/...` adresine TLS 1.3 ile, sabitlenmiş
SPKI parmak iziyle gider ve iki katmanlı yetki taşır: cihaz belirteci
(`Authorization: Bearer`) ve kullanıcı oturumu (`X-NasoFrame-Session`); oturum açıldığı
cihaza bağlıdır, iptalde düşer. `Host` başlığı tam olarak `nasoframe-<id8>.local`
(isteğe bağlı kapı) olmalıdır; `Origin` başlığı olan istek 403 alır, CORS yoktur.
Koltuk yüzeyinde kurulum modu yoktur: ana bilgisayarda hiç kullanıcı yokken bütün koltuk
istekleri 401 döner. Cihaz başına en çok 12 eşzamanlı istek ve 4 SSE akışı vardır; aşım
429 ve `Retry-After: 1` alır. Kimlik doğrulaması başarısız olan kaynak, dakikada 30 denemeden
sonra (geçerli belirteçle bile) 429 ve `Retry-After: 60` alır. Cihaz iptali açık akışları
en geç 5 saniyede keser. Koltuk yükleme uçları (`/link/v1/uploads*`) ayrıca cihaza bağlı
geçerli bir kullanıcı oturumu ve `ManagePatient` izni ister.

Koltuk uygulaması (`naso-seat`) `127.0.0.1` üzerinde rastgele kapıda yerel bir vekil açar:
arayüz `/v1` isteklerini ona gönderir, vekil bunları cihaz belirteciyle ana bilgisayara
iletir (istemcinin kendi `Authorization` başlığı atılır, yanıt başlıkları süzülür). Yerel
yollar kabuk belirteci (`Authorization: Bearer`) ve ortak Host/Origin/CORS denetimleri ister;
tek istisna eşleştirme sayfasıdır.

| Yöntem ve yol | Yanıt |
|---|---|
| `GET /seat/v1/status` | 200 `{status, device_name, server_id}`; `status`: `unpaired`, `pending`, `connected`, `unreachable`, `identity_changed`, `revoked`, `version_mismatch` |
| `POST /seat/v1/pair` | Gövde `{uri, device_name}` (16 KiB sınırı, bilinmeyen alan 400); 200 durum gövdesi (`pending`). 400 geçersiz bağlantı veya ad, 403 kod ya da parmak izi reddedildi, 409 koltuk sınırı ya da zaten eşleşmiş, 413 gövde büyük, 429 + `Retry-After: 60`, 503 ana bilgisayara ulaşılamıyor |
| `POST /seat/v1/forget` | 204; eşleştirme kaydını siler (durum `unpaired`) |
| `GET /seat/pairing` | Eşleştirme sayfası; belirteç istemez, yalnız kendi betiği ve stili çalışır (CSP) |

`revoked` kalıcıdır; yeniden eşleştirme için önce `forget` çağrılır. `identity_changed`
yalnız kayıtlı adreslerde parmak izi uyuşmazlığında bildirilir ve özgün kimlik geri gelince
kendiliğinden düzelir; mDNS ile bulunan adreste uyuşmazlık yok sayılır (`unreachable`) ve
güven kendiliğinden yenilenmez. Koltuk uygulaması kipi (`--seat`/`--host`) ve pencere
akışı için [ADR 0022](../adr/0022-cok-koltuklu-klinik.md) bölüm 8'e bakın.

## Klinik (hasta, rıza, seans, dışa verme, denetim)

Masaüstü, klinik uçlarını `AppState::with_clinic(...)` ile loopback adresinde
açar. İstekler kabuk belirteci için `Authorization: Bearer` ve kullanıcı oturumu
için `X-NasoFrame-Session` taşır. Kurulum sırasında da kullanıcı oturumu gerekir.
Yeni hasta, rıza, seans ve seans işi kimlikleri 32 küçük harfli onaltılık haneden
oluşur.

| Yöntem ve yol | Kullanıcı yetkisi | Başarı yanıtı |
|---|---|---|
| `GET /v1/patients` | asistan, hekim, admin | 200 `Patient[]` |
| `POST /v1/patients` | asistan, hekim, admin | 201 `Patient` |
| `GET /v1/patients/{id}` | asistan, hekim, admin | 200 `Patient` |
| `PUT /v1/patients/{id}` | asistan, hekim, admin | 200 `Patient` |
| `DELETE /v1/patients/{id}` | hekim, admin | 204 |
| `GET /v1/patients/{id}/consent` | asistan, hekim, admin | 200 `Consent[]` |
| `POST /v1/patients/{id}/consent` | asistan, hekim, admin | 201 `Consent` |
| `DELETE /v1/patients/{id}/consent` | asistan, hekim, admin | 204 |
| `GET /v1/patients/{id}/sessions` | asistan, hekim, admin | 200 `Session[]` |
| `POST /v1/patients/{id}/sessions` | asistan, hekim, admin | 201 `Session` |
| `GET /v1/sessions/{id}` | asistan, hekim, admin | 200 `Session` |
| `POST /v1/sessions/{id}/media` | asistan, hekim, admin | 200 `Session` |
| `POST /v1/sessions/{id}/jobs` | asistan, hekim, admin | 202 `JobStatusResponse`, `Location` |
| `GET /v1/patients/{id}/export` | hekim, admin | 200 `application/x-tar` |
| `GET /v1/audit` | admin | 200 `AuditEntry[]` |

Hasta oluşturma ve `PUT` için `full_name` zorunludur. `file_number` ve
`birth_year` verilmediğinde `null` kaydedilir. Sunucu `id` ve `created_at`
alanlarını üretir. Hasta imhası bağlı rıza, seans, medya ve iş kayıtlarını
temizler. Başka hastaların seanslarına bağlı ortak medya korunur. Temizlik
yarıda kalırsa aynı silme isteğiyle veya masaüstü yeniden açıldığında sürer.

Rıza gövdesi `text_version`, seans gövdesi isteğe bağlı `label` alanını taşır.
Rıza silme tüm etkin rızaları geri alır ve tekrarlandığında da 204 döner. Medya
ekleme depolanmış bir `file_id`, `kind` ve isteğe bağlı `view` alır. Aynı
medyayı tekrar eklemek 200 döndürür. Tür veya görünüm çelişirse ya da seans 64
medya girdisine ulaştıysa 409 döner.

Seans işi isteği `quality` alanını taşır. Sunucu etkin rızayı ve kurulumda
etkinleştirilmiş lisans denetimini uygular. Seansın medyası yoksa 400, etkin
rıza veya lisans yoksa 403, seans 256 işe ulaştıysa 409 döner. Başarılı yanıt,
`Location` başlığında `/v1/jobs/{job_id}` yolunu verir.

`GET /v1/patients/{id}/export` tek `application/x-tar` arşivi döndürür ve
`Content-Disposition: attachment; filename=nasoframe-patient.tar` taşır. Arşivde
`schema_version: 1` taşıyan `records.json` (`patient`, `consents`, `sessions` ve
`JobStatusResponse` listesi olarak `jobs`), `media/{file_id}` dosyaları ve varsa
`results/{job_id}.glb` sonuçları bulunur. Dışa verme denetime yazılır.

`GET /v1/audit` yalnız adminindir ve en yeniden eskiye döner. `before` bu sıradan
küçük girdileri seçer. `limit` varsayılan olarak 100, en çok 500 girdidir.
Girdiler sıra, zaman, kullanıcı kimliği, eylem, nesne kimliği ve sonuç taşır.

Dolu kuyruk veya geçici temizlik hatası 503 döndürür. `Retry-After` başlığı
yeniden denemeden önce beş saniye beklenmesini belirtir.

[openapi.json](openapi.json), yerel HTTP/SSE API'sinin elle yazılmış OpenAPI 3.1.0 sözleşmesidir. Alanlar Rust sözleşmelerinden ve serde çıktısından alınır; örnekler sentetiktir.

Belgeyi Swagger Editor'a aktarabilir veya depo kökünde şu komutla görüntüleyebilirsiniz (araç kurulumu ve görüntüleme ağ gerektirebilir):

```sh
npx @redocly/cli preview-docs docs/api/openapi.json
```

Sahte hattı kullanan `naso-api-dev` geliştirme sunucusunu depo kökünde başlatın:

```sh
cargo run -p naso-api
```

Varsayılan adres `http://127.0.0.1:48080`'dir; sunucu yalnız loopback adreslerini kabul eder. Ek tarayıcı kaynakları `NASO_API_ORIGINS` içinde virgülle ayrılır.

Oturum belirteci `NASO_API_TOKEN` ile verilir (32–256 karakter, ör. `openssl rand -hex 32` çıktısı). Ayarlanınca bütün istekler `Authorization: Bearer <belirteç>` ister (CORS ön kontrolü hariç), eksik ya da yanlış belirteç 401 alır. Ayarlanmazsa kabuk belirteci denetimi kapalıdır; bu yalnız sentetik veriyle geliştirme içindir.

Kullanıcı yönetimi `AppState::with_auth` ile yapılandırıldığında aşağıdaki akış açılır; yukarıdaki `naso-api-dev` şu anda kullanıcı servisini yapılandırmaz ve bu uçları sunmaz. Kabuk belirteci açıksa bu akıştaki isteklerde de `Authorization` başlığı gerekir.

1. `GET /v1/auth/status` ile `setup_required` durumunu okuyun. Hiç kullanıcı yokken iş uçları kullanıcı oturumu istemez.
2. `POST /v1/auth/setup` ile `username`, `display_name` ve `password` göndererek ilk yöneticiyi oluşturun. Bu işlem oturum açmaz ve yalnız kurulum modunda kullanılabilir.
3. `POST /v1/auth/login` ile `username` ve `password` gönderin; 2FA etkinse `code` da ekleyin. Yanıttaki `session` değerini sonraki korunan isteklere `X-NasoFrame-Session` başlığıyla ekleyin. Eksik ikinci faktör `401 second_factor_required` döndürür.
4. Kurulumdan sonra iş uçları oturum ve ilgili rol yetkisini ister. `GET /v1/auth/me` geçerli kullanıcıyı gösterir; `POST /v1/auth/logout` oturumu kapatır. Kullanıcı yönetimi `/v1/users` üzerinden yöneticiye açıktır.

`401 unauthorized` geçersiz veya süresi dolmuş kullanıcı oturumunu, `403 forbidden` yetki eksikliğini belirtir. Kullanıcı oturumu hatalarında `WWW-Authenticate: NasoFrame-Session`, kabuk belirteci hatasında `Bearer` döner. Ayrıntılar [ADR 0016](../adr/0016-kullanicilar-ve-lisans.md) ve OpenAPI belgesindedir.

Windows'ta iş deposu `%LOCALAPPDATA%\NasoFrame\dev`, macOS'ta `~/Library/Application Support/NasoFrame/dev` altındadır. Başka bir depo dizini için `NASO_JOB_STORE_DIR` ayarlanabilir. İşler ve GLB sonuçları yeniden açılışta aynı iş kimlikleriyle erişilebilir. Kesintiyle yarım kalan işler baştan işlenir ve kaydedilmiş iptal istekleri tamamlanır. Linux ve WSL'de geliştirme sunucusu bellek içi kuyruğu kullanır. Depo ayrıntıları [ADR 0007](../adr/0007-kalici-is-deposu.md) içinde yer alır.

Sağlık, iş oluşturma ve SSE örnekleri (sh/WSL; Windows'ta `curl.exe` kullanın). Belirteç açıksa her komuta `-H "Authorization: Bearer $NASO_API_TOKEN"` ekleyin:

```sh
curl -i http://127.0.0.1:48080/v1/health
curl -i http://127.0.0.1:48080/v1/jobs \
  -H 'Content-Type: application/json' \
  --data '{"schema_version":1,"quality":"fast","media":[{"file_id":"dosya-1","kind":"photo","view":"front"}]}'
# JOB_ID yerine oluşturma yanıtındaki job_id değerini yazın.
curl -N http://127.0.0.1:48080/v1/jobs/JOB_ID/events
curl -i http://127.0.0.1:48080/v1/jobs/JOB_ID/validation
```

`GET /v1/jobs/{job_id}/validation`, kaydedilmiş `CaptureValidation` raporunu
`200 application/json` olarak döndürür; işin tamamlanması gerekmez. Raporda
`schema_version`, `photos` (`PhotoInfo`) ve `issues` (`ValidationIssue`) bulunur.
`IssueCode` bulgunun türünü, `Severity` ise `warning` veya `blocking` etkisini
belirtir. `ViewLabel`, istenen ve algılanan görünümü taşır; açılar derece,
görüntü boyutları ve kamera içselleri (`Intrinsics`) piksel birimindedir.
`FrameSource` fotoğrafı/video karesini, `IntrinsicsSource` içsellerin kaynağını
belirtir. Null olabilen alanlar da JSON yanıtında bulunur.

Rapor henüz yoksa queued/running iş için `409 conflict`, `retryable: true` ve
`İş sonucu henüz hazır değil.` döner. Bilinmeyen iş veya raporu olmayan bitmiş
iş için `404 not_found`, `retryable: false` döner. Oturum belirteci açıksa bu uç
da kimliksiz isteklere 401 döndürür ve ortak Host/Origin korumasını uygular.

Geliştirme sunucusu başarılı algılama sonunda istek medyasının kimliklerini,
sırasını ve görünüm etiketlerini koruyan sentetik bir rapor kaydeder. Video
için tek sentetik `video_frame` kaydı oluşturur. Boyutlar 640×480, kamera
içselleri ve açılar null'dır. Tek `blurry` uyarısı (`warning`) işi engellemez;
rapor gerçek bir kalite ölçümü değildir. `fake:no_face` durumunda rapor oluşmaz.

`file_id: "fake:no_face"`, sahte hattın algılama aşamasında yüz bulunamadı hatasını tetikler. SSE `data` alanı `ProgressEvent` JSON'udur; terminal olaydan sonra bağlantı kapanır. Bitmiş işe `Last-Event-ID` ile yeniden bağlanma gövdesiz 204 yanıtı getirir. Belirteç açıkken `EventSource` başlık gönderemediği için akış `fetch` ile okunmalıdır.

API değişince `openapi.json` aynı commit'te güncellenir; `crates/api/tests/openapi.rs` belge ile gerçek yanıtlar çelişirse kırılır.
