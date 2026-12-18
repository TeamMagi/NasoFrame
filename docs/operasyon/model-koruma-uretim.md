# Model koruması: üretim anahtarları ve işletim kılavuzu (SAM-18)

Durum: **taslak**. `[KARAR]` işaretli yerler ekip kararı bekliyor; sorumlu kişiler ve
saklama yerleri burada bilerek boş bırakıldı. Gerçek anahtar, parola veya sır bu
belgeye, repoya, CI günlüğüne ya da sohbete **hiçbir zaman** yazılmaz.
Arka plan: [ADR 0020](../adr/0020-model-paketi-koruma.md). Model koruması bir
caydırıcıdır, kesin koruma değildir.

## 1. Anahtar envanteri

| Anahtar | Ne işe yarar | Nerede durur | Açık karşılığı nereye girer |
|---|---|---|---|
| **Lisans imza anahtarı** | Lisans belirteçlerini ve `/v1/model-keys` yanıtlarını imzalar | Lisans sunucusu (`serve --signing-key`) | Uygulama derlemesinde `NASO_LICENSE_PUBLIC_KEY` |
| **KEK** (kasa anahtarı) | Kasadaki paket anahtarlarını (CEK) sarar | Yalnız lisans sunucusu (`--model-kek-file`) | Hiçbir yere; istemciye girmez |
| **Model manifest imza anahtarı** | Paket manifestini (`manifest.sig`) imzalar | Paketleme anında; mümkünse çevrimdışı | Uygulama derlemesinde `NASO_MODEL_PUBLIC_KEY` |
| **Güncelleme imza anahtarı** | Uygulama güncellemesini imzalar (Tauri updater) | Yayın makinesi/CI sırrı; ayrıntı [ADR 0019](../adr/0019-guncelleme-ve-geri-alma.md) | Derlemede `NASO_UPDATE_PUBLIC_KEY` |
| Windows/Apple sertifikaları | Kurulum paketi imzası ve noter onayı (SAM-9) | CI sırları; bkz. [masaüstü belgesi](../../desktop/README.md) | — |

Kurallar:

- Lisans imza anahtarı ile model manifest imza anahtarı **ayrı** anahtarlardır
  (biri sızarsa diğeri etkilenmesin). İkisi de aynı dosya biçimindedir (64 karakter
  onaltılık Ed25519 tohumu), ama ayrı dosyalarda tutulur.
- Üretim anahtarı geliştirme/deneme anahtarından ayrıdır; deneme anahtarları üretimde kullanılmaz.
- Derlemeye bugün **tek** açık anahtar girer. Anahtar değişirse yeni uygulama sürümü
  gerekir; eski sürümler eski anahtara güvenmeye devam eder. Çift anahtarlı geçiş
  desteklenmiyor (açık iş, bkz. §8).

## 2. Saklama kuralları

- Üretim sırları **eşitlenen klasörlerde tutulmaz** (OneDrive, Dropbox, Drive).
  Geliştirme makinesindeki bu repo OneDrive Masaüstü altındadır; `.secrets/` Git'e
  girmese de buluta eşitlenir. Bu yüzden üretim sırrı bu makinede üretilmez ve durmaz.
- Dosyalar repo ve eşitlenen klasörler dışında, yalnız hizmet hesabının okuyabildiği
  dizinde durur. Araçlar Unix'te `0600` yazar ve grup/diğer izni olan dosyayı okumayı
  reddeder; Windows'ta `naso-license-server keygen` ve `keygen-kek` dosyayı yalnız
  geçerli kullanıcıya açar.
- Windows'ta manifest imza anahtarını da `naso-license-server keygen` ile üretin.
  `naso-model-sign keygen` Windows'ta dosya erişimini kısıtlamaz.
- **KEK ve veritabanı ayrı yedeklenir.** Veritabanında yalnız KEK ile sarılı anahtarlar
  vardır; KEK olmadan işe yaramaz, KEK de tek başına bir şey açmaz. İkisi aynı yerde
  yedeklenirse bu ayrım kalmaz. KEK yedeği çevrimdışı ve şifreli, en az iki yetkili
  kişide/yerde durur. **Sorumlular ve yerler: `[KARAR]`**
- KEK yedeği geri dönüş denemesiyle doğrulanır: `verify-kek` (aşağıda) yedekten dönen
  dosyanın veritabanını açtığını söyler. Tatbikat sıklığı: `[KARAR]`

## 3. İlk kurulum

Sunucu makinesinde, ayrılmış sır dizininde (`GIZLI`) ve veri dizininde (`VERI`):

```sh
umask 077
naso-license-server keygen     --signing-key "$GIZLI/license-signing.key"  # çıktı: lisans açık anahtarı
naso-license-server keygen     --signing-key "$GIZLI/model-signing.key"    # çıktı: model açık anahtarı
naso-license-server keygen-kek --kek-file    "$GIZLI/model-kek.key"         # sır yazdırmaz
```

