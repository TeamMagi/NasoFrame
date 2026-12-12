# 0006 — Yerel HTTP API (SAM-3)

SAM-4'te eklenen kalıcı kuyruk ve yeniden başlatma davranışı [ADR 0007](0007-kalici-is-deposu.md) içinde belgelenmiştir.

- Durum: önerildi — web tarafının açık maddelere yanıtıyla kabul edilecek
- Tarih: 2026-12-12
- Karar verenler: Samet (SAM-3)

## Bağlam

Arayüz (Tauri içindeki React) iş hattını yerel bir HTTP API üzerinden kullanır. Plan SAM-3'ü "health, iş oluştur/durum/canlı ilerleme; sahte pipeline fikstür GLB döndürür; OpenAPI" olarak tanımlar, SAD-6 ilerlemeyi SSE ile bekler. Gerçek hat (SAM-4 depolama, SAM-6 worker, SAM-8 ingest) henüz yok; API şimdiden donmalı ki arayüz sahte API'den gerçeğine geçebilsin.

Sunucu kullanıcının makinesinde, ileride hasta verisi işleyecek bir süreçte çalışır. Yalnız `127.0.0.1`'e bağlanmak tarayıcıdan gelen saldırıları engellemez: kullanıcının açtığı herhangi bir web sayfası bu porta `fetch` ile istek atabilir (CSRF) ya da kendi alan adını `127.0.0.1`'e çözdürüp aynı kaynak gibi davranabilir (DNS rebinding). Kimlik doğrulama (SAM-15) sonra geleceği için bu aşamada savunma ağ ve başlık düzeyinde olmak zorundadır.

## Karar

1. **Katmanlar.** İş kuyruğu `naso-queue`'da (katman 1) iki arayüze bölündü: API'nin gördüğü `JobQueue` (gönder, durum, abone ol, GLB sonucu, iptal iste) ve worker'ın gördüğü `JobWorkSource` (sıradaki iş, sahiplen, ilerleme bildir, tamamla, hata bildir, iptal edildi işaretle). `naso-api` (katman 5) yolları yalnız `JobQueue` üzerinden çalışır ve `worker`'a bağımlı değildir ([MIMARI.md](../MIMARI.md)). Şimdiki gerçekleme bellek içi `MemoryJobQueue`'dur (en çok 32 bekleyen ve çalışan, 128 biten iş). SAM-4 kalıcı gerçeklemeyi, SAM-6 gerçek worker'ı API'yi değiştirmeden ekler. Sahte hat (`FakeRunner`) worker yerine aynı `JobWorkSource` üzerinden çalışır.
2. **Adres.** Yalnız loopback: varsayılan `127.0.0.1:48080`, `NASO_API_ADDR` ile değişir. Loopback dışı adres kodda reddedilir (`AddrError::NotLoopback`); yanlış ayarla LAN'a açılamaz. Telefon/LAN erişimi bu adres genişletilerek değil, SAM-13'ün ayrı, TLS'li ve eşleştirmeli ucuyla çözülür.
3. **Yollar.** Hepsi `/v1` altındadır. İstek ve yanıt gövdeleri [ADR 0005](0005-sozlesmeler-v0.md) sözleşme tiplerinin JSON'udur; API kendi şemasını icat etmez.

   | Yöntem ve yol | Anlam | Başarı |
   |---|---|---|
   | `GET /v1/health` | sağlık | 200 |
   | `POST /v1/jobs` | iş oluştur (`JobRequest`) | 202 + `Location` |
   | `GET /v1/jobs/{id}` | durum (`JobStatusResponse`) | 200 |
   | `GET /v1/jobs/{id}/events` | canlı ilerleme (SSE, `ProgressEvent`) | 200 |
   | `GET /v1/jobs/{id}/glb` | sonuç GLB'si (`model/gltf-binary`) | 200 |
   | `POST /v1/jobs/{id}/cancel` | iptal iste | 200 |

