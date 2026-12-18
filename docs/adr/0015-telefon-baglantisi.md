# 0015 — Telefon bağlantısı: eşleştirme ve yükleme protokolü

- Durum: önerildi
- Tarih: 2026-12-13
- Karar verenler: Samet (SAM-13); çekim uygulaması tarafı için Sadık'ın görüşü gerekiyor (SAD-7)
- Güncelleme (2026-12-18, SAM-19): aynı dinleyiciye klinik içi **koltuk** cihazları da
  bağlanır (cihaz `kind` alanı, `v: 2` koltuk teklifi, `/v1` koltuk yüzeyi, 30 günlük
  boşta süre); ayrıntı [ADR 0022](0022-cok-koltuklu-klinik.md)'dedir. Telefon davranışı
  (`v: 1` teklif, 90 gün, yalnız `/link/v1/me` ve yüklemeler) bu ADR'de olduğu gibi kalır.

## Bağlam

Ürün planı §5.1.1 ve §9: klinik telefonu bir kez QR ile eşleşir, fotoğraf ve
video klinik Wi-Fi'ı üzerinden doğrudan bilgisayara gider, yarıda kalan yükleme
devam eder, eşleşmemiş cihaz reddedilir, eşleştirme masaüstünden iptal edilir,
bulut bu akışta yoktur. Arayüz API'si yalnız loopback dinler; telefon için ayrı
bir LAN ucu gerekir. Tehditler: aynı ağdaki yetkisiz cihaz (hasta telefonu
dahil), çalınmış eşleşmiş cihaz, bozuk dosya yükleyen eşleşmiş cihaz, diske
erişen kişi.

## Karar

### Taşıma

- `naso-link` ayrı bir HTTPS sunucusudur: yalnız TLS 1.3 (rustls + ring), erken
  veri kapalı, yönlendirme ve CORS yok. Varsayılan kapı 47821; doluysa rastgele
  kapı kullanılır, QR ve mDNS güncel kapıyı taşır.
- Yalnız özel ve yerel bağlantı adreslerinden (RFC 1918, 169.254/16,
  fc00::/7, fe80::/10, loopback) gelen bağlantılar kabul edilir. Güvenlik
  duvarı kuralı yalnız "özel ağ" profili için açılmalıdır.
- Sertifika ilk kullanımda üretilen ECDSA P-256 öz imzalı sertifikadır
  (10 yıl, SAN `nasoframe-<id8>.local`). Özel anahtar depo anahtarıyla şifreli
  durur. İstemci açık anahtar parmak izini sabitler:
  `base64(SHA-256(DER SubjectPublicKeyInfo))`. Parmak izi ağdan ya da mDNS'ten
  asla güncellenmez; anahtar değişirse yeniden eşleştirilir.
- Sunucu yalnız etkin eşleşmiş cihaz varken ya da eşleştirme açıkken dinler.
- Kimlik doğrulamadan önce sınırlar: eşzamanlı bağlantı, TLS el sıkışma süresi,
  başlık boyutu ve süresi, gövde boyutu ve okuma süresi.

### Eşleştirme

1. Masaüstü (`POST /v1/link/pairings`, loopback) tek kullanımlık 128 bit kod
   üretir; 5 dakika geçerlidir, aynı anda tek kod vardır. Kod 128 bit olduğu
   için yanlış denemeler kodu iptal etmez (aksi hâlde ağdaki biri her kodu
   düşürebilir); kaynak başına ve toplam hız sınırı uygulanır.
2. QR `nasoframe://pair?d=<base64url(JSON)>`:
   `{"v":1,"id":"<sunucu kimliği>","port":47821,"addrs":["..."],"spki":"<base64>","code":"<kod>","exp":<unix sn>}`.
3. Telefon parmak izini sabitleyip `POST /link/v1/pair`
   `{"code","device_name","platform"}` gönderir;
   `{"device_id","token","server_id","state":"pending"}` alır. Kod atomik olarak
   tüketilir.
4. **Masaüstünde onay:** personel bekleyen cihazı (adı, platformu, adresi)
   onaylar ya da reddeder. Onaya kadar cihaz yalnız `GET /link/v1/me` ile
   durumunu sorabilir; yükleme yolları 403 döner. Onaylanmayan istek 10 dakikada
   silinir.
5. Belirteç 256 bit rastgeledir; telefonda Keychain/Keystore anahtarıyla
   şifreli, sunucuda SHA-256 özeti olarak durur. 90 gün kullanılmayan cihaz
   yeniden eşleşmelidir. Masaüstü son kullanım zamanını gösterir.
6. Her istek `Authorization: Bearer <token>` taşır; `pair` dışındaki her yol
   kimliksiz istekte 401 döner.
7. İptal (`DELETE /v1/link/devices/{id}`) belirteci hemen geçersiz kılar, yarım
   yüklemeleri siler. İptal ile yükleme tamamlama aynı kilitte sıralanır ve
   dosya yazılmadan önce yetki yeniden denetlenir.

### Yükleme (devam ettirilebilir)