`keygen` yalnız açık anahtarı yazdırır (gizli değildir). İkisini not edin ve
GitHub repository variables'a girin: `NASO_LICENSE_PUBLIC_KEY`,
`NASO_MODEL_PUBLIC_KEY`. Aynı yere `NASO_LICENSE_SERVER_URL` (lisans sunucusunun
https adresi), `NASO_UPDATE_BASE_URL` ve `NASO_UPDATE_PUBLIC_KEY` da girilir;
`.github/workflows/desktop.yml` bunları derlemeye iletir, tanımsızsa ilgili özellik kapalı kalır.
Önemli: model açık anahtarı olmadan imzalı paket doğrulanamaz; lisans adresi ve
anahtarı olmadan üretim derlemesi model anahtarı alamaz ve algılama çalışmaz.

Sunucuyu başlatma (TLS, sunucunun önündeki ters vekilde sonlanır; `--listen` açıkça verilir):

```sh
naso-license-server serve --db "$VERI/licenses.sqlite" \
  --signing-key "$GIZLI/license-signing.key" --model-kek-file "$GIZLI/model-kek.key"
```

`--model-kek-file` verilmezse `/v1/model-keys` kapalıdır (404) ve istemciler model açamaz.

## 4. Paket üretimi ve yayın

Önkoşul ([ADR 0021](../adr/0021-gomulu-ucuncu-taraf-modeller.md) kararına bağlı): paketlenecek
model **bizim eğittiğimiz** bir modeldir ve lisans/köken kaydı vardır. Operatörün yönettiği
izin listesi (repoda yok, `$GIZLI/owned-models.json`): `{"models":["ad1","ad2"]}`.
Araç FLAME, CC-BY, MICA, BFM, NC, araştırma-only, AGPL ve belirsiz lisans ifadelerini reddeder.

`meta.json` bir model manifest şablonudur (`schema_version`, `name`, `version`, `file`,
`inputs`, `outputs`, `preprocess`, `license`, `encrypted`); `file.sha256`, `file.size_bytes`
ve `encrypted` alanlarını araç şifreli dosyaya göre kendisi yazar.
`license` alanları boş olamaz; `attribution` yalnız `null` olur (üçüncü taraf atfı reddedilir).

Paketleme, kasayla **aynı makinede** çalışır (ağ kullanmaz, doğrudan SQLite dosyasına yazar;
SQLite kilitleri sayesinde sunucu açıkken de çalışır):

```sh
mkdir -p "$YAYIN/AD"        # üst dizin önceden bulunmalı; AD/SURUM'un kendisi yeni olmalı
naso-model-pack --manifest meta.json --input model.onnx --output "$YAYIN/AD/SURUM" \
  --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key" \
  --signing-key "$GIZLI/model-signing.key" --owned-models "$GIZLI/owned-models.json" \
  --confirm-owned-model
```

Düz model standart girdiden de verilebilir (`--input-stdin`); araç düz model veya anahtar için
geçici dosya yazmaz. Çıktı dizini **yeni** olmalıdır. Model imza anahtarını mümkünse yalnız
paketleme sırasında makineye getirin ve işten sonra silin.

- `AD/SURUM` ikilisi kasada bir kez kullanılır. Yayım yarıda kalırsa (`PublishIncomplete`)
  kasada zararsız bir satır kalır; aynı sürüm yeniden kullanılamaz, **yeni sürüm** üretilir.
- Yayın: çıktı dizinini güncelleme sunucusunun model köküne `<kök>/<ad>/<sürüm>/` olarak
  kopyalayın, sonra `catalog.json` sürümünü değiştirin. Sunucu katalogu başlangıçta
  bir kez okur; yeni katalog için güncelleme sunucusunu yeniden başlatın. Önce paket,
  en son katalog yazılır; böylece katalog hiç var olmayan bir pakete işaret etmez.
- Güncelleme sunucusu bugün yalnız `face_detector` ve `face_landmarker` adlarını tanır.
- Yayından sonra: `check-encrypted-models.ps1` CI'da gömülü paketler için aynı denetimi yapar.

## 5. KEK döndürme

KEK'i değiştirmek paketleri ve CEK'leri değiştirmez; kasadaki sarılı kayıtlar yeni KEK ile
yeniden sarılır. Sebepler: görev değişikliği, kuşkulu ifşa (veritabanı sızmadıysa), rutin dönüş.

1. Sunucuyu durdurun. (Çalışan süreç eski KEK'i bellekte tutar; kayıtlar değişince
   anahtar veremez.)
2. Veritabanı dosyasını kopyalayıp yedekleyin (sunucu durmuşken).
3. Yeni KEK: `naso-license-server keygen-kek --kek-file "$GIZLI/model-kek-yeni.key"`
4. Önkontrol: `naso-license-server verify-kek --db "$VERI/licenses.sqlite" --kek-file "$GIZLI/model-kek.key"`
   (eski KEK tüm kayıtları açmalı; çıktı kayıt sayısını söyler).
5. Dönüştürme: `naso-license-server rewrap-kek --db "$VERI/licenses.sqlite" --old-kek-file "$GIZLI/model-kek.key" --new-kek-file "$GIZLI/model-kek-yeni.key"`.
   İşlem **atomiktir**: herhangi bir kayıt açılamazsa hiçbir kayıt değişmez. Eski ve yeni KEK aynıysa reddedilir.
