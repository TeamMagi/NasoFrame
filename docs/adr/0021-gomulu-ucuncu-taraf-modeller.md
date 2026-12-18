# 0021 — Gömülü üçüncü taraf modellerin üretim koruma politikası

- Durum: **önerildi — ekip ve hukuk kararı bekliyor** (karar verilene kadar kodda değişiklik yok)
- Tarih: 2026-12-18
- Karar verenler: [KARAR: ekip onayı] — hazırlayan: Samet (SAM-18)
- İlgili: [ADR 0003](0003-flame-verisi-sifrelenmez.md), [ADR 0013](0013-algilama-sozlesmesi-ve-mediapipe-hatti.md), [ADR 0019](0019-guncelleme-ve-geri-alma.md), [ADR 0020](0020-model-paketi-koruma.md)

## Bağlam

Bugün algılama hattının iki modeli de üçüncü taraftır: `face_detector` (BlazeFace short range)
ve `face_landmarker` (Face Mesh V2). İkisi de Google'ın MediaPipe `face_landmarker.task`
paketinden `tf2onnx` ile dönüştürülür; model kartları Apache-2.0 diyor, eğitim verisi kartta
belirtilmemiş ([lisans kaydı](../LISANS_KAYDI.md)). Hattın güncelleme yolu (`ModelUpdateCache`,
güncelleme sunucusu) bugün yalnız bu iki paket adını tanır. Kendi modellerimiz (M1, M6, M3)
henüz bu yola bağlı değil; M3 (kendi yoğun landmark, GOR-12) ⬜.

SAM-18'in üç kuralı birleşince **üretim derlemesi bu iki modeli yükleyemez**:

1. Üretim derlemesi (`NASO_REQUIRE_ENCRYPTED_MODELS=1`) korumalı yükleyicide düz modeli reddeder;
   masaüstü CI'ı gömülü her `.onnx` dosyasının şifreli manifestle eşleşmesini ister.
2. `naso-model-pack` yalnız "kendi modelimiz" beyanıyla ve izin listesiyle paketler;
   üçüncü taraf atfı dolu paketi reddeder. ADR 0020 de bu modelleri ekip onayı olmadan listeye almaz.
3. Plan §D.4 "şifreleme hakkı ve köken kaydı gözden geçirilmeli; gerekirse kendi modelleriyle
   değiştirilmesi üretim önkoşuludur" der.

Sonuç: şu an bu iki model ne şifreli paketlenebilir ne düz yüklenebilir. Bu bir **üretim engelidir**.

Hukuki girdiler (doğrulanmadı; hukuk teyidi gerekir):

- Apache-2.0'da CC-BY-4.0'ın "teknik önlemle kısıtlama yapılamaz" maddesi benzeri bir yasak
  bilinmiyor; ama dağıtımda lisans kopyası, değişiklik bildirimi (dönüştürme bir değişikliktir)
  ve NOTICE/atıf gerekir (madde 4). Şifreli dağıtım bunları engellemez, ürün içi
  "Lisanslar / Atıflar" ekranı ve `ThirdPartyNotices.txt` bu bildirimleri taşımalıdır.
- ADR 0003 M1–M6'yı "kendi eğittiğimiz modeller" sayıyor. Ancak M1'in hedefleri FLAME
  şablonuna (topoloji/UV) bağlı ve eğitim verisi FLAME 2023 Open'dan türetilmiş sentetik
  görüntülerdir. Eğitilmiş ağırlıkların FLAME lisansında "uyarlanmış materyal" sayılıp
  sayılmadığı ve CC-BY-4.0'ın teknik önlem maddesine takılıp takılmadığı **belirsizdir**.
  ADR 0003'ün bekleyen yazılı teyidiyle (ps-license@tue.mpg.de) birlikte sorulmalıdır.
  Bu soru üçüncü taraf modellerden bağımsızdır ve M1'in şifrelenmesini de etkileyebilir.

## Karar

**Karar henüz verilmedi.** Aşağıdaki seçeneklerden biri seçilip hukuk teyidiyle onaylanır.

### Seçenek 1 — Onaylı izinli lisanslı üçüncü taraf modelleri de şifrele (önerilen kısa vade)

Paketleme aracına, kayıt numaralı açık bir "üçüncü taraf onayı" yolu eklenir (ör.
`--third-party-approval KAYIT_NO`): yalnız izinli lisanslar (Apache-2.0, MIT, BSD, ISC),
dolu atıf alanı ve ekip onay kaydı olan paketler geçer; FLAME, CC-BY, NC, araştırma-only,
AGPL ve belirsiz lisanslar yine reddedilir. Çalışma zamanı, CI betiği ve politika değişmez;
"üretimde her model şifreli" değişmezi korunur.
Eksi: koruma değeri yok denecek kadar azdır (model zaten herkese açık), EULA'nın tersine
mühendislik yasağı bu modellere uygulanmaz (EULA §3), kasa/CEK işletimi gereksiz yük getirir.
Tahmini iş: küçük (araç + testler + belge).

### Seçenek 2 — Düz ama imzalı üçüncü taraf paketine dar istisna

İmzayla kapsanan manifest alanıyla ("açık dağıtım") korumalı yükleyici yalnız bu işaretli
paketler için düz modele izin verir; CI betiği buna göre genişler. Dürüst ve operasyonel
yükü azdır. Eksi: sözleşme/şema değişikliği (`MODEL_SCHEMA_VERSION`, ADR), güvenlik politikasında
ikinci yol (saldırı yüzeyi, ek test), iki ayrı yükleme akışı. Tahmini iş: orta.

### Seçenek 3 — Üretimden önce kendi modellerimizle değiştirmek

Hukuken en temizi; takvimi başkalarına bağlı (M3 GOR-12 ⬜; dedektör için ayrı iş).
Bu süre boyunca üretim derlemesi algılama yapamaz (ya da koruma politikası kapatılır).
Tek başına kabul edilebilir bir yol değil; Seçenek 1 veya 2 ile birlikte uzun vadeli hedeftir.

## Öneri

Kısa vade **Seçenek 1**, hukuk "Apache-2.0 ağırlıklarının şifreli dağıtımına itiraz yok" derse;
uzun vade Seçenek 3. Gerekçe: en küçük kod değişikliği, çalışma zamanında ve CI'da politika değişikliği
yok, güvenliği sade tutar. Hukuk itiraz ederse Seçenek 2. Bu bir mühendislik görüşüdür; karar
ekip ve hukuk içindir.

## Karar gerektirenler (kontrol listesi)

- [ ] Seçenek 1 / 2 / 3 hangisi? (karar sahibi, tarih)
- [ ] Hukuk: Apache-2.0 model ağırlıklarının şifreli dağıtımı ve bildirim koşulları
- [ ] Hukuk: M1/M6'nın FLAME türevi sayılma riski ve ADR 0003'ün FLAME teyidi
- [ ] Kabul edilirse bu ADR "kabul edildi" yapılır; seçilen seçenek için iş açılır

## Sonuçlar

- Bu ADR kabul edilene kadar `naso-model-pack` sahiplik kapısı **gevşetilmez**; üçüncü taraf
  modeller "kendi modelimiz" beyanıyla izin listesine alınmaz (yanlış beyanı kriptografi saptayamaz).
- Üretim yayını bu karar verilmeden yapılamaz; kontrol listesine
  ([işletim kılavuzu §7](../operasyon/model-koruma-uretim.md)) işlenmiştir.