4. **Hata sözleşmesi.** Her hata gövdesi `ErrorInfo` JSON'udur (ADR 0005 madde 2: iç ayrıntı sızmaz). `ErrorCode`'a bu amaçla `not_found` ve `conflict` eklendi (ADR 0005 madde 9).

   | Durum | `code` | Ne zaman | `retryable` |
   |---|---|---|---|
   | 400 | `invalid_input` | geçersiz iş isteği, bozuk JSON, geçersiz yol parametresi | hayır |
   | 403 | `invalid_input` | Host/Origin reddi (madde 6) | hayır |
   | 404 | `not_found` | iş ya da yol yok | hayır |
   | 405 | `invalid_input` | yol bu yöntemi desteklemiyor | hayır |
   | 409 | `conflict` | iş durumu işleme uygun değil / sonuç henüz hazır değil | hayır / evet |
   | 413 | `invalid_input` | gövde 1 MiB'den büyük | hayır |
   | 415 | `invalid_input` | içerik türü `application/json` değil | hayır |
   | 503 | `internal` | kuyruk dolu (`Retry-After: 5`) | evet |

5. **Canlı ilerleme SSE ile.** Tek yönlü akış yeterlidir, `EventSource` kopunca kendiliğinden yeniden bağlanır; iptal ayrı bir `POST`'tur.
   - Bağlanınca önce işin anlık durumu (snapshot), sonra yeni olaylar gelir. Olaylar adsızdır, `data` bir `ProgressEvent` JSON'udur. `id` bağlantı başına 1'den artar; geçmiş yeniden oynatılmaz, yeniden bağlanan istemci yeni anlık durum alır.
   - İş `succeeded`, `failed` ya da `cancelled` olunca terminal olay gönderilir ve akış kapanır. İş zaten bitmişken `Last-Event-ID` ile gelen yeniden bağlanma `204` alır; `EventSource` 204'te yeniden bağlanmayı bırakır.
   - İstemci yavaşsa ve olaylar kaçarsa (`Lagged`) akış kopmaz: kuyruğa yeniden abone olunur, güncel anlık durum gönderilir. Ara adımlar kaybolabilir, son durum doğrudur.
   - 15 saniye boyunca olay gelmezse `: canlı` yorumu gönderilir (ara katmanlar boştaki bağlantıyı kesmesin).

