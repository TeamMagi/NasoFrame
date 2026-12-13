# Yerel API

Telefon yönetimi `AppState::with_link(Arc<LinkService>)` ile açılır; servis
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

Kurulum modunda kullanıcı oturumu istenmez. Kullanıcı oluşturulduktan sonra
cihaz yönetimi yalnız adminindir; yüklemeleri bütün roller görür, admin ve
hekim silebilir. Kabuk belirteci, Host/Origin ve CORS denetimleri diğer
uçlarla ortaktır; bağlantı servisi açıkken CORS DELETE yöntemine izin verir.
Eşleştirme yanıtı tek kullanımlık gizli kod içeren URI ve QR SVG taşır,
`Cache-Control: no-store` ile döner. Süreler Unix saniyesidir. Cihaz ve yükleme
yanıtlarında belirteç özeti, sertifika anahtarı ve parça kimlikleri bulunmaz.
Bilinmeyen veya biçimsiz kayıt kimliği 404, kapalı servis/ağ/depo hatası
503 (`Retry-After: 5`), kripto/yapılandırma hatası ayrıntısız 500 döner.

`POST /v1/jobs`, kuyruk isteği kabul ettikten sonra medyadaki tamamlanmış
telefon yüklemeleri için `mark_bound` çağırır. Reddedilen kuyruk isteği
yüklemeyi bağlamaz; bağlanan yükleme 30 günlük temizliğe girmez ve yükleme
kaydı silinse bile dosyası korunur. İstemci bağlantısı kesilse de kabul/bağlama
görevi tamamlanır. İş ve telefon depoları arasında ortak işlem yoktur:
kabulden sonraki bağlama hatasında iş kuyrukta kalır ve API hata döndürür;
bu durumda aynı işi otomatik tekrar göndermek çift iş oluşturabilir.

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
