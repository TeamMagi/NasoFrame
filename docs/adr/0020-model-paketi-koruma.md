# ADR 0020 — Model paketi koruması ve süreli anahtar yetkisi

Durum: önerildi. Tarih: 2026-12-18. Görev SAM-18, paket 1a–1b.
Karar sahibi: Samet (SAM-18); nihai onay bekleniyor.
SAM-18 kabulü: paket diskte düz ONNX olarak okunamaz; yetkili çözüm bellekte yapılır.
Uçtan uca kabul, sonraki paketlerin tamamlanmasına bağlıdır.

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
bu yükleme sırası sonraki paketlerde uygulanacaktır.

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

Paket 2b üretim CLI'si (`naso-model-pack`), yetkili üretim aktarımı ve paket 3–4
hâlâ sonraki işlerdir. Bu bölüm sunucu kasasını ve dağıtım ucunu kapsar.

## Tembel yükleme, sağlayıcı önbelleği ve geri alma

Bunlar **sonraki paketlerdir**: paket 3 bellekten ONNX yükleyicisini ve şifreli
güncelleme önbelleğini, paket 4 host/masaüstü entegrasyonunu tamamlayacaktır.
Diskte açık optimized model/CoreML/TensorRT önbelleği oluşturan sağlayıcı
korumalı modda kullanılmamalıdır. Etkinleştirme ve geri alma güncel lisans ve
anahtar gerektirir. Süre bitiminde oturum bırakma ve her aşama öncesi denetim
host entegrasyonunda yapılacaktır; çalışan native çağrı zorla kesilmez.

## FLAME istisnası, köken ve EULA

ADR 0003 uyarınca FLAME 2023 Open, şablon/topoloji ve doğrudan türevleri bu
şifreleme hattına girmez; açık geometri yolu ve EULA istisnası korunur.
Yalnız onaylanmış kendi modelleri paketlenebilir. Köken beyanı ve izin listesi,
`--confirm-owned-model` kapısı ve EULA düzenlemesi sonraki paketlerdedir.
Üçüncü taraf model onayı kendiliğinden varsayılmaz; kriptografi yanlış köken
beyanını saptayamaz.

## Release politikası, kabul ve açık riskler

`NASO_REQUIRE_ENCRYPTED_MODELS` derleme politikası sonraki paketlerde
uygulanacaktır: release varsayılanı `1`, debug varsayılanı `0`; yalnız açık
`0` geliştirme/CI kaçışıdır, başka değer hatadır. Üretim CI `1` sabitler.
Çalışma anındaki ortam değişimi etkisizdir; politika FLAME deposunu kapsamaz.

Paket 1b kabul testleri sentetik anahtarlarla istek alanlarının imza kapsamını,
yanıt bağlamını/tekrarı, süreleri, kayıt göçünü, ağ hatasında bırakmayı,
yenilemenin süreyi uzatmamasını ve lease çözümünü kapsar. Test ve clippy'nin
çalıştırılmış olması ayrıca doğrulanmalıdır; test kodunun varlığı tek başına kabul değildir.

Yetkili üretim anahtar aktarımı, gerçek TLS dağıtımı, yükleyici ve host
entegrasyonu henüz tamamlanmamıştır. Paket 2b–4 ve uçtan uca
disk/önbellek kabulü bitmeden üretim koruması tamamlanmış sayılmaz. Verilmiş
lease bellek kopyasıdır; sonraki host çağrıları güncel lisansı tekrar denetlemelidir.