6. Doğrulama: `verify-kek` yeni KEK ile geçmeli, eski KEK ile geçmemeli.
7. Sunucuyu `--model-kek-file "$GIZLI/model-kek-yeni.key"` ile başlatın; bir istemciyle
   (yeni kurulum veya yenileme) model anahtarı alınabildiğini deneyin.
8. Yeni KEK'i yedekleyin; eski KEK dosyasını güvenle silin. **Eski KEK yedeği, eski
   veritabanı yedeklerini açmak için gerekebilir**; hangi yedeklerin ne kadar saklanacağı `[KARAR]`.

## 6. Olay senaryoları

| Olay | Etki | Yapılacak |
|---|---|---|
| Yalnız KEK sızdı, veritabanı sızmadı | Tek başına CEK vermez | §5 ile KEK'i döndürün |
| KEK **ve** veritabanı sızdı / sunucu ele geçirildi | Kayıtlı CEK'ler sızmış sayılır; dağıtılmış şifreli paketler açılabilir | Etkilenen modelleri **yeni sürüm** (yeni CEK) olarak yeniden paketleyip yayınlayın; **sızmış açık model geri alınamaz**. Eski sürümleri kasadan silen komut yok (§8) |
| KEK kayboldu, yedeği de yok | Kasadaki CEK'ler açılamaz; kurulu paketler anahtar alamaz | Tüm modelleri yeni sürümlerle yeniden paketleyin (§4); istemciler yeni sürümü alana kadar algılama çalışmaz. §2 bu yüzden yedek ister |
| Model imza anahtarı sızdı | Saldırgan imzalı sahte paket yayabilir (güncelleme sunucusuna da erişirse) | Yeni anahtar üretin, yeni uygulama sürümü yayımlayın (derlemede tek anahtar); eski sürümleri güncellemeye zorlama politikası `[KARAR]` |
| Lisans imza anahtarı sızdı | Sahte lisans belirteci ve anahtar yanıtı | Yeni anahtar, yeni uygulama sürümü, lisansları yeniden etkinleştirme |
| Lisans iptali | Elindeki anahtar `not_after` (en çok 30 gün) dolana dek çevrimdışı çalışır | En kötü gecikme 30 gün; bu süre `[KARAR]` ile onaylanmalı |

## 7. Yayın öncesi kontrol listesi

- [ ] Üretim anahtarları §3 ile üretildi; açık anahtarlar repository variables'ta
- [ ] `NASO_LICENSE_SERVER_URL`, `NASO_LICENSE_PUBLIC_KEY`, `NASO_MODEL_PUBLIC_KEY`, `NASO_UPDATE_BASE_URL`, `NASO_UPDATE_PUBLIC_KEY` tanımlı; üretim derlemesi `NASO_REQUIRE_ENCRYPTED_MODELS=1` (desktop.yml'de sabit)
- [ ] Gömülü/yayınlanan modeller `naso-model-pack` ile üretildi; `check-encrypted-models.ps1` yeşil
- [ ] ADR 0021 kararı verildi ve uygulandı (yüz bulucu ve landmark paketlerinin durumu)
- [ ] KEK ve veritabanı ayrı yedeklendi; `verify-kek` ile kurtarma tatbikatı yapıldı
- [ ] Sunucu TLS ters vekil arkasında; `--listen` bilinçli verildi; günlükler sır içermiyor
- [ ] EULA hukuk incelemesinden geçti, yer tutucular dolduruldu ([EULA](../EULA.md))
- [ ] Üçüncü taraf lisans ve atıf bildirimleri pakette

## 8. Bu belgenin kapsamadığı / açık işler

- Çift anahtarlı geçiş (derlemede birden çok açık anahtar) yok; anahtar değişimi yeni uygulama sürümü ister.
- Kasadan eski paket sürümünü silme/devre dışı bırakma komutu yok.
- Güncelleme imza anahtarı üretimi ve yayın sunucusunun HTTPS vekili ADR 0019 kapsamındadır.
- Sunucunun barındırıldığı yer, hizmet hesabı, günlük saklama ve izleme: `[KARAR]`.
- Her etkin lisans her kayıtlı paketin anahtarını alabilir (bilinçli sadeleştirme, ADR 0020);
  pakete özel yetki gerekirse ayrı iş.

## 9. Komutların kuru tatbikatı

[`tatbikat.sh`](tatbikat.sh) bu kılavuzdaki komutları (anahtar üretimi ve izinleri, paketleme,
`verify-kek`, `rewrap-kek`, `serve`) geçici dizinde ve **atılacak** anahtarlarla bastan sona çalıştırır;
üretim sırrı veya üretim veritabanı kullanmaz. Sürüm değişikliklerinden sonra ve ilk gerçek
törenden önce çalıştırın:

```sh
cargo build -p naso-license-server --bins
NASO_BIN_DIR=target/debug bash docs/operasyon/tatbikat.sh   # son satır: TATBIKAT TAMAM
```