- `POST /link/v1/uploads`
  `{"schema_version":1,"capture_id":"<telefonun çekim/seans kimliği>","kind":"photo|video","view":<ViewLabel|null>,"size":<bayt>,"sha256":"<hex>"}`
  → `{"upload_id","offset","chunk_size","state"}`. Aynı cihaz aynı
  `capture_id`+`sha256`+`size` ile yeniden isterse aynı yükleme döner; `kind`
  ya da `view` farklıysa 409.
- `GET`, `PATCH`, `DELETE /link/v1/uploads/{id}` yalnız yüklemeyi açan cihaza
  açıktır (başkasına 404).
- `PATCH` `Upload-Offset: N` ile; gövde `0 < uzunluk ≤ min(4 MiB, size-offset)`.
  Konum uyuşmazsa 409 ve güncel `offset`. Bir yüklemeye yazmalar sıralıdır;
  parça kalıcı yazılmadan `offset` ilerlemez.
- Parçalar şifreli dosya deposunda ayrı kayıtlardır; birleştirme akışla yapılır,
  diske düz metin geçici dosya yazılmaz.
- Son parçada SHA-256 ve dosya imzası (JPEG, PNG, MP4/MOV) denetlenir, dosya
  depoya yazılır, parçalar silinir. Uyuşmazsa durum `failed`. Asıl güvenlik
  sınırı çözümlemededir (ingest sınırları).
- Kotalar oluşturma anında atomik olarak ayrılır: fotoğraf ingest dosya sınırı,
  video 2 GiB, cihaz başına 16 etkin yükleme, yarım + işlenmemiş tamamlanmış
  toplam 20 GiB. 24 saat dokunulmayan yarım yükleme ve 30 gün işe bağlanmayan
  tamamlanmış yükleme silinir.
- Telefon HEIC'i JPEG'e kendisi çevirir ve sunucu `state: "complete"` dedikten
  sonra yerel kopyayı siler.

### Keşif ve USB

- mDNS `_nasoframe._tcp.local.`; örnek ve ana makine adı `nasoframe-<id8>`
  (bilgisayar ya da kullanıcı adı yayınlanmaz), TXT `v=1`, `id=<sunucu kimliği>`.
  mDNS yalnız adres bulur; güven parmak izindedir.
- USB yedek yolu: USB üzerinden internet paylaşımı bir ağ arayüzü açar ve aynı
  sunucu çalışır. Telefon/işletim sistemi birleşimleri gerçek cihazda
  denenmeli. Klasörden içe aktarma her zaman açıktır ve aynı ingest denetimlerinden
  geçer.

### Depolama ve yedek

Sunucu kimliği, cihaz ve yükleme kayıtları ayrı bir veritabanında, kayıt
kimliğine bağlı doğrulanmış şifreleme (AEAD) ile saklanır. Bu veritabanı yedeğe
girmez: geri yükleme iptal edilmiş cihazı diriltemez; cihazlar yeniden eşleşir.

### Masaüstü tarafı (loopback, oturum belirteciyle)

`POST /v1/link/pairings`, `GET /v1/link/devices`,
`POST /v1/link/devices/{id}/approve`, `DELETE /v1/link/devices/{id}`,
`GET /v1/link/uploads` (tamamlananlar; `file_id` ile iş oluşturulur),
`DELETE /v1/link/uploads/{id}`.

## Sonuçlar

- Çekim uygulaması yerel ağ katmanı ister (SAD-7): Android'de yalnız bu
  bağlantıya özel, parmak izini denetleyen `TrustManager`; iOS'ta `URLSession`
  güven değerlendirmesi (`SecKey` ham anahtarı değil DER SPKI özetlenir), yerel
  ağ ve Bonjour izinleri. "Her sertifikayı kabul et" kullanılmaz.
- Windows ilk dinlemede güvenlik duvarı izni sorar; kurulum kılavuzuna yazılmalı.
- Hasta/seans kaydı SAM-16 ile gelir; o zamana kadar `capture_id` telefonun
  ürettiği kimliktir.
- Klinik Wi-Fi'ı istemcileri yalıtıyorsa LAN yolu çalışmaz; USB ya da klasör.

## Değerlendirilen alternatifler

- Karşılıklı TLS (istemci sertifikası): React Native'de ek yerel modül ister,
  çalınmış açık telefonu yine engellemez; masaüstü onayı, iptal ve son kullanım
  takibi seçildi.
- Tüm sertifikayı sabitlemek: sertifika yenilenince gereksiz yeniden eşleştirme.
- tus protokolünün tamamı: ihtiyaçtan büyük; konum + parça kısmı alındı.
- Yüklemeyi loopback API'ye eklemek: arayüz API'sinin yalnız localhost kuralını
  bozar.

### Güvenlik düzeltmeleri

`Failed` ve `Bound` dahil saklanan kayıtlar cihaz başına 32, toplam 256 ile sınırlıdır; dolunca yalnız isteği yapan cihazın en eski `Failed` kaydı silinir, yoksa kota hatası döner.
Yükleme kuyruğa kabulden önce kilit altında işe bağlanır; reddedilirse bağ geri alınır. `Bound` yükleme masaüstünden silinemez (409) ve süre temizliğine girmez.
Dosya kimlikleri yazımdan önce kalıcı kaydedilir, yarım kalan yazmalar açılışta/temizlikte silinir; video yalnız izin verilen MP4/MOV major brand değerleriyle kabul edilir.