6. **Host ve Origin denetimi.** Katman sırası (dıştan içe): ortak başlıklar → erişim günlüğü → koruma → CORS → gövde sınırı → yollar. Koruma isteği işleyiciye ulaşmadan reddeder:
   - `Host` yalnız `localhost`, `127.0.0.1` ya da `[::1]` olabilir (isteğe bağlı geçerli portla); aksi halde 403. Bu, DNS rebinding'i keser. Yinelenen `Host` başlığı reddedilir, URI'deki authority da denetlenir, ikisi de yoksa istek reddedilir.
   - `Origin` varsa izin listesinde olmak zorundadır, aksi halde 403; yan etkili `POST`'lar (iş başlatma, iptal) işleyiciye hiç ulaşmaz, CSRF kapanır. Varsayılan liste: `http://localhost:5173`, `http://127.0.0.1:5173`, `http://localhost:4173`, `http://127.0.0.1:4173` (Vite geliştirme ve önizleme), `tauri://localhost`, `http://tauri.localhost`, `https://tauri.localhost` (Tauri, platforma göre). Geliştirmede `NASO_API_ORIGINS` ile eklenir. Karşılaştırma ASCII büyük/küçük harf duyarsız tam eşleşmedir; yinelenen ya da UTF-8 olmayan `Origin` ve `Origin: null` reddedilir.
   - CORS (`tower-http`): yöntemler GET/POST/OPTIONS; istek başlıkları `content-type`, `last-event-id`; okunabilen yanıt başlıkları `location`, `retry-after`; `max-age` 600; kimlik bilgisi ve joker (`*`) yok. `tower-http` her `OPTIONS` isteğini (bilinmeyen yollar dahil) yönlendirmeden önce ön kontrol sayıp gövdesiz 200 ile yanıtlar; `HEAD`, `GET` yollarında gövdesiz yanıtlanır (axum).
   - `POST /v1/jobs` gövdesi `application/json` olmak zorundadır (aksi 415) ve en çok 1 MiB'dir (aksi 413); HTML formuyla gönderilebilen "basit" istekler bu yüzden de iş başlatamaz. İptal (`POST …/cancel`) gövde ya da içerik türüne bakmaz; CSRF'ye karşı tek savunması Origin denetimidir.
   - Her yanıtta `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store` bulunur (SSE'de `no-cache`).

7. **Günlükte hasta verisi yok.** Erişim günlüğü yalnız yöntem, yol (en çok 96 karakter, sorgu yok), durum kodu ve süreyi (ms) yazar; gövde, başlık (Host/Origin dahil) ve adres yazılmaz. Reddedilen istekte sebep (`host` ya da `origin`), yöntem ve kısaltılmış yol yazılır; Host ve Origin değerleri günlüğe girmez.
8. **Geliştirme sunucusu.** `naso-api-dev` (`cargo run -p naso-api`): `FakeRunner` + `MemoryJobQueue`. Ortam değişkenleri: `NASO_API_ADDR`, `NASO_API_ORIGINS` (virgülle), `NASO_LOG`, `NASO_FAKE_STEP_MS`. Sahte hat altı aşamayı (`ingest`, `perceive`, `fit`, `refine`, `texture`, `package`) sırayla yürütür ve fikstür GLB'yi (86 köşe) döndürür; `file_id = "fake:no_face"` olan iş `perceive` aşamasında `no_face` hatasıyla biter. Ctrl-C, açık SSE bağlantılarına en çok 3 saniye tanıyıp kapanır. İkili yalnız geliştirme içindir; ürün tarafı kütüphane işlevlerini (`router`, `serve`) kullanır.
9. **OpenAPI.** [`docs/api/openapi.json`](../api/openapi.json) elle yazılmış OpenAPI 3.1.0 belgesidir; YAML değil JSON'dur (YAML ayrıştırıcıları bakımsız ya da güvenlik bildirimli). Belge ile kodun ayrışmaması testlerle zorlanır (`crates/api/tests/`):
   - `openapi.rs` belge denetimi: her `$ref` çözülür, bütün şemalar `jsonschema` ile derlenir, belgedeki örnekler ve `docs/contracts/*/example.json` fikstürleri şemalara ve Rust tiplerinin `validate()` kurallarına uyar, belgedeki sabit listeler Rust enum'larıyla (kapsamlı `match` ile) eşleşir.
   - `openapi.rs` uygunluk testi: gerçek yönlendiriciye her işlem için belgelenen durumlar ürettirilir; gözlenen (işlem, durum) çiftleri belgedeki tabloyla birebir aynı olmak zorundadır. Çalıştırılan senaryolarda belgesiz bir yanıt ya da üretilemeyen belgeli bir yanıt testi kırar; gövdeler ve başlıklar belgedeki şemaya karşı doğrulanır. Genel yönlendirici yanıtları (bilinmeyen yol, 405, bozuk yol parametresi, `OPTIONS`, `HEAD`) işlem tablosuna girmez, belgede metinle anlatılır.
   - `e2e.rs` uçtan uca: gerçek IPv4 loopback soketi üzerinden başarılı iş, `no_face` hatası, çalışan işin iptali, Host/Origin ve CORS reddi ile düzgün kapanış.

   `jsonschema` yalnız geliştirme bağımlılığıdır (MIT, [LISANS_KAYDI.md](../LISANS_KAYDI.md)); ürüne girmez.

## Sonuçlar

Arayüz, `naso-api-dev` ve OpenAPI belgesiyle gerçek hat gelmeden entegre olabilir (SAD-6). SAM-4 ve SAM-6 yalnız `JobQueue` ve `JobWorkSource` gerçeklemelerini değiştirir, API yüzeyi aynı kalır. Kimlik doğrulama (SAM-15), kalıcılık (SAM-4) ve gerçek dosya yükleme bu ADR'nin dışındadır; `MediaInput.file_id` şimdilik opak bir kimliktir, yükleme ucu ilgili görevde (SAM-5/SAM-8) ayrıca karara bağlanır.

Kabul edilen kalan riskler:

1. **Kimlik doğrulama yok.** Loopback portuna aynı makinedeki her süreç ve her işletim sistemi kullanıcısı erişebilir; Host/Origin denetimi yalnız tarayıcıyı korur. Plan sırasında gerçek hat (SAM-6, E1) kimlik doğrulamadan (SAM-15) çok önce gelir; arada tek savunma budur (açık madde 4).
2. **`Origin` göndermeyen istekler geçer.** `curl`, worker ve testler gibi tarayıcı dışı istemciler `Origin` yollamaz; `<img>`/`<script>` ile yapılan basit çapraz kaynak `GET`'ler de denetimden geçer ama yanıtı okunamaz (CORS başlığı yok, `nosniff`). Tek etkisi, iş kimliği (rastgele UUID) bilinirse bir SSE bağlantısını açık tutmaktır; SAM-15 ile kapanır.
3. **Loopback aralığı ile Host listesi uyuşmuyor.** `parse_listen_addr` `127.0.0.0/8`'i kabul eder, Host listesi yalnız `127.0.0.1`, `localhost` ve `[::1]`'i bilir; başka bir loopback adresinde sunucu açılır ama her istek 403 alır (`server.rs` içinde belgeli).
4. **403 için ayrı hata kodu yok.** Reddedilen Host/Origin `invalid_input` koduyla döner; SAM-15 `forbidden` gibi bir kod ekleyebilir.
5. **Kuyruk bellek içi.** Yeniden başlatmada işler kaybolur (SAM-4'ün kabul ölçütü bunu kapatır). Bitmiş en çok 128 işin GLB'si bellekte tutulur; gerçek GLB boyutlarında bellek baskısı yaratabilir (SAM-4'te ele alınacak).
6. **Bağlantı sınırı yok.** Eşzamanlı bağlantı ve SSE akışı sayısı sınırlanmadı; aynı makinedeki bir süreç kaynakları tüketebilir (risk 1'in uzantısı).
7. **Çalışan işin sonlandırılması.** `FakeRunner` aşamadaki paniği (`JoinError`) `failed`/`internal` durumuna çevirir; SAM-6 worker'ı da aynısını yapmalıdır. Koşucu görevi iptal edilirse ya da süreç ölürse çalışan iş `running` durumunda kalabilir; kapanışta çalışan işler sonlandırılmalı, kalıcılık (SAM-4) yeniden başlatmada `running` kalmış işleri ele almalıdır.

### Açık maddeler

1. SSE istemcisi `EventSource` mu, `fetch` akışı mı olacak? `EventSource` özel başlık (SAM-15'te `Authorization`) gönderemez; `fetch` akışında API değişmez.
2. `POST …/cancel` arayüzün iptal ihtiyacını karşılıyor mu?
3. Varsayılan port 48080 uygun mu?
4. Kimlik doğrulama zamanlaması: SAM-15'ten önce, uygulamanın başlangıçta ürettiği basit bir oturum belirteci eklenmeli mi, yoksa risk 1 açıkça kabul mü edilir?
5. Web tarafında `ErrorCode` üzerinde kapsamlı kontrol yapan kod (`web/src/contracts/examples.ts`) iki yeni üyeyi (`not_found`, `conflict`) karşılamalı (ADR 0005 madde 9).

## Değerlendirilen alternatifler

- Yalnız Tauri IPC komutları: reddedildi. Plan HTTP + SSE bekliyor, web geliştirmesi (Vite) Tauri olmadan çalışabilmeli, telefon bağlantısı (SAM-13) zaten HTTP konuşacak.
- WebSocket: reddedildi. Akış tek yönlü, `EventSource` yeniden bağlanmayı kendisi yapıyor, ek bağımlılık gerekmiyor.
- Yalnız CORS ile koruma: reddedildi. CORS yalnız yanıtın okunmasını engeller, yan etkili isteği (iş başlatma, iptal) engellemez; DNS rebinding'de tarayıcı isteği aynı kaynak sayar. Host ve Origin denetimi şart.
- Rastgele port + oturum belirteci: ertelendi, SAM-15 ile birlikte değerlendirilecek (açık madde 4). Sabit port web geliştirmesini ve belgelemeyi kolaylaştırıyor.
- Kuyruğu `naso-api` içinde tutmak: reddedildi. API'nin worker'a bağımlı olmaması (MIMARI.md katman kuralı) ve SAM-4/SAM-6'nın API'yi değiştirmeden gerçeklemeyi değiştirebilmesi gerekiyor.
- OpenAPI'yi koddan üretmek: reddedildi. Ek bağımlılık ve makro yükü getirir; sözleşme tipleri zaten `contracts`'ta, belgeyi elle yazıp testle kodla eşitlemek daha az bağımlılıkla aynı güvenceyi verir.
- OpenAPI'yi YAML yazmak: reddedildi. YAML ayrıştırıcıları bakımsız ya da güvenlik bildirimli; JSON ek bağımlılık gerektirmez.
