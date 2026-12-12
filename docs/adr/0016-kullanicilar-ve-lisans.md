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
- Yeni hata kodları: `unauthorized` (401, oturum yok ya da bitmiş) ve
  `forbidden` (403, rol ya da lisans).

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
- Sunucu küçük bir axum + SQLite servisidir: etkinleştirme, yenileme,
  devre dışı bırakma; anahtar üretme ve iptal komut satırından. İmza anahtarı
  dosyadan okunur; TLS önündeki ters vekildedir. Hasta verisi almaz.

## Sonuçlar

- Arayüz kurulum, giriş ve kullanıcı yönetimi ekranları gelene kadar (SAD-12)
  kullanıcı oluşturulmaz; API kurulum modunda kalır.
- Denetim kaydı SAM-16, kullanım sayacı ve ödeme SAM-20 kapsamındadır.
- Lisans sunucusunun barındırılması ve anahtar yönetimi ayrıca kararlaştırılır.
- Aynı bilgisayar hesabında çalışan kötü niyetli süreç sınırı aşılamaz
  (ADR 0006); kullanıcı oturumu fiziksel erişimdeki başka kişiye karşıdır.

## Değerlendirilen alternatifler

- İşletim sistemi kullanıcılarına dayanmak: klinikte tek Windows hesabı
  paylaşılıyor olabilir; rol ve denetim kaydı kurulamaz.
- JWT: tek süreçli yerel uygulamada iptal edilebilir rastgele oturum daha basit
  ve güvenli.
- Lisans geçersizken uygulamayı kilitlemek: kliniği kendi hasta verisinden
  koparır.
