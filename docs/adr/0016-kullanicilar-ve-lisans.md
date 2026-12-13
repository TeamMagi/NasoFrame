# 0016 — Yerel kullanıcılar, roller, 2FA ve lisans

- Durum: önerildi
- Tarih: 2026-12-13
- Karar verenler: Samet (SAM-15); hekim akışı arayüzü için Sadık'ın görüşü gerekiyor (SAD-12)

## Bağlam

Ürün planı §8.1 ve §9: yerel kullanıcılar (hekim, asistan, klinik admin),
parola ve isteğe bağlı 2FA, oturum zaman aşımı; çevrimiçi etkinleştirilen,
makineye bağlı, çevrimdışı toleranslı lisans. Bulut servisleri hasta verisi
almaz. Bugün loopback API yalnız süreç başına bir oturum belirteciyle
korunuyor (ADR 0006).

## Karar

### Kullanıcılar (`naso-auth`, depolama `naso-store`)

- Roller: `admin`, `doctor`, `assistant`. Admin her şeyi yapar. Hekim iş
  oluşturur, görür, iptal eder, siler ve yüklemeleri siler. Asistan iş
  oluşturur, görür, iptal eder. Kullanıcı, lisans ve cihaz eşleştirme yönetimi
  yalnız adminindir.
- **Kurulum modu:** hiç kullanıcı yokken API bugünkü gibi davranır (arayüz
  bozulmaz). `POST /v1/auth/setup` yalnız bu durumda ilk admini oluşturur;
  ondan sonra korunan yollar kullanıcı oturumu ister.
- Parola Argon2id (19 MiB, 2 tur, 1 şerit) ile saklanır; en az 10 karakter.
  5 ardışık yanlış denemede 1 dakikadan başlayıp 15 dakikaya kadar ikiye
  katlanan kilit. Bilinmeyen kullanıcı ile yanlış parola aynı yanıtı ve benzer
  süreyi alır.
- 2FA TOTP'dir (RFC 6238, SHA-1, 6 hane, 30 sn, ±1 adım, kullanılan adım
  yeniden kabul edilmez); sırlar şifreli, 8 tek kullanımlık kurtarma kodu
  yalnız özetle saklanır. Admin başkasının 2FA'sını sıfırlayabilir.
- Oturum 256 bit rastgele belirteçtir, `X-NasoFrame-Session` başlığında gider
  (`Authorization` kabuk belirteci olarak kalır). Bellekte tutulur; 15 dakika
  boşta, en çok 12 saat. Parola değişimi ve devre dışı bırakma oturumları
  düşürür. Son admin devre dışı bırakılamaz ya da rolü düşürülemez.
- Admin başka kullanıcının parolasını sıfırlayabilir; hedefin oturumları düşer,
  kilidi kalkar, 2FA'sı değişmez.
- Kullanıcı adında İ, I, ı, i aynı harf sayılır ("İbrahim" = "ibrahim").
- Parola doğru ama 2FA kodu gönderilmemişse giriş "kod gerekli" yanıtı verir ve
  hatalı deneme sayılmaz; yanlış kod hatalı denemedir.
- Yeni hata kodları: `unauthorized` (401, oturum yok ya da bitmiş),
  `forbidden` (403, rol ya da lisans) ve `second_factor_required` (401).

### Lisans (`naso-license`, sunucu `naso-license-server`)

- Kurulum kimliği Ed25519 anahtar çiftidir; özel anahtar veri dizininde depo
  anahtarıyla (işletim sistemi anahtar deposu) şifrelidir. Makineye bağlılık
  budur: veri dizini kopyalanırsa anahtar açılamaz.
- Etkinleştirme `POST /v1/activate`
  `{license_key, install_public_key, app_version, timestamp, signature}`;
  yanıt sunucunun imzaladığı lisans belirtecidir
  `{v, license_id, install_public_key, clinic_name, seats, issued_at,
  expires_at, offline_until}`. İmza alan ayrımlıdır.
- İstemci sunucunun açık anahtarıyla imzayı ve kurulum anahtarını denetler.
  Geçerlilik `now < min(expires_at, offline_until)`; `offline_until` son
  yenilemeden 30 gün sonradır. Saat, görülen en büyük zamandan bir günden fazla
  geriye giderse lisans geçersiz sayılır.
- Lisans geçersizse **yalnız yeni iş oluşturulamaz**. Mevcut kayıtlar okunur,
  dışa aktarılır ve silinir: veri kliniğindir (KVKK).
- Uygulamaya lisans açık anahtarı verilmemişse (geliştirme) denetim kapalıdır.
- Uygulama `LicenseManager` ile yönetilir; bloklayan `LicenseTransport` yalnız
  JSON POST taşır, `LicenseStorage` opak kayıt baytlarını saklar. `naso-license`
  depolama veya HTTP uygulamasına bağımlı değildir. HTTP/API adaptörleri ayrı adımdır.
  `naso-store::LicenseStore`, `LicenseStorage` trait'ini doğrudan uygular;
  yerel crate bağımlılığı yalnız `naso-store` → `naso-license` yönündedir.
  Denetim kapalıyken depo/ağ kullanılmaz; yanlış biçimli bir sunucu anahtarı ise
  yapılandırma hatasıdır, denetimi kapatmaz.
- Kurulum tohumu, belirteç ve zaman üst sınırı sürümlü tek kayıtta, veri dizininin
  ortak anahtarıyla şifrelenen `license.bin` içinde tutulur. `license.lock` tek
  yazıcı sağlar. İlk etkinleştirme isteğinden önce kurulum anahtarı kalıcılaşır;
  lisans anahtarı saklanmaz. Lisans kaydı yedeğe alınmaz ve toplu imhada silinir.
