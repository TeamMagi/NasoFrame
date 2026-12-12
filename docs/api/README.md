# Yerel API

[openapi.json](openapi.json), yerel HTTP/SSE API'sinin elle yazılmış OpenAPI 3.1.0 sözleşmesidir. Alanlar Rust sözleşmelerinden ve serde çıktısından alınır; örnekler sentetiktir.

Belgeyi Swagger Editor'a aktarabilir veya depo kökünde şu komutla görüntüleyebilirsiniz (araç kurulumu ve görüntüleme ağ gerektirebilir):

```sh
npx @redocly/cli preview-docs docs/api/openapi.json
```

Sahte hattı kullanan `naso-api-dev` geliştirme sunucusunu depo kökünde başlatın:

```sh
cargo run -p naso-api
```

Varsayılan adres `http://127.0.0.1:48080`'dir; sunucu yalnız loopback adreslerini kabul eder. Ek tarayıcı kaynakları `NASO_API_ORIGINS` içinde virgülle ayrılır. Kimlik doğrulama SAM-15'te eklenecektir.

Windows'ta iş deposu `%LOCALAPPDATA%\NasoFrame\dev`, macOS'ta `~/Library/Application Support/NasoFrame/dev` altındadır. Başka bir depo dizini için `NASO_JOB_STORE_DIR` ayarlanabilir. İşler ve GLB sonuçları yeniden açılışta aynı iş kimlikleriyle erişilebilir. Kesintiyle yarım kalan işler baştan işlenir ve kaydedilmiş iptal istekleri tamamlanır. Linux ve WSL'de geliştirme sunucusu bellek içi kuyruğu kullanır. Depo ayrıntıları [ADR 0007](../adr/0007-kalici-is-deposu.md) içinde yer alır.

Sağlık, iş oluşturma ve SSE örnekleri (sh/WSL; Windows'ta `curl.exe` kullanın):

```sh
curl -i http://127.0.0.1:48080/v1/health
curl -i http://127.0.0.1:48080/v1/jobs \
  -H 'Content-Type: application/json' \
  --data '{"schema_version":1,"quality":"fast","media":[{"file_id":"dosya-1","kind":"photo","view":"front"}]}'
# JOB_ID yerine oluşturma yanıtındaki job_id değerini yazın.
curl -N http://127.0.0.1:48080/v1/jobs/JOB_ID/events
```

`file_id: "fake:no_face"`, sahte hattın algılama aşamasında yüz bulunamadı hatasını tetikler. SSE `data` alanı `ProgressEvent` JSON'udur; terminal olaydan sonra bağlantı kapanır. EventSource yeniden bağlandığında bitmiş işe gönderilen `Last-Event-ID`, gövdesiz 204 yanıtı getirir.

API değişince `openapi.json` aynı commit'te güncellenir; `crates/api/tests/openapi.rs` belge ile gerçek yanıtlar çelişirse kırılır.
