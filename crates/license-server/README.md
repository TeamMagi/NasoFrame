# Lisans sunucusu

Sunucu yalnız lisans ve kurulum açık anahtarlarını işler. Hasta verisi almaz.
TLS, sunucunun önündeki ters vekilde sonlandırılır. Varsayılan dinleme adresi
`127.0.0.1:48081`'dir; açık ağa çıkarmak için `--listen` açıkça verilmelidir.

```text
naso-license-server keygen --signing-key .secrets/license-signing.key
naso-license-server keygen-kek --kek-file .secrets/model-kek.key
naso-license-server create --db .secrets/licenses.sqlite --clinic "Sentetik Klinik" --seats 2 --days 365
naso-license-server list --db .secrets/licenses.sqlite
naso-license-server revoke --db .secrets/licenses.sqlite --id LİSANS_KİMLİĞİ
naso-license-server installs --db .secrets/licenses.sqlite LİSANS_KİMLİĞİ
naso-license-server release --db .secrets/licenses.sqlite LİSANS_KİMLİĞİ KURULUM_KİMLİĞİ
naso-license-server serve --db .secrets/licenses.sqlite --signing-key .secrets/license-signing.key
naso-license-server serve --db .secrets/licenses.sqlite --signing-key .secrets/license-signing.key \
  --model-kek-file .secrets/model-kek.key
naso-license-server verify-kek --db .secrets/licenses.sqlite --kek-file .secrets/model-kek.key
naso-license-server rewrap-kek --db .secrets/licenses.sqlite \
  --old-kek-file .secrets/model-kek.key --new-kek-file .secrets/model-kek-yeni.key
```

Üst dizin önceden oluşturulmalıdır. İmza anahtarı mevcut dosyanın üzerine yazılmaz.
Unix'te dosya izinleri `0600` olur; Windows'ta boş dosyanın kalıtılan ACL izinleri
kaldırılıp yalnız geçerli kullanıcı SID'sine tam erişim verildikten sonra sır yazılır.
Dosyayı ve veritabanını özel bir hizmet hesabıyla, korunan bir dizinde tutun.

`keygen-kek` model kasasının anahtarını (KEK) yeni dosyaya yazar ve hiçbir şey yazdırmaz.
`serve` bu dosya verilmeden başlatılırsa `/v1/model-keys` kapalıdır (404). `verify-kek` kasadaki
tüm sarılı model anahtarlarının verilen KEK ile açıldığını doğrular ve kayıt sayısını yazar;
`rewrap-kek` hepsini tek işlemde eski KEK'ten yeni KEK'e taşır (herhangi biri açılamazsa
hiçbiri değişmez). Her ikisi de **mevcut** bir veritabanı dosyası ister. `rewrap-kek` öncesinde
sunucuyu durdurun ve veritabanını yedekleyin. Şifreli model paketlerini
`naso-model-pack` üretir. Kılavuz: [model koruması işletimi](../../docs/operasyon/model-koruma-uretim.md).

`keygen` yalnız sunucunun açık anahtarını yazdırır. `create` lisans kimliğini ve
lisans sırrını bir kez yazdırır; sırrı sonradan geri almak mümkün değildir.
`list` yalnız SHA-256 özetini gösterir. Klinik adları terminal kontrol karakterleri
çalıştırılmadan JSON kaçışlarıyla gösterilir. Komut çıktısını ortak loglara yönlendirmeyin.

Kaybolan ya da silinen bilgisayarın koltuğu `release` ile boşaltılır. `installs`
etkin kurulumların kısa kimliğini (kurulum açık anahtarının SHA-256 özetinin ilk 16
karakteri) ve ilk/son görülme zamanını (Unix saniyesi) verir. Bırakılan kurulum
yenileme isteyince 404 alır; koltuk varsa lisans anahtarıyla yeniden etkinleşebilir.
Elindeki belirteç çevrimdışı süresi (en çok 30 gün) dolana kadar geçerli kalır.

`serve` için bağlantı kaynağı TCP eşinin IP adresidir; yönlendirilmiş IP başlıklarına
güvenilmez. Ters vekil arkasında istek sınırı vekil adresine sayılır (bütün klinikler
dakikada 60 isteklik tek kotayı paylaşır); istemci IP'si başına sınır vekilde de
uygulanmalıdır.

## Uçlar

İstek gövdeleri `naso-license` tipleridir (JSON, en çok 8 KiB).

| Uç | İstek | Başarı |
| --- | --- | --- |
| `POST /v1/activate` | `ActivateRequest` | 200 `{"token": "..."}` |
| `POST /v1/refresh` | `RefreshRequest` | 200 `{"token": "..."}` |
| `POST /v1/deactivate` | `DeactivateRequest` | 204 |
| `POST /v1/model-keys` | `ModelKeysRequest` (en çok 16 KiB) | 200 imzalı `ModelKeysResponse`; kasa açık değilse 404 |

Hata gövdesi `ErrorInfo`'dur:

- 400, 413, 415: biçim, boyut ya da içerik türü hatası.
- 401: imza, şema sürümü ya da ±10 dakikalık zaman penceresi.
- 403: lisans iptal edilmiş ya da süresi dolmuş.
- 404: bilinmeyen anahtar ya da kimlik; yenileme ve bırakmada etkin olmayan kurulum.
- 409: koltuk dolu.
- 425: aynı imzalı isteğin tekrarı.
- 429: kaynak başına dakikada 60 istek aşıldı.

Aynı alanları ve zaman damgasını taşıyan istek ikinci kez kabul edilmez; yeniden
denerken yeni zaman damgasıyla (en az bir saniye sonra) istek oluşturun.