- Yenilemede 403 (iptal/süre bitimi) veya 404 (lisans/kurulum bulunamadı)
  öğrenildiğinde yerel belirteç temizlenir. Kurulum anahtarı ve zaman üst sınırı
  korunur. Bırakmada 204 ve 404 aynı yerel sonucu verir; 403 belirteci temizler
  ve hata döndürür. Bağlantı, 429, 5xx veya doğrulama hataları mevcut belirteci
  korur. Başarısız etkinleştirme başka bir mevcut lisansı silmez.
- Yeni belirteç imza, kurulum, süre ve saat bakımından `evaluate` ile kabul
  edilmeden saklanmaz; yenilemede lisans kimliği de aynı kalmalıdır. Süresi
  dolmuş belirteç çevrimiçi yenilenebilir. Zaman veya belirteç temizliği yazımı
  başarısızsa bilgi bellekte korunur; kalıcılık sağlanana kadar yöntemler depo
  hatası verir. Süreç yeniden başlatılmadan önce yazılamayan değişikliğin disk
  üzerinde garanti edilemeyeceği kabul edilir.
- Sunucu küçük bir axum + SQLite servisidir: etkinleştirme, yenileme,
  devre dışı bırakma; anahtar üretme ve iptal komut satırından. İmza anahtarı
  dosyadan okunur; TLS önündeki ters vekildedir. Hasta verisi almaz.

### Masaüstü lisans bağlantısı

- Derlemede `NASO_LICENSE_SERVER_URL` ve `NASO_LICENSE_PUBLIC_KEY` birlikte
  verilir. İkisi boşsa denetim kapalıdır ve lisans deposu açılmaz; tek ayar
  veya geçersiz URL/açık anahtar açılış hatasıdır.
- Taşıyıcı hyper HTTP/1 ve tokio-rustls kullanır; rustls sağlayıcısı açıkça
  ring seçilir. Kökler `rustls-native-certs` ile işletim sisteminden alınır;
  `webpki-roots` eklenmez. HTTPS zorunludur; yalnız 127.0.0.1, [::1] ve
  localhost için HTTP kabul edilir. Kullanıcı bilgisi, sorgu ve parça
  reddedilir; yönlendirme izlenmez. Toplam süre 10 saniye, yanıt sınırı
  128 KiB'dir; JSON gövdeleri günlüklenmez.
- İlk yenileme açılıştan 60 saniye sonra, devamı 12 saatte birdir.
  Disabled/Missing durumları yenilenmez. Hatalar yalnız sabit uyarı metniyle
  bildirilir. Host kapanırken yenileme görevi iptal edilir ve beklenir.
- Bozuk veya çözülemeyen lisans kaydı silinmez; uygulama açılır, durum Invalid
  olur ve lisans değiştiren işlemler InvalidRecord hatası verir.
- Lisans yalnız yeni iş oluşturmayı engeller. Kliniğin mevcut kayıtlarına ve
  verisine erişim açık kalır.
- Geçerli lisans varken yeni etkinleştirme reddedilir (önce bırakma): üzerine
  yazmak sunucudaki eski koltuğu bırakılamaz hale getirirdi.
- Sunucu koltuk sınırında 409, yinelenen imzalı istekte 425 döner.
- Sunucudan gelen ve yerel saatle en çok bir gün farklı olan yeni belirteç saat
  üst sınırını yeniden kurar; böylece saati yanlışlıkla ileri giden bilgisayar,
  saat düzeltilip yenilenince çalışır. Bilinen sınır: TLS'i araya girerek
  dinleyebilen biri eski bir yanıtı geri saatle yeniden oynatabilir; bu, programı
  değiştirmekle aynı düzeyde bir saldırıdır ve ayrıca önlenmez.

## Sonuçlar

- Arayüz kurulum, giriş ve kullanıcı yönetimi ekranları gelene kadar (SAD-12)
  kullanıcı oluşturulmaz; API kurulum modunda kalır.
- Denetim kaydı SAM-16, kullanım sayacı ve ödeme SAM-20 kapsamındadır.
- Lisans sunucusunun barındırılması ve anahtar yönetimi ayrıca kararlaştırılır.
- Aynı bilgisayar hesabında çalışan kötü niyetli süreç sınırı aşılamaz
  (ADR 0006); kullanıcı oturumu fiziksel erişimdeki başka kişiye karşıdır.
- İptal edilen lisans ya da bırakılan kurulum (`release`), elindeki belirtecin
  çevrimdışı süresi dolana kadar (en çok 30 gün), sunucu reddi öğrenilmeden önce
  çalışabilir. Uygulama kendi başarılı bırakma işlemi sonrasında belirteci tutmaz.
- Parola özeti hesaplanırken kimlik denetimi aynı kilitte sıraya girer
  (onlarca ms). Kabuk belirteci olmayan istek bu noktaya ulaşmadığı için kabul
  edildi.

## Açık kararlar (Samet)

- `users.sqlite3` silinirse uygulama sessizce kurulum moduna döner ve API
  oturumsuz açılır. Kapalı kalması (kilitlenme riski) ya da uyarıyla açılması
  seçilmeli.
- Tek admin parolasını ya da 2FA aygıtını ve kurtarma kodlarını kaybederse
  kurtarma yolu yoktur.

## Değerlendirilen alternatifler

- İşletim sistemi kullanıcılarına dayanmak: klinikte tek Windows hesabı
  paylaşılıyor olabilir; rol ve denetim kaydı kurulamaz.
- JWT: tek süreçli yerel uygulamada iptal edilebilir rastgele oturum daha basit
  ve güvenli.
- Lisans geçersizken uygulamayı kilitlemek: kliniği kendi hasta verisinden
  koparır.
