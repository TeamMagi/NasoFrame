# Ürün Planı: Fotoğraftan Kişiye Özel 3D Kafa ve Burun Simülasyonu

> Sürüm: 0.6 (taslak) · Tarih: 10 Aralık 2026 · Son durum güncellemesi: 13 Aralık 2026
> Durum: Ekip onayı bekliyor. "Açık kararlar" bölümündeki maddeler kapanmadan Faz 1'e geçilmez.
>
> **0.6'da değişenler:** Sadık'ın 17–24. hafta yükünü azaltmak için SAD-14, SAD-15 ve SAD-17 pilot sonrasına kaydırıldı (bağımlılık değişmedi). Ürünü **yalnız klinik personeli, klinik içinde** kullanır; hastanın erişimi yok, evden çekim yok. Telefon tarafı QR'lı web sayfası yerine **çekim uygulaması** (iOS/Android) oldu; dosyalar klinik Wi-Fi'ı üzerinden doğrudan bilgisayara gider. Bulut aktarma kutusu (relay) ve hasta paylaşım linki kaldırıldı: **hasta verisi hiçbir koşulda buluta çıkmaz** (§1, §2, §3, §5.1.1, §8, §9, §10, §11–§14).
>
> **0.5'te değişenler:** Dağıtım modeli **yerel** oldu: işleme ve hasta verisi kliniğin bilgisayarında, bulutta yalnız lisans, güncelleme ve uçtan uca şifreli aktarma (§1, §3, §9, §10). Telefondan aktarma akışı ve iOS/Android farkları (§5.1.1), donanım seviyeleri (§9.1), Samet'in görev listesi, bağımlılıklar, entegrasyon noktaları, yol haritası, riskler ve açık kararlar buna göre güncellendi. Yeni ortak görev: ORT-6 (telefon çekim testi).
>
> **0.4'te değişenler:** Görev takası: Görkem ↔ Samet ve Serhat ↔ Sadık görev listeleri yer değiştirdi (görev kodları yeni sahibin önekini aldı).
>
> **0.3'te değişenler:** Kişi bazlı görev listeleri, kişiler arası bağımlılık tablosu, entegrasyon noktaları ve çapraz inceleme düzeni eklendi (§11).
>
> **0.2'de değişenler:** FLAME 2023 Open (CC-BY-4.0) bulgusu ve şekil modeli kararı (§4.3); yeni **Model eğitimi planı** (§6); başka bir hackathon takımının (Nose Studio) yöntemlerinden çıkan teknikler (§5, §15); lisans tablosu genişletildi; yol haritası eğitim işleriyle güncellendi.

---

## 1. Amaç ve konumlandırma

**Ne yapıyoruz:** Telefonla çekilen fotoğraf/videodan kişiye özel, dokulu, düzenlenebilir 3D kafa üreten ve burun biçimini ölçülebilir araçlarla simüle eden bir yazılım.

**Kime satıyoruz (öneri):** B2B — estetik/plastik cerrahi ve KBB klinikleri. Hekim, hastayla konsültasyonda simülasyonu birlikte yapar; hastaya rapor verir.

**Nasıl çalışır:** Yazılım kliniğin bilgisayarına kurulan bir masaüstü uygulamasıdır. Fotoğraflar, 3D modeller ve hasta kayıtları **klinikte kalır; biz hasta verisi saklamayız.** Fotoğraf ve videoları **yalnız klinik personeli**, klinik içinde, NasoFrame çekim uygulamasıyla çeker ya da yükler; dosyalar klinik Wi-Fi'ı üzerinden şifreli olarak doğrudan bilgisayara gider. **Hastanın ürüne erişimi yoktur.** Hasta verisi hiçbir koşulda buluta çıkmaz; bulutta yalnız lisans ve güncelleme servisleri vardır.

**Ne değiliz:** Tıbbi tanı aracı değiliz. Cerrahi sonuç garantisi, iyileşme/şişlik tahmini, klinik ölçüm iddiası yoktur. Ürün "konsültasyon ve görselleştirme aracı" olarak konumlanır (tıbbi cihaz regülasyonu riskini azaltmak için bu dil pazarlamada, sözleşmede ve arayüzde tutarlı kullanılır).

---

## 2. Temel ilkeler

1. **Sıfırdan yazım (clean room).** Eski hackathon reposundan ve **başka takımların repolarından** kod, üretilmiş dosya, veri veya doküman kopyalanmaz. Yayımlanmış makalelerdeki ve incelenen projelerdeki *yöntemler/fikirler* serbesttir, *kod* değildir.
2. **Sadece ticari kullanıma izin veren bileşenler.** Kod lisansı + ağırlık lisansı + eğitim verisi lisansı üçü birden kontrol edilir. Biri bile NC (non-commercial) ise bileşen kullanılmaz.
3. **Çalışan üründe tek dil: Rust.** Python yalnız çevrimdışı (eğitim, veri, değerlendirme) tarafta kalır ve müşteriye gitmez.
4. **Kendi modellerimizi eğitiriz.** Hazır ağırlıkların çoğu ticari kullanıma kapalı verilerle eğitilmiş. Kalitenin ve rekabet avantajının kaynağı kendi verimiz ve kendi modellerimizdir.
5. **Önce ölçüm, sonra iyileştirme.** Her kalite iddiası referans veri setine karşı mm cinsinden ölçülür. Ölçülmemiş iyileştirme "iyileşme" sayılmaz.
6. **Gizlilik varsayılan.** Yüz verisi biyometrik/özel nitelikli kişisel veridir; minimum veri, şifreleme, saklama süresi ve açık rıza tasarımın parçasıdır. Hasta verisi kliniğin dışına çıkmaz; ağdan geçtiği tek yer (klinik içinde telefon → bilgisayar) şifrelidir. Hastanın ürüne doğrudan erişimi yoktur.
7. **Genel/ortalama kafa asla kişiye ait model gibi sunulmaz.** Başarısızlık açıkça başarısızlık olarak gösterilir.

---

## 3. Mimari

### 3.1 Genel karar

**Dağıtım modeli: yerel, yalnız klinik içi.** Ürün kliniğin bilgisayarında çalışır, yalnız klinik personeli kullanır. Hasta verisi buluta hiç çıkmaz.

| Katman | Dil / teknoloji | Gerekçe |
|---|---|---|
| Ürün çalışma zamanı (yerel sunucu, pipeline, inference, geometri, doku, export, depolama) | **Rust**, kliniğin makinesinde | Tek ikili; Windows ve macOS'ta, her GPU'da ve CPU'da çalışır |
| Masaüstü kabuğu | **Tauri** (Rust + sistem WebView) | Arayüz web teknolojisiyle yazılır, çekirdek aynı süreçte Rust; Electron'a göre çok küçük kurulum |
| Model inference | **ONNX Runtime (`ort` crate)**; CUDA / TensorRT / DirectML / CoreML yürütücüleri | Modeller PyTorch'ta eğitilir, ONNX'e çevrilir; çalışma zamanında Python yok |
| GPU hesap (rasterizer, görünürlük, atlas, diferansiyellenebilir fit) | **wgpu** (gerekirse Burn) | Üretici bağımsız (Vulkan/DX12/Metal); NC lisanslı rasterizer ihtiyacı yok |
| Yerel depolama | **SQLite (şifreli) + şifreli dosya deposu** | Sunucu kurulumu gerektirmez; anahtar işletim sisteminin anahtar deposunda |
| Arayüz | **React + TypeScript + Three.js** (Tauri içinde), burun araçları **Rust → WASM** | Araç çekirdeği çekirdekte ve arayüzde aynı kod |
| Çekim uygulaması | **React Native + VisionCamera** (iOS + Android), yalnız klinik personeli | Tam çözünürlüklü foto ve video; tek kod tabanı; arayüz ekibinin React bilgisi kullanılır |
| Bulut servisleri (hasta verisi yok) | **Rust (axum)** | Yalnız lisans ve güncelleme |
| Çevrimdışı (veri, sentetik üretim, eğitim, değerlendirme) | **Python + PyTorch** | Ekosistem burada; müşteriye gitmez |

### 3.2 Akış

```text
┌──────────── ÇEVRİMDIŞI, BİZDE (Python) ────────────────────────┐
│ veri toplama · sentetik veri üretimi (FLAME 2023 Open + render) │
│ model eğitimi · değerlendirme · ONNX export                     │
└──────────────────────┬──────────────────────────────────────────┘
                       │ imzalı, şifreli model paketleri
┌──────────────────────▼──────────────────────────────────────────┐
│ BULUT (hasta verisi yok): lisans + güncelleme sunucusu           │
└──────────────────────┬──────────────────────────────────────────┘
                       │ lisans / uygulama ve model güncellemeleri
═══════════════════════╪═══════════ KLİNİK ════════════════════════
┌──────────────────────▼──────── KLİNİK BİLGİSAYARI (Rust + Tauri) ─┐
│ arayüz   : React + Three.js, burun araçları (WASM)                │
│ api      : yerel axum sunucusu (arayüz + LAN'daki diğer koltuklar)│
│ link     : telefon eşleştirme, klinik Wi-Fi'ı üzerinden alım      │
│ queue    : süreç içi iş kuyruğu, GPU semaforu                     │
│ worker   : aşama orkestrasyonu (açılışta modelleri yükler, ısınır)│
│   ├ ingest   : decode, EXIF, kalite, yüz bulma, otomatik açı etiketi│
│   ├ perceive : landmark, segmentasyon, YOĞUN ÖNCÜLLER (normal + UV)│
│   ├ fit      : çok görüntülü şekil fit'i                          │
│   ├ refine   : burun ince ayarı, saç hacmi, (derinlik/MVS detay)  │
│   ├ texture  : görünürlük, kazanç eşleme, çok bantlı harmanlama   │
│   └ package  : GLB, bölge/rig dosyası, değişiklik JSON'u          │
│ store    : SQLite (şifreli) + şifreli dosya deposu, yedekleme     │
│ license  : etkinleştirme, model paketi imza doğrulama / şifre çözme│
└──────────────────────▲────────────────────────────────────────────┘
                       │ klinik Wi-Fi'ı, TLS (yedek: USB kablo)
┌──────────────────────┴──── TELEFON / TABLET (çekim uygulaması) ───┐
│ yalnız klinik personeli · eşleştirilmiş cihaz · seans seçimi      │
│ rehberli foto/video çekimi · galeriden yükleme · telefonda iz yok │
└───────────────────────────────────────────────────────────────────┘
```

### 3.3 Repo yapısı (tek monorepo)

```text
/crates
  api/          yerel HTTP sunucusu (axum): arayüz ve LAN'daki diğer koltuklar
  queue/        süreç içi iş kuyruğu, GPU semaforu
  worker/       aşama orkestrasyonu (Stage zinciri)
  store/        yerel şifreli depolama: SQLite + dosya deposu, imha, yedekleme/geri yükleme
  license/      lisans etkinleştirme, model paketi imza doğrulama ve şifre çözme
  imaging/      decode, EXIF, kalite, atlas
  perceive/     ort ile model çalıştırma (yüz bulma, landmark, segmentasyon, yoğun öncüller)
  facemodel/    şekil modeli yükleme, değerlendirme, topoloji, bölgeler
  fit/          optimizasyon (LM / Gauss-Newton, analitik Jacobian)
  refine/       burun ince ayarı, saç hacmi, derinlik tabanlı detay
  render/       wgpu rasterizer, görünürlük, diferansiyellenebilir silüet/normal
  mesh/         alt bölümleme, normaller, dikişler, Laplacian
  glb/          GLB okuma/yazma
  nose/         burun araçları ve ölçümler (native + WASM)
  contracts/    paylaşılan veri sözleşmeleri (serde tipleri, sürümlü)
  link/         telefon eşleştirme ve klinik Wi-Fi'ı üzerinden foto/video alımı
/desktop        Tauri kabuğu: kurulum paketleri (Windows MSI, macOS DMG), otomatik güncelleme
/web            React + Three.js arayüzü (Tauri içinde)
/mobile         çekim uygulaması: React Native + VisionCamera (iOS + Android)
/ml             Python: sentetik veri, eğitim, değerlendirme, ONNX export (ayrı ortam)
  synth/        sentetik veri üretim hattı
  train/        model eğitim kodları
  eval/         referans set değerlendirmesi, regresyon raporları
  export/       ONNX dönüşümü, kuantizasyon, parite testleri
/models         model paketleri manifesti (dosyalar Git dışında, sürümlü depoda)
/docs           mimari, kararlar (ADR), lisans kaydı, sözleşmeler, model kartları
/deploy         bulut servisleri (lisans, güncelleme) dağıtımı
```

### 3.4 Veri sözleşmeleri

- Tüm sözleşmeler `crates/contracts` içinde tek yerde, `schema_version` alanlı.
- Birimler: geometri metre, arayüz ve değişiklik JSON'u mm/derece.
- Eksen kuralı tek yerde yazılı (örn. +Y yukarı, +Z ileri, +X kişinin solu) ve testle doğrulanır.
- GLB köşe sırası ↔ şablon köşe sırası eşlemesi sözleşmede; frontend köşeleri asla yeniden sıralamaz (`mergeVertices` vb. yasak, testle korunur).
- Alan, birim veya anlam değişikliği = yeni sürüm + ADR.
- Frontend tipleri Rust tiplerinden otomatik üretilir (`ts-rs` veya JSON Schema).

---

## 4. Lisans politikası ve bileşenler

### 4.1 Kurallar

- Her dış bileşen `docs/LISANS_KAYDI.md` dosyasına eklenmeden kullanılmaz.
- Kayıtta zorunlu alanlar: bileşen, sürüm/commit, kaynak URL, **kod lisansı**, **ağırlık lisansı**, **eğitim verisi ve lisansı**, ticari kullanım (evet/hayır/şartlı), atıf yükümlülüğü, kontrol eden kişi, tarih.
- NC, "research only", "academic use", CC-BY-NC, CC-BY-NC-SA, AGPL (SaaS riski) → **ret** (AGPL için istisna ancak hukuki görüşle).
- Belirsiz durum = ret, ta ki yazılı olarak netleşene kadar.
- Lisans dosyası **olmayan** repo = "tüm hakları saklı"; kodu kullanılamaz (yalnızca fikirleri incelenebilir).
- CI'da `cargo-deny` (Rust) ve npm lisans denetimi zorunlu; izin listesi: MIT, Apache-2.0, BSD-2/3, ISC, Zlib, MPL-2.0, CC0, CC-BY-4.0 (atıfla), Unicode.
- Atıf gerektiren bileşenler (CC-BY-4.0 vb.) için ürün içinde "Lisanslar / Atıflar" sayfası.

### 4.2 Aday bileşenler (her biri eklenmeden önce yeniden doğrulanacak)

| İhtiyaç | Aday | Uzak durulacaklar |
|---|---|---|
| Yüz şekil modeli | **FLAME 2023 Open (CC-BY-4.0)** — birincil aday, bkz. §4.3. Yedek: ICT-FaceKit (MIT olduğu belirtiliyor — doğrula) | FLAME 2017/2019/2020/2023 (standart), FLAME doku uzayı (CC-BY-NC-SA), BFM, FaceScape, FaceWarehouse, UHM, MICA |
| Yüz bulma | MediaPipe BlazeFace (Apache-2.0), YuNet | InsightFace/RetinaFace ağırlıkları, FaceBoxes ağırlıkları (eğitim verisi kontrol edilmeli) |
| Landmark | MediaPipe Face Landmarker (Apache-2.0); orta vadede kendi modelimiz | dlib 68 (300-W), InsightFace, PIPNet ağırlıkları (kod MIT ama 300W/WFLW ile eğitilmiş — veri lisansı sorunlu) |
| Segmentasyon / yüz ayrıştırma | MediaPipe selfie multiclass (Apache-2.0); orta vadede kendi modelimiz | CelebAMask-HQ ile eğitilmiş modeller, facer/FaRL ağırlıkları (eğitim verisi belirsiz) |
| Yoğun öncüller (normal, UV yazışması) | **Kendi modelimiz** (§6) | Pixel3DMM (CC-BY-NC 4.0), RealDenseFace ağırlıkları (eğitim verisi belirsiz) |
| Görsel omurga (eğitimde başlangıç ağırlığı) | DINOv2 (Apache-2.0 — doğrula), ImageNet ile eğitilmiş genel omurgalar (lisansı tek tek kontrol) | Lisansı NC olan omurgalar |
| Derinlik / normal tahmini | Depth Anything V2 Small (Apache-2.0), MiDaS (MIT) | Depth Anything V2 Base/Large, Sapiens |
| Çok görüntülü rekonstrüksiyon | COLMAP (BSD), gsplat (Apache-2.0), Brush (Rust, Apache-2.0); VGGT'nin ticari sürümü → lisansı doğrula | Inria 3DGS orijinal kodu, DUSt3R/MASt3R, OpenMVS (AGPL) |
| Rasterizer | Kendi wgpu kodumuz | nvdiffrast |
| Diferansiyellenebilir render (yalnız eğitim/çevrimdışı) | PyTorch3D (BSD), Mitsuba 3 / Dr.Jit (BSD) | nvdiffrast |
| Sentetik veri: ışık | Poly Haven HDRI'ları (CC0 — doğrula) | Lisansı belirsiz HDRI paketleri |
| Sentetik veri: render | Blender (GPL — üretilen görüntüler GPL'e tabi değil; araç sadece çevrimdışı), kendi renderer'ımız | — |
| Sentetik veri: saç, gözlük, aksesuar | Ticari lisansla satın alınan varlıklar veya kendi modellediklerimiz | Lisansı "editorial/personal use" olan varlıklar |
| Rust temel | axum, tokio, ort, wgpu, burn, nalgebra/faer, image, serde, rusqlite | — |
| Masaüstü kabuğu | Tauri (MIT/Apache-2.0) | — |
| Yerel veritabanı şifrelemesi | SQLCipher Community (BSD benzeri — doğrula) ya da uygulama düzeyinde şifreleme | Ticari lisans gerektiren şifreleme eklentileri |
| Kriptografi | RustCrypto / rustls / ring; telefonda platformun kripto API'leri | Kendi yazdığımız kripto algoritmaları |
| Çekim uygulaması | React Native (MIT), react-native-vision-camera (MIT); canlı landmark için MediaPipe Tasks (Apache-2.0) ya da onnxruntime-react-native (MIT) | Lisansı belirsiz kamera/AR SDK'ları |
| Video çözme | İşletim sisteminin çözücüleri (Windows Media Foundation, macOS AVFoundation) | Ürüne gömülü HEVC çözücüler (patent riski) |
| Frontend | React, Three.js (MIT) | Çevrimdışı ortamda dış HDR indiren hazır ortam haritaları (yerelde barındır) |
| Veri setleri | Kendi topladığımız (rızalı) veri, kendi sentetik verimiz | FFHQ, CelebA, 300-W, WFLW, NPHM, FaceScape, Ava256 ve çoğu akademik yüz veri seti |

### 4.3 Şekil modeli kararı: FLAME 2023 Open

MPI'nin resmî FLAME sitesinde (flame.is.tue.mpg.de, 9 Aralık 2026'da okundu) **FLAME 2023 Open** modelinin **CC-BY-4.0** ile yayımlandığı yazıyor. Lisans sayfasındaki ifade: model **ticari kullanım dahil** her amaçla paylaşılabilir ve uyarlanabilir. Koşullar ve kısıtlar:

- **Atıf zorunlu:** kaynak gösterilir, lisansa link verilir, değişiklik yapıldıysa belirtilir; sonuç raporlanırken FLAME makalesine atıf yapılır.
- **Yasak kullanımlar:** pornografik içerik; sahte, iftira niteliğinde, yanıltıcı veya karalayıcı içerik üretimi. (Ürünümüz bunlara girmiyor, kullanım koşullarımıza da aynı yasakları yazacağız.)
- **Yalnız Open model:** standart FLAME 2017/2019/2020/2023 ve **FLAME doku uzayı (CC-BY-NC-SA)** ticari kullanıma kapalı kalıyor. Doku tamamen kişinin kendi fotoğraflarından ya da kendi albedo modelimizden üretilecek.
- **İfade tabanı farklı:** sitede standart 2023 ile Open arasında ifade parametreleri için dönüşüm betiği var, yani ifade parametreleri birbirinin yerine geçmiyor.

**Ek bulgu (2026-12-10 site okuması):** Lisans, CC-BY-4.0'ın "teknik önlemle kısıtlama yapılamaz" maddesini içeriyor. Bu yüzden FLAME 2023 Open verisi model paketi şifrelemesine (SAM-18) sokulmaz, EULA'daki tersine mühendislik yasağı FLAME verisini kapsamaz; şifreleme yalnız kendi modellerimize uygulanır. Ayrıntı: `docs/LISANS_KAYDI.md` notları.

**Doğrulama durumu (Faz 0):**
- [x] `FLAME2023Open.zip` indirilip doğrulandı: 5.023 köşe / 9.976 yüz, topoloji, şekil/ifade/poz bileşenleri ve landmark embedding mevcut; doku yok (`docs/LISANS_KAYDI.md`).
- [x] UV ve bölge maskeleri Open pakette olmadığı için **kendimiz ürettik**: `docs/contracts/topology/flame2023_open.topology.json` (standart FLAME paketinden ya da MICA'dan alınmadı).
- [x] Lisans metninin tarihli tam kopyası arşivlendi: `docs/lisanslar/flame-2023-open-2026-12-12.txt`.
- [ ] Mümkünse MPI'ye (`ps-license@tue.mpg.de`) kısa bir e-postayla kullanım senaryomuz için yazılı teyit isteyin.

**Sonuç:** Doğrulamalar olumluysa **FLAME 2023 Open birincil şekil modeli olur.** Topoloji, rig, burun bölgeleri ve sentetik veri üretimi bunun üstüne kurulur. Olumsuzsa yedek plan ICT-FaceKit'tir.

---

## 5. Kalite stratejisi (3D çıktıyı iyi yapmak)

> İlk sürümün kalitesi, kendi modellerimiz eğitilene kadar sınırlı olabilir. Fark, aşağıdaki adımlarla ve kendi verimizle kapatılır. Bu veri aynı zamanda ürünün kopyalanamaz rekabet avantajıdır.

### 5.1 Çekim ve girdi doğrulama (en ucuz, en büyük kazanç)
- **Rehberli çekim:** çekim uygulamasında canlı landmark; yaw/pitch hedeflerine ulaşınca otomatik çekim; bulanıklık (Laplacian varyansı), parlaklık, yüz boyutu, gözlük ve saç örtmesi kontrolü.
- **Otomatik açı etiketleme ve düzeltme:** her fotoğrafın yaw/pitch/roll değeri MediaPipe dönüşüm matrisinden hesaplanır. Yanlış slota konmuş fotoğraf (örn. sağ/sol karışması) otomatik düzeltilir ya da kullanıcı uyarılır. Not: MediaPipe büyük açılarda yaw'ı olduğundan küçük ölçer, gerçek profillerde çoğu zaman yüz bulamaz. Profil doğrulaması bu yüzden ayrı bir yöntemle yapılmalı.
- **Engelleyici / uyarı ayrımı:** zorunlu görünüm eksikse veya yüz yoksa iş durur; diğer sorunlar Türkçe ve anlaşılır uyarı olarak gösterilir.
- **Klinik standart set:** ön, sağ/sol oblik (≥40°), sağ/sol profil (90°), **bazal (alttan)**.
- **Bazal fotoğrafın hizalanması:** diğer görünümlerdeki landmark'lar fit edilmiş mesh üzerine ışın atımıyla 3B'ye taşınır; bazal fotoğraftaki aynı landmark'larla PnP-RANSAC (odak uzaklığı ızgarasıyla) çözülerek kamerası bulunur. İlk aşamada yalnız dokuya katkı verir, fit'e girmez; güvenli hizalanamazsa sessizce atlanır ve sebebi kaydedilir.
- **Video:** 5–10 sn kafa çevirme videosu. İlk aşamada fotoğraflar arasındaki açı boşluklarını (≈±20°, ≈±60–70°) en keskin ve en dik karelerle doldurur. Telefon video yönü meta verisi elle uygulanır. Çekimi klinik personeli arka kamerayla yapar (ön kameradaki ayna görüntüsü riski yok). Uzun vadede video ana yol olur (§5.3).
- **Derinlik sensörü (opsiyonel):** iPhone TrueDepth / ARCore ile metrik ölçek. Yoksa ölçek önseli (iris vb.) kullanılır ve `estimated` olarak işaretlenir.

### 5.1.1 Çekim uygulaması ve bilgisayara aktarma

Ürünü **yalnız klinik personeli, klinik içinde** kullanır. Hasta uygulamaya ya da yazılıma erişmez; evden çekim yoktur.

**Akış:**
1. **Eşleştirme (bir kez):** masaüstünde "Ayarlar → Cihaz ekle" bir QR gösterir. Uygulama QR'ı okuyunca bilgisayarın adresini ve sertifika parmak izini öğrenir; bundan sonra yalnız o bilgisayarla, sabitlenmiş anahtarlı TLS ile konuşur. Eşleştirme masaüstünden istenildiği an iptal edilebilir.
2. **Giriş ve seans:** personel klinik kullanıcısıyla girer; hasta/seans listesi bilgisayardan gelir, telefonda saklanmaz.
3. **Çekim:** rehberli foto çekimi (canlı landmark, hedef açıda otomatik çekim, kalite kontrolleri) ve 5–10 sn kafa çevirme videosu. Ya da **galeriden yükleme**: seçilen foto/videolar da bilgisayarda aynı açı/bulanıklık/ışık kontrollerinden geçer.
4. **Aktarma:** klinik Wi-Fi'ı üzerinden doğrudan bilgisayara (mDNS ile bulunur). Yarıda kalan yükleme devam ettirilir. Masaüstünde canlı ilerleme: "✓ Ön, ✓ Sol oblik, ⧗ Sağ profil".
5. **Telefonda iz kalmaz:** uygulamada çekilen dosyalar galeriye kaydedilmez, teslim onayından sonra telefondan silinir. iPhone'un HEIC fotoğrafları telefonda JPEG'e çevrilir; video H.264 olarak kaydedilir.

**Klinik dışında çalışmaz:** uygulama eşleştirildiği bilgisayara ulaşamıyorsa çekim ve yükleme kapalıdır. İnternet gerekmez; bulut bu akışta hiç yer almaz.

**Klinik Wi-Fi'ı cihazları birbirinden yalıtıyorsa** (misafir ağı, AP izolasyonu): telefon USB kabloyla bağlanıp aktarılır; kurulum kılavuzunda ağ gereksinimi yazılır. Masaüstünde klasörden içe aktarma her zaman açıktır.

**Cihaz önerisi:** personelin kişisel telefonu yerine **kliniğe ait bir iPhone/iPad ya da Android cihaz.** Hem KVKK riski azalır (personel ayrılınca cihaz klinikte kalır, galeriden yükleme kişisel arşive karışmaz) hem de hep aynı cihazla çekim kaliteyi tutarlı yapar. Önerilen cihaz listesi ORT-6 ile çıkar.

**Platform notları (ORT-6 ile doğrulanacak):** VisionCamera iOS ve Android'de tam çözünürlüklü fotoğraf ve yüksek kaliteli video verir. Derinlik sensörü (TrueDepth / ARCore) ile metrik ölçek sonraki sürümde eklenir (SAD-17).

### 5.2 Geometri: taban fit
- **Yoğun ekran-uzayı öncüller (en önemli kalite adımı):** seyrek landmark (~70–478 nokta) yerine, her yüz pikseli için **yüzey normali** ve **şablon UV yazışması** tahmin eden bir ağ (Pixel3DMM makalesindeki yaklaşım; ağırlıkları NC olduğundan **kendi modelimizi eğitiriz**, §6). Fit'te on binlerce piksel kısıt olarak kullanılır.
- **Çok görüntülü ortak kimlik fit'i:** tüm görünümler tek kimlik (şekil) paylaşır, her görünümün kendi pozu ve ifadesi olur. Kayıplar: yoğun UV yazışması + normal uyumu + silüet + landmark + şekil önseli. Rust'ta analitik Jacobian'lı LM/Gauss-Newton; gerekirse wgpu üzerinde diferansiyellenebilir silüet/normal.
- **Kalite ön ayarları:** `hızlı` (az iterasyon, ince ayar yok) ve `yüksek` (tam iterasyon + ince ayarlar). Hekim konsültasyon sırasında hızlı sonucu görür, yüksek kalite arka planda tamamlanır.
- **İfade:** dışa aktarılan mesh ön fotoğraftaki kendi göz kapağı ve dinlenme ifadesini korur (seçenekli); burun araçları nötr şekil üzerinde tanımlıdır.

### 5.3 Geometri: detay ve ince ayarlar
1. **Burun ince ayarı (silüet + normal):** tek bir köşe başına ofset alanı tüm görünümlerde ortak çözülür. Kayıp: burun çevresi pencerede silüet uyumu + tahmin edilen normallerle uyum + ofsetin Laplacian'ı (detay korunur, sadece pürüzsüz deformasyon) + büyüklük cezası. Burun maskesinde ağırlık 1, çevresinde smoothstep ile sıfıra iner; dudak ve göz bölgeleri sabit; ofset büyüklüğüne üst sınır (≈6 mm). **Normal kaybı sayesinde ön ve 45° fotoğraflarda da çalışır**; yalnız kontur taşmasına bağlı kalmaz (hackathon sürümündeki "kontur görünmüyor, ince ayar atlandı" sorununu doğrudan hedefler).
2. **Saç hacmi:** FLAME kel bir kafadır; fit kafatasını saçın 1–3 cm içine yerleştirir. Yalnız saçlı deri/ense köşelerinde, normal yönünde, **sadece dışa doğru** ve pürüzsüz bir yer değiştirme, baş maskesi silüetine (yüz + saç + kulak) uyacak şekilde optimize edilir. Yüz, burun ve köşe sırası değişmez.
3. **Derinlik tabanlı detay (opsiyonel):** ileri beslemeli çok görüntülü bir derinlik modeli (ticari lisanslı olanı) ile her görünüm için derinlik haritası alınır. Ölçek ve kayma burun hariç yüze göre hizalanır, ardından kamera ışınları boyunca köşe başına ofset tek bir seyrek lineer çözümle bulunur (VGGTFace makalesindeki yaklaşımın sadeleştirilmiş hali).
4. **Videodan çok görüntülü rekonstrüksiyon + NICP:** Gaussian splatting/MVS ile gerçek yüzey çıkarılır, şablon topoloji bu yüzeye non-rigid olarak kaydedilir. Topoloji ve rig sabit kalır.
5. **Burun bölgesi:** yerel daha yoğun alt bölümleme; profil ve bazal silüetle ek kısıt.

> Kural: tüm ince ayarlar **köşe sırasını korur**. Böylece bölge/araç dosyaları geçerli kalır.

### 5.4 Doku
- Her görünüm UV uzayına izdüşürülür ve **orijinal çözünürlüklü fotoğraftan** örneklenir (kırpılmış küçük kopyadan değil).
- **Ağırlık = görünürlük × bakış açısı × görünüm önseli × yüz ayrıştırma maskesi.** Kıyafet, arka plan, gözlük, şapka, kolye pikselleri dokuya girmez.
- **Kazanç eşleme:** tüm görünümler renk/parlaklık olarak ön görünüme eşlenir.
- **Çok bantlı harmanlama:** ince detay en iyi görünümden, düşük frekanslar karışık → dikiş görünmez.
- Gözler yalnız ön görünümden; bazal fotoğraf burun altında yüksek önselle.
- **Görülmeyen bölgeler:** saçlı deride kişinin saç rengi, diğer yerlerde cilt rengi + push-pull doldurma; bu bölgeler "gözlenmedi" olarak işaretlenir.
- **Delighting** (ışığı dokudan ayırıp albedo çıkarma) — kendi modelimizle (§6).
- Atlas 2048² (gerekirse 4096²).

### 5.5 Görüntüleme ve araçlar (frontend)
- **Delta normal yöntemi:** deformasyondan sonra normaller tamamen yeniden hesaplanmaz. `n = normalize(n_orijinal + (n_hesaplanan − n_taban))`. Değer 0'dayken model bayt düzeyinde aynı kalır, değişmeyen yerlerde ışık oynamaz, dikiş görünmez.
- Her aracın bir **kontrol köşesi** (ağırlık 1) olur; kaydırıcı değeri o noktada gerçekten o kadar mm/derece değişim demektir. Testle doğrulanır.
- **Kişiye bağlı ölçüm noktaları:** sabit aday köşe listesinden, kişinin mesh'inde en çıkık/en derin olan nokta seçilir (örn. burun ucu, nasion).
- **Klinik ölçümler:** nazofrontal açı, nazolabial açı, uç çıkıklığı, burun uzunluğu.
- **Eğrilik düzeltme aracı:** köşe başına hazır "simetri ofseti" yüzde ile uygulanır.
- Çevrimdışı çalışabilmek için ortam haritası (HDR) uygulamayla birlikte barındırılır; dış kaynaktan indirilmez.

### 5.6 Ölçüm altyapısı
- **Referans set:** 30–50 rızalı gönüllü; yapılandırılmış ışıklı tarayıcı ile referans tarama + aynı kişinin telefon fotoğraf/videosu.
- **Metrikler:**
  - Yüz yüzeyi chamfer/nokta-yüzey mesafesi (mm), burun bölgesi ayrı
  - Burun ölçüleri hatası (uç çıkıklığı, kanat tabanı genişliği, sırt uzunluğu, nazofrontal/nazolabial açı)
  - Landmark yeniden izdüşüm hatası (px, 1024 px'e normalize)
  - Silüet hatası (görünüm başına, burun penceresinde ayrı)
  - Doku: LPIPS, kimlik benzerliği (ticari lisanslı ya da kendi modelimizle)
  - Araç doğruluğu: delta ≤0,05 mm / ≤0,2°, native–WASM farkı <0,01 mm
  - Sağlamlık: ters üçgen 0, kendine giriş 0
  - Süre ve bellek: aşama başına, `hızlı` ve `yüksek` modlarda, **her donanım seviyesinde** (§9.1)
- **Otomatik regresyon:** her model/pipeline değişikliği referans sete karşı ölçülür, rapor üretilir; gerileme varsa birleştirme engellenir.
- **Her ince ayar önce/sonra metriğiyle kaydedilir** (örn. silüet hatası önce/sonra); ince ayar hatayı artırırsa sonuç geri alınır.

---

## 6. Model eğitimi planı

### 6.1 Neden kendi modellerimizi eğitiyoruz?
Bu alandaki hazır ağırlıkların neredeyse tamamı ticari kullanıma kapalı veri setleriyle (300-W, WFLW, CelebA, FFHQ, FaceScape, NPHM...) eğitilmiş. Kod MIT olsa bile ağırlıkları ürüne koyamayız. Kendi modellerimiz hem lisans sorununu çözer hem de kaliteyi kendi kullanım senaryomuza (telefon fotoğrafı, klinik çekim, burun odağı) göre optimize etmemizi sağlar.

### 6.2 Eğitilecek modeller (öncelik sırasıyla)

| # | Model | Girdi → Çıktı | Kullanıldığı yer | Başlangıç |
|---|---|---|---|---|
| M1 | **Yoğun öncül ağı** | Yüz kırpması → piksel başına yüzey normali + şablon UV koordinatı + güven | Fit (§5.2), burun ince ayarı (§5.3) | **En kritik model.** Faz 2'de ilk sürüm |
| M2 | **Yüz ayrıştırma** | Görüntü → cilt, burun, dudak, göz, kaş, saç, kulak, gözlük, kıyafet, arka plan maskesi | Silüet kayıpları, doku maskesi, saç hacmi | Başta MediaPipe multiclass; Faz 3'te kendi modelimiz |
| M3 | **Yoğun landmark** | Yüz kırpması → yüzlerce anatomik tutarlı nokta + belirsizlik | Fit başlangıcı, poz, çekim rehberi | Başta MediaPipe; M1 ile birleştirilebilir |
| M4 | **Kimlik/şekil regresörü** | 1–5 görüntü → FLAME 2023 Open şekil parametreleri | Fit için iyi başlangıç, hız | Faz 3–4 |
| M5 | **Albedo / delighting** | Görüntü + geometri → ışıktan arındırılmış cilt rengi | Doku (§5.4) | Faz 4 |
| M6 | **Profil/bazal doğrulayıcı** | Görüntü → açı sınıfı ve kalite | Rehberli çekim, otomatik etiketleme | Küçük model, Faz 2–3 |

### 6.3 Veri: üç kaynak

**a) Sentetik veri (ana kaynak, lisansı tamamen bizim)**
- **Geometri:** FLAME 2023 Open'dan rastgele şekil + ifade + poz örnekleri; burun bölgesine ek çeşitlilik (burun tipleri için bölgesel deformasyonlar).
- **Doku:** FLAME doku uzayı NC olduğu için **kullanılmaz**. Bunun yerine:
  1. Rızalı gönüllülerden kendi albedo/doku kütüphanemiz (çok görüntülü çekimden UV dokusu),
  2. Prosedürel cilt dokuları (ton, gözenek, leke, sakal),
  3. Ticari lisanslı dijital insan varlıkları (lisansı ML eğitimine izin veriyorsa).
- **Saç, kaş, kirpik, gözlük, şapka:** ticari lisanslı ya da kendi modellediğimiz varlıklar.
- **Işık:** CC0 HDRI'lar + rastgele nokta/alan ışıkları; telefon flaşı benzetimi.
- **Kamera:** gerçek telefon kameralarına benzer odak uzaklıkları, lens bozulması, gürültü, JPEG sıkıştırması, bulanıklık, beyaz dengesi kayması.
- **Etiketler (otomatik ve kusursuz):** piksel başına normal, UV yazışması, derinlik, segmentasyon, landmark'lar, kamera, şekil parametreleri.
- **Render:** Blender Cycles (çevrimdışı, bulut GPU'da toplu) ya da kendi renderer'ımız. İlk sürüm için geçici plan hedefi 100–300 bin görüntü. Sonraki üretim hacmi model ölçümlerine göre belirlenecek.

**b) Rızalı gerçek veri (alan farkını kapatmak için)**
- Gönüllü çekim programı: telefon fotoğraf + video + mümkünse referans tarama.
- Taramalar FLAME 2023 Open topolojisine kaydedilir (NICP) → gerçek görüntüler için **gerçek normal/UV etiketleri** elde edilir.
- Az sayıda kişi (50–200) bile ince ayar (fine-tune) için çok değerlidir.
- Referans test seti bu veriden **kişi bazında ayrılır** ve eğitimde asla kullanılmaz.

**c) Pilot klinik verisi (ileride, yalnız ayrı açık rıza ve sözleşmeyle)**
- Varsayılan olarak müşteri verisi eğitimde **kullanılmaz**.

### 6.4 Eğitim yaklaşımı
- **Omurga:** ticari kullanıma açık, önceden eğitilmiş bir görsel omurga (örn. DINOv2 — lisansı doğrulanacak) + hafif yoğun tahmin başlığı (DPT benzeri). Omurga ağırlıklarının da lisans kaydına girmesi şart.
- **Aşamalar:** (1) yalnız sentetik veriyle ön eğitim → (2) kaydedilmiş gerçek taramalarla ince ayar → (3) etiketsiz gerçek görüntülerle öz-denetimli tutarlılık (çok görüntülü tutarlılık, fotometrik kayıp) — opsiyonel.
- **Alan farkı önlemleri:** güçlü veri artırma, gerçekçi render, gerçek veriyle ince ayar, gerçek referans sette sürekli ölçüm.
- **Hedef boyut:** sunucuda FP16 ile tek görüntü < 50 ms (orta sınıf GPU); çekim rehberi için ayrıca telefonda çalışabilecek küçük bir landmark/poz modeli.

### 6.5 Altyapı
| Konu | Öneri |
|---|---|
| Eğitim GPU'su | Bulut GPU kiralama (saatlik); ilk deneyler tek GPU, büyük koşular çoklu GPU. Kişisel veri işleniyorsa bölge ve sağlayıcı KVKK açısından seçilir |
| Deney takibi | Kendi sunucumuzda MLflow (yüz görüntüleri dış SaaS'a gönderilmez) |
| Veri sürümleme | DVC veya nesne depolamada sürümlü klasörler + manifest (her örneğin kaynağı ve rıza bağlantısı) |
| Sentetik üretim | Kuyruklu toplu render işleri; her veri seti sürümü yeniden üretilebilir (tohum + yapılandırma) |
| Model paketi | `model_adi/surum/`: `.onnx`, giriş/çıkış şeması, ön işleme parametreleri, metrik raporu, **model kartı** (eğitim verisi, lisanslar, bilinen sınırlar). Kliniğe giden paket imzalı ve lisans anahtarıyla şifrelidir (§9) |
| Export ve parite | PyTorch → ONNX; FP16/INT8 kuantizasyon; PyTorch ile ONNX çıktıları arasında otomatik parite testi; Rust `ort` ile entegrasyon testi |
| Değerlendirme | Her eğitim koşusu sonunda referans sette otomatik rapor (§5.6); "şampiyon/aday" karşılaştırması, aday ancak daha iyiyse ürüne girer |

### 6.6 Bütçe ve süre tahmini (kaba)
- **Sentetik hat kurulumu:** 4–6 hafta (1 kişi).
- **M1 ilk sürüm:** 4–6 hafta eğitim/deneme; GPU maliyeti düşük binler (USD) mertebesinde.
- **Gönüllü çekim + tarama:** tarayıcı satın alma ya da hizmet alımı + gönüllü teşviki; Faz 1'de başlamalı çünkü en yavaş ilerleyen iş bu.
- Tahminler deneylere göre güncellenecek; her faz sonunda gerçek harcama raporlanır.

### 6.7 Eğitim sırasında geçici çözüm
Kendi modellerimiz hazır olana kadar ürün, ticari kullanıma açık bileşenlerle (MediaPipe landmark + segmentasyon, Depth Anything V2 Small) ve seyrek landmark + silüet fit'iyle çalışır. Pipeline baştan **yoğun öncül girişine hazır** tasarlanır; M1 geldiğinde sadece model paketi değişir.

---

## 7. Veri stratejisi ve etik

- **Rızalı veri toplama programı:** açık rıza formu (amaç: ürün geliştirme ve model eğitimi), geri çekme hakkı (geri çekilen kişinin verisi sonraki eğitimlerden çıkarılır), saklama süresi, anonim kimlik.
- **Veri envanteri:** her örnek için rıza belgesi bağlantısı, kaynak, tarih, kullanım izni.
- **Çeşitlilik:** yaş, cinsiyet, ten rengi, etnik köken, gözlük/sakal gibi gruplarda dengeli toplama; metrikler gruplara göre ayrı raporlanır (yanlılık kontrolü).
- **Ayrım:** eğitim / doğrulama / referans test setleri kişi bazında ayrılır.
- **Müşteri verisi bize gelmez** (yerel model) ve eğitimde kullanılmaz; ileride ancak ayrı ve açık bir rıza/sözleşmeyle. Destek sırasında da hasta verisi istenmez.
- **Kod asistanları ve dış servisler:** gerçek yüz verisi hiçbir dış LLM'e, kodlama asistanına veya SaaS deney takip aracına gönderilmez.

[GOR-2 gönüllü pilotu](gonullu/README.md) altında yer alan aydınlatma ve açık rıza metinleri **v1 taslakları** olup genel yaygınlaştırma için resmî veri sorumlusu ve hukuk incelemesi beklemektedir; envanter ve tarama hizmeti kabul akışı hazırdır. İlk pilot turunda imzalı pilot rızalarıyla 5 gönüllüden 34 telefon fotoğrafı alındı (10–15 kişi hedefinin altında; video ve referans taramalar sonraki turda eklenecek).

---

## 8. Ürün özellikleri

### 8.1 MVP (pilot klinikler)
- Kurulum paketi ve lisans etkinleştirme; yerel kullanıcılar ve roller: hekim, asistan, klinik admin
- Hasta kaydı (minimum veri), seans geçmişi
- Çekim uygulaması (iOS/Android, yalnız klinik personeli): rehberli foto/video çekimi, galeriden yükleme, klinik Wi-Fi'ı üzerinden şifreli aktarma, otomatik açı etiketleme; masaüstünde klasörden içe aktarma
- 3D model üretimi (`hızlı` önizleme + `yüksek` kalite), iş durumu (canlı ilerleme, model hazırlık durumu)
- 6 temel burun aracı, sıfırla/geri al, kamera görünümleri (ön, oblik, profil, bazal)
- Fotoğraf–model karşılaştırma (perde)
- Dışa aktarma: GLB + değişiklik JSON'u
- Hastaya PDF rapor (önce/sonra görünümleri, klinik logosu)
- Yerel şifreli depolama; harici diske/NAS'a zamanlanmış şifreli yedek
- Yasal uyarılar, rıza akışı, tüm hasta verisini silme
- "Lisanslar / Atıflar" sayfası (FLAME 2023 Open atfı dahil)

### 8.2 Sonraki sürümler
- 6 ek burun aracı, klinik ölçümler (nazofrontal/nazolabial açı vb.), mm fark ısı haritası, 6 görünüm paftası
- Varyant kaydetme ve yan yana karşılaştırma
- Ameliyat sonrası gerçek fotoğrafla karşılaştırma
- Çoklu dil (TR, EN, ardından hedef pazarlar)
- Çekim uygulamasında derinlik sensörüyle (TrueDepth / ARCore) metrik ölçek
- Abonelik yönetimi, çevrimiçi ödeme, kullanım ölçümü
- Çok koltuklu klinik: bir makine işlem sunucusu, diğerleri LAN'dan bağlanır

---

## 9. Platform ve operasyon

| Konu | Hedef |
|---|---|
| Dağıtım | Masaüstü kurulum paketi: Windows 10/11 x64 (MSI) ve macOS Apple Silicon (DMG); kod imzalı. Uygulama ve model paketleri ayrı ayrı, imzalı otomatik güncellenir; beta ve kararlı kanal |
| Yerel depolama | SQLite (şifreli) + şifreli dosya deposu; anahtar işletim sisteminin anahtar deposunda (Windows DPAPI / macOS Keychain); imha = anahtar silme + dosya silme |
| Yedekleme | Kliniğin harici diskine/NAS'ına zamanlanmış şifreli yedek; geri yükleme testi; yedeğin klinik sorumluluğunda olduğu sözleşmede yazılı |
| Kimlik | Yerel kullanıcılar ve roller; parola + isteğe bağlı 2FA; oturum zaman aşımı |
| İşleme | Süreç içi kuyruk; açılışta model yükleme + ısınma; GPU semaforu; iş başına zaman aşımı ve kurtarma zinciri; GPU yoksa CPU yolu |
| Lisans | Çevrimiçi etkinleştirme, makineye bağlı lisans; çevrimdışı tolerans süresi (örn. 30 gün); kullanım sayacı imzalı olarak senkronize edilir |
| Model koruma | Model paketleri imzalı ve şifreli; anahtar lisansla gelir, çözme yalnız bellekte; EULA'da tersine mühendislik yasağı. Kesin koruma değildir (§13) |
| Bulut servisleri | Yalnız lisans ve güncelleme: küçük, durumsuz servisler; **hasta verisi hiç almaz** |
| Çekim cihazları | Yalnız eşleştirilmiş cihazlar; uygulama klinik bilgisayarına ulaşamazsa çalışmaz; çekilen dosyalar galeriye kaydedilmez, teslimden sonra silinir; eşleştirme masaüstünden iptal edilebilir; kliniğe ait cihaz önerilir |
| CI/CD | Her PR'da: `cargo test`, `clippy`, `fmt`, `cargo-deny`, frontend test/build, sözleşme testleri, ONNX parite testleri; Windows ve macOS kurulum paketi üretimi ve imzalama; main korumalı |
| Gözlemlenebilirlik | Yerelde log (hasta verisi ve token yok); çökme raporu ve anonim performans telemetrisi yalnız klinik onayıyla; bulut servislerinde OpenTelemetry |
| Destek | Uzaktan destek yalnız klinik onayıyla ve klinik personeli ekran başındayken; destek paketi (log + sistem bilgisi) hasta verisi içermez |
| Güvenlik | Arayüz API'si yalnız localhost'u dinler; telefon ve diğer koltuklar için ayrı LAN ucu: yalnız eşleştirilmiş cihazlar, sabitlenmiş anahtarlı TLS; yükleme boyut/piksel sınırları; güvenli dosya çözümleme; bağımlılık taraması; yıllık sızma testi |
| Maliyet | İşleme maliyeti kliniğin donanımında; bizim bulut maliyetimiz yalnız lisans ve güncelleme sunucusu |

### 9.1 Donanım seviyeleri (tahmini — SAM-12 ölçümüyle kesinleşir)

| Seviye | Örnek | Hızlı mod | Yüksek kalite | Not |
|---|---|---|---|---|
| Minimum | 16 GB RAM, dahili GPU ya da yalnız CPU | 1–3 dk | 5–10 dk | Çalışır ama konsültasyon sırasında yavaş |
| Önerilen | RTX 4060 8 GB, 32 GB RAM, 1 TB NVMe | 15–40 sn | 1–2 dk | Video rekonstrüksiyonu hariç her şey |
| Mac | Mac mini M4, 24 GB | 30–60 sn | 2–3 dk | wgpu Metal, `ort` CoreML |
| Tam (Faz 4) | RTX 4060 Ti 16 GB / 4070, 32–64 GB RAM | 15–30 sn | 1–2 dk | Video rekonstrüksiyonu için 12–16 GB GPU belleği |

Referans: başka bir takımın benzer hattı RTX 4050 (6 GB) üzerinde ~51 sn / ~171 sn sürüyordu (§15). Asgari donanım ve "önerilen donanımı biz mi temin ederiz" kararı ölçümden sonra verilir (§14).

---

## 10. Hukuk ve uyumluluk

- **Şirket ve fikri mülkiyet:** şirket kuruluşu; dört kurucu arasında pay, vesting ve **fikri mülkiyetin şirkete devri** yazılı olarak (kurucu sözleşmesi). Her kurucu için işveren sözleşmesi kontrolü (FSEK m.18 riski).
- **Clean room kanıtı:** yeni repoda ilk günden düzenli commit geçmişi; eski repodan ve başka takımların repolarından hiçbir şey taşınmaz.
- **Model lisansları:** FLAME 2023 Open atıf yükümlülüğü ve kullanım yasakları ürün koşullarına yansıtılır; tüm model kartları ve lisans kayıtları denetime hazır tutulur.
- **KVKK:** Hasta verisinde **veri sorumlusu kliniktir** ve veri kliniğin makinesinde kalır. Hasta verisi bize hiç gelmez; tek temas noktası klinik onaylı uzaktan destektir; bu yorumun ve gerekli sözleşmenin (veri işleyen sözleşmesi gerekip gerekmediği) avukatla doğrulanması gerekir. Kliniğe KVKK uyum kılavuzu (erişim, yedekleme, imha, aydınlatma metni örneği) verilir. Gönüllü eğitim verisinde **biz veri sorumlusuyuz:** VERBİS kaydı, aydınlatma metni, açık rıza (biyometrik veri), saklama/imha politikası, yurt dışı aktarım kontrolü (bulut GPU dahil) — veri toplama başlamadan tamamlanır.
- **GDPR (AB pazarı):** DPA, DPIA, veri yerelliği seçeneği.
- **Tıbbi cihaz:** konumlandırma "konsültasyon/görselleştirme"; tanı/tedavi kararı iddiası yok; gerekirse regülasyon danışmanı görüşü.
- **Sözleşmeler:** EULA (tersine mühendislik yasağı, FLAME 2023 Open'ın yasakladığı kullanımlar dahil), yedekleme sorumluluğunun klinikte olduğu, SLA, sorumluluk sınırı, "klinik sonuç garantisi yoktur" maddesi.
- **İleri aşama:** ISO 27001 (bulut servisleri ve geliştirme süreci); ABD için HIPAA.
- **Patent/FTO:** ürün büyümeden önce özgürce kullanım (FTO) taraması.

---

## 11. Ekip, iş bölümü ve görevler

### 11.1 Görev paylaşımı ilkeleri

Hedef: herkesin görevleri **kendi içinde zincirlensin**, kişiler arası bağımlılık en aza insin.

1. **Önce sözleşme, sonra kod.** Hafta 1'deki sözleşme atölyesinde (ORT-2) tüm arayüzler ve her biri için örnek fikstür dosyaları birlikte yazılır. Sonrasında herkes başkasının *kodunu* değil, *sözleşmeyi* bekler.
2. **Fikstürü tüketen üretir.** Bir başkasının çıktısına ihtiyaç duyan kişi, gerçek çıktı gelene kadar kendi sahte verisini üretir (örn. frontend kendi sentetik kafasını ve rig'ini üretir; geometri kendi sentetik normal/UV haritalarını üretir). Bağımlılık sadece "gerçeğe geçiş" anında oluşur.
3. **Kişiler arası bağımlılıklar erken görevlere bağlanır.** Başkasına girdi olan görevler o kişinin listesinde öne alınır, böylece bekleme olmaz.
4. **Her kişiler arası bağımlılık §11.4'teki tabloda yazılıdır.** Tabloda olmayan bir bağımlılık çıkarsa sprint toplantısında konuşulur.
5. **Entegrasyon takvime bağlıdır.** `main` her zaman uçtan uca çalışır (gerekirse sahte aşamalarla). Faz sonlarında büyük entegrasyon noktaları (§11.5) vardır.
6. **Silo olmaz.** Herkes kendi alanının sahibidir ama kod incelemeleri çapraz yapılır (§11.6). Böylece biri yokken diğeri devralabilir.

**Görev kodu:** `KİŞİ-numara` (örn. `SAD-4`). "Bağlı" sütununda yalnız kendi görevleri olanlar iç bağımlılıktır; **kalın** yazılanlar kişiler arası bağımlılıktır.

### 11.2 Roller

Atamalar ekip kararıyla yapıldı (sürüm 0.4).

| Kişi | Rol | Sahip olduğu crate/klasör |
|---|---|---|
| **Samet (SAM)** | Platform ve çalışma zamanı: yerel API, yerel şifreli depolama ve yedekleme, kuyruk, worker çatısı, ort sarmalayıcı, girdi işleme/doğrulama, video kare seçimi, kullanıcılar ve lisans, masaüstü paketleme ve güncelleme, telefon bağlantısı (eşleştirme, klinik Wi-Fi'ı üzerinden alım), bulut servisleri (lisans, güncelleme), donanım ölçümleri | `api`, `queue`, `worker`, `store`, `license`, `link`, `imaging` (ingest kısmı), `perceive` (çalışma zamanı), `desktop`, `deploy`, CI |
| **Serhat (SER)** | Geometri: şekil modeli, topoloji/UV/bölgeler, wgpu render, fit, ölçek, ince ayarlar, rig, GLB, tarama kaydı (NICP), video rekonstrüksiyonu | `facemodel`, `render`, `fit`, `refine`, `mesh`, `glb` |
| **Görkem (GOR)** | ML, veri ve değerlendirme: ML altyapısı, sentetik veri hattı, M1–M6, ONNX export, gönüllü veri programı, referans set ve metrikler | `ml/`, referans set, model paketleri |
| **Sadık (SAD)** | Ürün, frontend ve doku: arayüz, viewer, burun araçları (native + WASM), çekim uygulaması (iOS/Android), karşılaştırma, rapor, hekim akışı, doku atlası | `web/`, `mobile/`, `nose`, `imaging` (atlas kısmı) |

### 11.3 Görev listeleri

> **Durum sütunu:** görevi biten kişi kendi satırındaki ⬜ işaretini ✅ yapar (kabul ölçütü karşılandığında). Kısmen biten işler ⬜ kalır; ayrıntı kişinin `docs/ilerleme/` dosyasına yazılır.

#### Ortak görevler (Hafta 0–2, herkes)

| Durum | Kod | Görev | Çıktı / kabul | Hafta | Sorumlu |
|---|---|---|---|---|---|
| ⬜ | ORT-1 | Kurucu sözleşmesi, fikri mülkiyet devri, işveren sözleşmesi kontrolü | İmzalı belgeler | 0–2 | Hepsi |
| ⬜ | ORT-2 | **Sözleşme atölyesi:** `contracts` v0 — iş/aşama arayüzü (Stage), `geometry`, rig/bölge dosyası, değişiklik JSON'u, model paketi manifesti, eksen/birim kuralı; **her sözleşme için örnek fikstür** | `docs/contracts/` + fikstürler, ADR | 1 | Hepsi |
| ✅ | ORT-3 | Lisans kaydı şablonu; FLAME 2023 Open indirme ve doğrulama (§4.3) | Lisans kaydı, şekil modeli ADR'si | 1–2 | Serhat |
| ⬜ | ORT-4 | Ölçüm protokolü (metrikler, eşikler, referans set planı) | ADR | 2 | Görkem |
| ⬜ | ORT-5 | Clean room kurallarının okunup onaylanması (§16) | Herkesin onayı | 0 | Hepsi |
| ⬜ | ORT-6 | **Çekim testi:** klinik koşullarında iPhone ve Android ile foto ve video (VisionCamera prototipi); çözünürlük, netlik, video kalitesi; önerilen cihaz listesi ve klinik ağ gereksinimleri (§5.1.1) | Ölçüm raporu + çekim ADR'si | 2–3 | Sadık |

#### Samet — Platform ve çalışma zamanı

| Durum | Kod | Görev | Çıktı / kabul | Hafta | Bağlı |
|---|---|---|---|---|---|
| ✅ | SAM-1 | Monorepo iskeleti + CI (fmt, clippy, test, `cargo-deny`, web build) | PR'da CI yeşil | 1 | — |
| ⬜ | SAM-2 | `contracts` crate + TS tip üretimi | Tipler web'de kullanılabilir | 2 | ORT-2 |
| ✅ | SAM-3 | Yerel API iskeleti: health, iş oluştur/durum/canlı ilerleme; **sahte pipeline fikstür GLB döndürür**; OpenAPI | Uçtan uca sahte iş | 3 | SAM-2 |
| ✅ | SAM-4 | `store`: SQLite (şifreli) + migration, iş kalıcılığı; anahtar OS anahtar deposunda | Yeniden başlatmada iş kaybolmaz | 4 | SAM-3 |
| ✅ | SAM-5 | `store`: şifreli dosya deposu, imha, şifreli yedekleme / geri yükleme | Yedekten geri yükleme testi | 5 | SAM-4 |
| ✅ | SAM-6 | Süreç içi kuyruk + worker; Stage çatısı: zaman aşımı, iptal, yeniden deneme, yedek zinciri, GPU semaforu | Sahte aşamalarla zincir testleri | 5–6 | SAM-4 |
| ✅ | SAM-7 | `ort` sarmalayıcı + model paketi yükleyici (manifest, sürüm, imza, ısınma; CUDA / DirectML / CoreML / CPU) | Örnek ONNX Windows x64, macOS ARM64 ve Linux x64 CI'da çalıştı | 6–7 | SAM-6 |
| ✅ | SAM-8 | Ingest: JPG/PNG decode (çekim uygulaması HEIC'i telefonda JPEG'e çevirir; masaüstü içe aktarmada HEIC lisansı ayrıca incelenir), EXIF yönü, boyut/piksel sınırları, güvenli çözümleme | Bozuk/dev dosya testleri | 6 | SAM-3 |
| ⬜ | SAM-9 | `desktop`: Tauri kabuğu, Windows/macOS kurulum paketleri, kod imzalama | Windows x64 MSI ve macOS ARM64 DMG kurulum ve açılış sınamaları CI'da geçti. Üretim imzası ve macOS noter onayı bekliyor | 7 | SAM-6 |
| ✅ | SAM-10 | Yüz bulma + MediaPipe landmark'ı ONNX'e çevirip `ort` ile çalıştırma | Python referansıyla parite CI'da doğrulandı | 7–8 | SAM-7 |
| ✅ | SAM-11 | Girdi doğrulama: bulanıklık, parlaklık, yüz boyutu, otomatik açı etiketleme, slot düzeltme, Türkçe uyarılar | Doğrulama testleri | 8–9 | SAM-10, SAM-8 |
| ⬜ | SAM-12 | **Donanım ölçüm matrisi:** dahili GPU'lu laptop, RTX 4060, Mac mini M4, yalnız CPU; aşama başına süre ve bellek. E2'de tekrarlanır | §9.1'i kesinleştiren ADR | 7 ve 12 | E1 |
| ✅ | SAM-13 | `link`: telefon bağlantısı — bir kerelik QR eşleştirme, sabitlenmiş anahtarlı TLS, mDNS keşfi, klinik Wi-Fi'ı üzerinden devam ettirilebilir foto/video yükleme ucu, eşleştirme iptali; USB yedek yolu; protokol ADR'si | Eşleşmemiş cihaz reddedilir (test); yarıda kalan yükleme devam eder | 9–11 | SAM-3 |
| ✅ | SAM-14 | Video kare seçimi: işletim sisteminin çözücüsüyle video çözme, açı boşluğu doldurma, yön meta verisi | Örnek videolarda doğru kareler | 13–14 | SAM-11 |
| ✅ | SAM-15 | `license` + kullanıcılar: yerel kullanıcılar, roller, 2FA; lisans etkinleştirme, çevrimdışı tolerans; lisans sunucusu | Rol ve lisans testleri | 13–15 | SAM-4 |
| ✅ | SAM-16 | Hasta/seans API, denetim kaydı, kliniğin KVKK işlemleri (veri silme/dışa verme) | API, OpenAPI ve sentetik kabul testleri | 15–16 | SAM-15 |
| ✅ | SAM-17 | İmzalı otomatik güncelleme (uygulama + model paketleri), beta/kararlı kanal, güncelleme sunucusu; yerel log + onaylı çökme raporu | Güncelleme ve geri alma testi | 17–19 | SAM-9 |
| ✅ | SAM-18 | Model paketi koruması: şifreli paket, lisansa bağlı anahtar, yalnız bellekte çözme (yalnız kendi modellerimiz; FLAME 2023 Open verisi şifrelenmez, §4.3) | Paket diskte düz okunamaz | 19–20 | SAM-15, SAM-7 |
| ✅ | SAM-19 | Çok koltuklu klinik: bir makine işlem sunucusu, diğerleri LAN'dan TLS + eşleştirmeyle bağlanır | İki makineli kabul testi (otomatik test geçti; gerçek iki bilgisayarla elle kabul bekliyor) | 21–26 | SAM-15 |
| ⬜ | SAM-20 | Abonelik yönetimi, ödeme, kullanım sayacı senkronu | Abonelik/kullanım akışı | 27–30 | SAM-15 |
| ⬜ | SAM-21 | Sızma testi hazırlığı (masaüstü, çekim uygulaması, bulut servisleri), klinik KVKK uyum kılavuzu | Kılavuz, test raporu | 31–34 | SAM-17 |

#### Serhat — Geometri

| Durum | Kod | Görev | Çıktı / kabul | Hafta | Bağlı |
|---|---|---|---|---|---|
| ✅ | SER-1 | FLAME 2023 Open yükleyici (Rust `facemodel`): şekil/ifade/poz, LBS | Python referansıyla parite | 2–3 | ORT-3 |
| ✅ | SER-2 | Topoloji: UV (pakette yoksa kendimiz), bölge maskeleri (burun, dudak, göz, saçlı deri), eksen kuralı, dikiş bölme + köşe eşlemesi → **sözleşme dosyası olarak yayımlanır** | `docs/contracts/topology/` | 3–4 | SER-1 |
| ✅ | SER-3 | Sentetik fit fikstürleri: bilinen parametrelerden landmark/silüet hedefleri | Test fikstürleri | 4 | SER-1 |
| ✅ | SER-4 | `render` crate (wgpu): görünürlük, derinlik, silüet, normal ve UV haritaları; CPU yedek | Görsel + sayısal testler | 4–6 | SER-2 |
| ✅ | SER-5 | `glb` crate: yazma/okuma, gömülü doku, round-trip testi | Round-trip < 0,01 mm | 5 | SER-2 |
| ✅ | SER-6 | fit v1: tek görüntü landmark fit'i (LM, analitik Jacobian, PnP başlangıcı) | Sentetikte hedef hata | 5–6 | SER-3 |
| ✅ | SER-7 | Ölçek: iris/IPD önseli, `estimated` bayrağı | Testler | 7 | SER-6 |
| ✅ | SER-8 | fit v2: çok görüntülü ortak kimlik + silüet + düzenleyiciler + kalite ön ayarları | Sentetikte çok görüntü testi | 7–9 | SER-6, SER-4 |
| ✅ | SER-9 | Rig/bölge dosyası: araç başına kontrol köşesi, ağırlık, pivot, kişiye bağlı ölçüm noktaları | Sözleşmeye uygun rig | 8–9 | SER-2 |
| ✅ | SER-10 | fit v3: yoğun öncül kaybı (normal + UV). **SER-4'ün ürettiği kusursuz sentetik haritalarla geliştirilir**, M1'i beklemez | Sentetikte hata düşüşü | 10–12 | SER-8 |
| ✅ | SER-11 | Burun ince ayarı: silüet + normal + Laplacian, ofset sınırı | Önce/sonra metrikleri | 11–13 | SER-10 |
| ✅ | SER-12 | Saç hacmi | Silüet hatası düşer, yüz değişmez | 13–14 | SER-8 |
| ✅ | SER-13 | Tarama kayıt hattı (NICP): referans taramaları şablona oturtma | Kayıt hatası raporu | 14–17 | SER-2 |
| ✅ | SER-14 | Bazal fotoğraf hizalama (landmark kaldırma + PnP-RANSAC) | Güvenli hizalama veya gerekçeli atlama | 15–16 | SER-8, SER-4 |
| ⬜ | SER-15 | Videodan rekonstrüksiyon (Gaussian splat/MVS) + NICP ile şablona kayıt | Referans sette iyileşme | 21–28 | SER-13 |
| ✅ | SER-16 | Burun bölgesi yerel yoğunlaştırma + rig güncellemesi | Araç testleri geçer | 27–30 | SER-9 |
| ⬜ | SER-17 | Derinlik tabanlı detay (opsiyonel) | Referans sette iyileşme | 30–34 | SER-10 |

#### Görkem — ML, veri ve değerlendirme

| Durum | Kod | Görev | Çıktı / kabul | Hafta | Bağlı |
|---|---|---|---|---|---|
| ✅ | GOR-1 | Metrik kütüphanesi: chamfer, burun ölçüleri, silüet, landmark px (sentetik mesh'lerle test) | `ml/eval` | 2–4 | ORT-4 |
| ⬜ | GOR-2 | Gönüllü veri programı: rıza formu, envanter, tarama cihazı/hizmeti, ilk 10–15 kişi | Rızalı ilk veri (5 kişi; 10–15 hedefinin altında, video/tarama sonraki tura) | 2–8 | — |
| ✅ | GOR-3 | ML altyapısı: lokal MLflow, veri sürümleme, lokal GPU eğitimi | Çalışan lokal altyapı | 3–4 | — |
| ✅ | GOR-4 | Python FLAME 2023 Open yükleyici + sentetik hat v1 (şekil/ifade/poz, prosedürel doku, HDRI, telefon kamerası, render, otomatik etiketler) | İlk sentetik veri seti | 4–8 | **SER-2** |
| ✅ | GOR-5 | Sentetik hat v2: saç/gözlük/aksesuar, ışık çeşitliliği, artırma ve kademeli ölçeklendirme | Sürümlü veri seti (100.000 kare: 80.000 eğitim / 20.000 doğrulama, doğrulandı). M1 100k ölçümü: normal 9,30°, UV 8,77 px. Hacim artışının getirisi azaldı; daha büyük hacim gerekirse yeni görev açılır. | 9–12 | GOR-4 |
| ✅ | GOR-6 | M1 v1 (yoğun öncül), sentetik veriyle: eğitim + ONNX export + parite testi + model kartı | Model paketi (0.1.0-flame; normal 14,11°, UV 18,99 px; Rust entegrasyonu SAM-7'de) | 9–14 | GOR-4, GOR-3, **SAM-7** (yalnız Rust entegrasyon testi) |
| ✅ | GOR-7 | M6: açı/kalite doğrulayıcı (küçük model) | Model paketi (0.2.0-flame; poz 0,605, kalite 0,515) | 10–12 | GOR-5 |
| ✅ | GOR-8 | Referans set değerlendirme hattı: pipeline CLI çıktısından rapor, gece koşusu | Otomatik rapor | 12–14 | GOR-1, GOR-2, **E2** |
| ⬜ | GOR-9 | M2: yüz ayrıştırma (sentetik + etiketli gerçek veri) | Model paketi | 15–20 | GOR-5 |
| ⬜ | GOR-10 | M1 v2: kaydedilmiş gerçek taramalarla ince ayar | Gerçek sette iyileşme | 18–22 | GOR-6, **SER-13** |
| ⬜ | GOR-11 | Gönüllü programını 30–50 kişiye genişletme; grup bazlı yanlılık raporu | Genişletilmiş set + rapor | 17–30 | GOR-2 |
| ⬜ | GOR-12 | M3: yoğun landmark (M1 ile ortak başlık olabilir) | Model paketi | 23–28 | GOR-6 |
| ⬜ | GOR-13 | M4: şekil regresörü | Model paketi | 26–32 | GOR-6 |
| ⬜ | GOR-14 | M5: albedo/delighting | Model paketi | 28–34 | GOR-5, GOR-10 |

#### Sadık — Ürün, frontend ve doku

| Durum | Kod | Görev | Çıktı / kabul | Hafta | Bağlı |
|---|---|---|---|---|---|
| ✅ | SAD-1 | Arayüz iskeleti: React + TS + Three.js (Tauri içinde), yönlendirme, tasarım sistemi, i18n altyapısı | Boş uygulama + CI | 2 | — |
| ✅ | SAD-2 | Sahte API (sözleşme tipleriyle) + **kendi ürettiği** sentetik kafa ve rig fikstürü | Backend'siz geliştirme | 3 | ORT-2 |
| ✅ | SAD-3 | Viewer: GLB yükleme, orbit, 6 kamera görünümü, köşe sırası koruma testi | Testler | 3–4 | SAD-2 |
| ✅ | SAD-4 | `nose` crate: 6 temel araç (öteleme/döndürme/genişletme), kontrol köşesi garantisi, native + WASM, parite testi | Delta ≤0,05 mm, parite <0,01 mm | 3–6 | SAD-2 |
| ✅ | SAD-5 | Araç arayüzü: kaydırıcılar, birimler, geri al/sıfırla, araç → kamera, delta normal | Değer 0'da model bayt düzeyinde aynı | 6–8 | SAD-3, SAD-4 |
| ⬜ | SAD-6 | Yükleme + iş ilerleme ekranı (SSE), hata mesajları; sahte API'den gerçek API'ye geçiş | Gerçek backend'le çalışır | 5–6 | SAD-2, **SAM-3** |
| ⬜ | SAD-7 | Çekim uygulaması v1 (React Native + VisionCamera): eşleştirme, klinik kullanıcı girişi, seans seçimi, rehberli foto çekimi (canlı landmark, otomatik çekim, kalite kontrolleri), video çekimi, galeriden yükleme, telefonda iz bırakmama; masaüstünde cihaz ekleme ve canlı ilerleme ekranı | iPhone ve Android'de tam çözünürlük | 7–11 | SAD-6, ORT-6, **SAM-13** (gerçek aktarma) |
| ⬜ | SAD-8 | Karşılaştırma: perde, yan yana, senkron kamera | Testler | 9–10 | SAD-5 |
| ⬜ | SAD-9 | Doku atlası (Rust): UV izdüşümü, maskeli ağırlıklar, kazanç eşleme, çok bantlı harmanlama, görülmeyen bölge doldurma | Dikişsiz atlas | 9–13 | **SER-4** |
| ⬜ | SAD-10 | Dışa aktarma: GLB + değişiklik JSON'u, native `nose` ile düzenlenmiş GLB | Round-trip testi | 11–12 | SAD-4 |
| ⬜ | SAD-11 | Gerçek rig entegrasyonu + gerçek mesh'lerde araç kabul testleri | Delta ≤0,05 mm gerçek mesh'te | 12–13 | SAD-5, **SER-9** |
| ⬜ | SAD-12 | Hekim akışı: giriş, hasta listesi, seanslar, yedekleme ayarları | Uçtan uca akış | 15–18 | **SAM-15, SAM-16** |
| ⬜ | SAD-13 | PDF rapor + 6 görünüm paftası | Örnek rapor | 17–19 | SAD-8 |
| ⬜ | SAD-14 | Ek 6 araç, klinik ölçümler (nazofrontal/nazolabial açı vb.), fark ısı haritası | Testler | 21–26 | SAD-11 |
| ⬜ | SAD-15 | Varyantlar ve yan yana karşılaştırma | Testler | 27–30 | SAD-12 |
| ⬜ | SAD-16 | Çekim uygulamasının dağıtımı: pilot için TestFlight / Play iç test, ardından mağaza ya da kurumsal dağıtım; cihaz yönetimi (MDM) önerileri | Pilot kliniklerde kurulu | 18–20 | SAD-7 |
| ⬜ | SAD-17 | Derinlik sensörüyle metrik ölçek (TrueDepth / ARCore) | Ölçek hatası raporu | 30–34 | SAD-16, **SER-7** |

### 11.4 Kişiler arası bağımlılıklar (tamamı)

Toplam **11 bağımlılık** var. Hepsi ya erken biten bir göreve bağlı ya da yalnızca "gerçek veriye geçiş" anını etkiliyor; bekleme sırasında iş sahte veriyle sürüyor.

| # | Bekleyen | Beklenen | Ne zaman hazır | Beklerken ne yapılır |
|---|---|---|---|---|
| X1 | GOR-4 (sentetik hat) | SER-2 (UV/bölge sözleşmesi) | Hafta 4 | Görkem ilk haftalarda GOR-1, GOR-2, GOR-3 ile meşgul; çakışma yok |
| X2 | SAD-9 (doku atlası) | SER-4 (render/görünürlük) | Hafta 6 | Sadık Hafta 9'da başlıyor, 3 hafta pay var |
| X3 | SAD-11 (gerçek rig) | SER-9 (rig dosyası) | Hafta 9 | Araçlar Sadık'ın kendi sentetik rig'iyle geliştirilir |
| X4 | SAD-6 gerçek API | SAM-3 (API iskeleti) | Hafta 3 | Sahte API (SAD-2) |
| X5 | SAD-12 (hekim akışı) | SAM-15, SAM-16 (kullanıcılar, hasta API) | Hafta 16 | Arayüz sahte API ile hazırlanır, en son bağlanır |
| X6 | SER-10'un gerçek veride çalışması | GOR-6 (M1 ONNX) | Hafta 14 | Serhat kusursuz sentetik haritalarla geliştirir; M1 gelince sadece model dosyası takılır |
| X7 | GOR-10 (M1 gerçek ince ayar) | SER-13 (NICP tarama kaydı) | Hafta 17 | Görkem GOR-9 (M2) ile meşgul |
| X8 | GOR-6'nın Rust entegrasyon testi | SAM-7 (`ort` sarmalayıcı) | Hafta 7 | Python'da `onnxruntime` ile parite testi |
| X9 | GOR-8'in gerçek pipeline değerlendirmesi | E2 entegrasyonu | Hafta 12 | Metrikler sentetik mesh'lerle test edilir |
| X10 | SAD-7 gerçek aktarma | SAM-13 (`link`) | Hafta 11 | Uygulama sahte yükleme ucuyla geliştirilir |
| X11 | SAD-17 (derinlikle ölçek) | SER-7 (ölçek önseli, `estimated` bayrağı) | Hafta 7 | Bekleme yok, çok önce hazır |

Ortak bağımlılık: herkes ORT-2 sözleşmelerine bağlı. Bu yüzden Hafta 1'deki atölye tüm planın en kritik iki günüdür.

### 11.5 Entegrasyon noktaları

Aşamaları worker'a kaydetmek Samet'in işidir. Her aşama sahibi, kendi aşamasını sözleşmedeki Stage arayüzüne uygun olarak teslim eder.

| Nokta | Hafta | İçerik | Gerekli görevler |
|---|---|---|---|
| **E1 — Yürüyen iskelet** | 6 | Fotoğraf yükle → ingest → fit v1 → basit doku → GLB → arayüzde görüntüle + 6 araç | SAM-6, SAM-8, SER-5, SER-6, SAD-5, SAD-6 |
| **E2 — Ölçülebilir kalite** | 12 | Kurulum paketi, çekim uygulamasıyla telefondan çekim, çok görüntülü fit, doğrulama, doku atlası, rig, karşılaştırma; referans set ve donanım raporu | SAM-9, SAM-11, SAM-12, SAM-13, SER-8, SER-9, SAD-7, SAD-8, SAD-9, SAD-11, GOR-8 |
| **E3 — Pilot** | 20 | Kullanıcılar ve lisans, hasta akışı, PDF, ince ayarlar, M1, imzalı güncelleme, model koruması, çekim uygulamasının pilot dağıtımı | SAM-16, SAM-17, SAM-18, SER-11, SER-12, SAD-12, SAD-13, SAD-16, GOR-6 |
| **E4 — Lansman** | 36 | Abonelik/ödeme, çok koltuk, video rekonstrüksiyonu, M1 v2–M5, sızma testi | SAM-19, SAM-20, SAM-21, SER-15, SAD-15, SAD-17, GOR-10…14 |

### 11.6 Çapraz inceleme ve yedekleme

| Kişi | PR'larını kim inceler | Gerekçe |
|---|---|---|
| Samet | Sadık | API ↔ frontend sözleşmesi aynı gözden geçer |
| Sadık | Samet | Aynı sebep; doku kodunda Serhat da eklenir |
| Serhat | Görkem | Geometri ↔ ML (normal/UV, sentetik veri, NICP) iç içe |
| Görkem | Serhat | Aynı sebep |

Sözleşme, lisans ve model paketi değişiklikleri iki onay ister. Kritik alanlarda (fit, `nose`, kimlik) inceleyen kişi o alanı devralabilecek kadar bilgi sahibi olur.

### 11.7 İş yükü notu

En ağır yük **Görkem**'de (ML + veri + değerlendirme). Önlemler:
- Gönüllü çekim organizasyonunda (GOR-2, GOR-11) herkes destek verir.
- Samet, ONNX dönüşüm ve kuantizasyon tarafında yardım eder (`ort` deneyimi onda).
- M3, M4 ve M5 gerekirse Faz 4'ten sonraya kayabilir. Ürün bunlar olmadan da çalışır.

### 11.8 Çalışma düzeni

- 2 haftalık sprintler; sprint sonunda demo + metrik raporu
- Her mimari karar için kısa ADR (`docs/adr/NNNN-baslik.md`)
- PR'da en az bir onay; sözleşme, lisans ve model paketi değişikliğinde iki onay
- Haftalık 30 dk kalite toplantısı: referans set metrikleri
- Sprint başında §11.4 tablosu gözden geçirilir; gecikme riski olan kişiler arası bağımlılık varsa önce o çözülür

---

## 12. Yol haritası

### Faz 0 — Kuruluş (Hafta 0–2)
- [ ] Kurucu sözleşmesi, fikri mülkiyet devri, işveren sözleşmesi kontrolleri
- [ ] Yeni repo, monorepo iskeleti, CI (test + lint + `cargo-deny`)
- [ ] `docs/LISANS_KAYDI.md` şablonu, ilk bileşenlerin kontrolü
- [ ] **FLAME 2023 Open doğrulaması** (§4.3): paket içeriği, topoloji, lisans metni arşivi, gerekirse MPI teyidi → şekil modeli ADR'si
- [ ] Ölçüm protokolü: metrikler, eşikler, referans set planı → ADR
- [ ] Gönüllü veri toplama rıza formu taslağı (avukat kontrolü)
- [ ] Tarama cihazı kararı (satın alma / hizmet)
- [ ] Çekim testi (iPhone / Android, foto + video) → çekim ADR'si, önerilen cihaz listesi (ORT-6)

**Çıkış kriteri:** Açık kararların hepsi kapalı, CI yeşil, lisans kaydı başladı, şekil modeli kesinleşti.

### Faz 1 — Uçtan uca iskelet (Hafta 3–6)
- [ ] Tek fotoğraf → yüz bulma + landmark (ort) → Rust fit → basit doku → GLB → arayüzde görüntüleme
- [ ] wgpu görünürlük/rasterizer ilk sürüm
- [ ] Burun araçları çekirdeği (native + WASM, parite testi, delta normal)
- [ ] Yerel şifreli depolama (SQLite + dosya) ile iş akışı
- [ ] **ML:** sentetik veri hattının ilk sürümü (FLAME 2023 Open + basit doku + HDRI), MLflow kurulumu
- [ ] **Veri:** gönüllü çekim programı başlar (ilk 10–15 kişi)

**Çıkış kriteri:** Hat baştan sona çalışıyor (kalite önemli değil); geliştirici makinesinde tek komutla çalışıyor; sentetik veri üretilebiliyor.

### Faz 2 — Ölçülebilir kalite (Hafta 7–12)
- [ ] Çekim uygulaması: rehberli foto/video çekimi (poz/ışık/bulanıklık), galeriden yükleme, klinik Wi-Fi'ı üzerinden şifreli aktarma; standart set (ön, oblik, profil, bazal)
- [ ] Girdi doğrulama ve otomatik açı etiketleme
- [ ] Windows/macOS kurulum paketi; donanım ölçümü → donanım seviyeleri kararı
- [ ] Çok görüntülü ortak kimlik fit'i, silüet kısıtları, kalite ön ayarları
- [ ] Doku: kazanç eşleme, çok bantlı harmanlama, maskeli ağırlıklar, 2048²
- [ ] Burun ince ayarı (silüet + normal), saç hacmi
- [ ] İlk referans set (≥15 kişi) ve otomatik metrik raporu
- [ ] 6 temel araç + kamera görünümleri + karşılaştırma
- [ ] **ML:** M1 (yoğun öncül) ilk sürüm sentetik veriyle; ONNX export ve Rust entegrasyonu; M6 (açı doğrulayıcı)

**Çıkış kriteri:** Referans sette ilk mm hata raporu; M1'li ve M1'siz fit karşılaştırması yapılmış; burun ölçü hatası için hedef belirlenmiş.

### Faz 3 — Pilot ürün (Hafta 13–20)
- [ ] Yerel kullanıcılar/roller, lisans etkinleştirme, hasta kaydı, denetim kaydı
- [ ] PDF rapor, dışa aktarma
- [ ] Çekim uygulamasının pilot kliniklere dağıtımı (TestFlight / Play iç test)
- [ ] Bazal fotoğraf hizalama (PnP), video ile açı boşluğu doldurma
- [ ] İmzalı otomatik güncelleme, şifreli yedekleme, model paketi koruması
- [ ] KVKK süreçleri, sözleşmeler, yasal uyarılar, atıf sayfası
- [ ] **ML:** tarama kayıt hattı (NICP); M1'in gerçek veriyle ince ayarı; M2 (yüz ayrıştırma) ilk sürüm
- [ ] 2–3 pilot klinik

**Çıkış kriteri:** Pilot klinikler gerçek konsültasyonda kullanıyor; geri bildirim döngüsü çalışıyor.

### Faz 4 — Kalite sıçraması ve ticari lansman (Hafta 21–36)
- [ ] Videodan çok görüntülü rekonstrüksiyon + NICP; derinlik tabanlı detay
- [ ] **ML:** M3 (yoğun landmark), M4 (şekil regresörü), M5 (delighting)
- [ ] Burun bölgesi yoğun topoloji
- [ ] Çekim uygulamasında derinlik sensörüyle metrik ölçek
- [ ] Referans seti 30–50 kişiye genişletme, grup bazlı yanlılık raporu
- [ ] Abonelik/ödeme, kullanım ölçümü, çok koltuklu klinik, çoklu dil
- [ ] Sızma testi, klinik KVKK uyum kılavuzu

**Çıkış kriteri:** Ücretli müşteriler, ölçülmüş ve yayımlanabilir kalite metrikleri.

---

## 13. Riskler

| Risk | Etki | Önlem |
|---|---|---|
| FLAME 2023 Open paketi beklenenden eksik çıkar (UV, maskeler yok) veya lisans yorumu değişir | Yüksek | Faz 0'da doğrula; eksikleri kendimiz üret; ICT-FaceKit yedek planı; MPI'den yazılı teyit |
| Sentetik → gerçek alan farkı, M1 gerçek fotoğrafta zayıf kalır | Yüksek | Gerçekçi render, güçlü artırma, kaydedilmiş gerçek taramalarla ince ayar, sürekli referans set ölçümü |
| Veri toplama yavaş/zor | Yüksek | Faz 1'de başla, teşvik ver, pilot kliniklerle rızalı veri anlaşması |
| Bir bileşenin lisansı sonradan sorunlu çıkar | Yüksek | Lisans kaydı, CI denetimi, her bileşen için yedek aday |
| Eğitim maliyeti/süresi kontrolden çıkar | Orta | Faz bazlı bütçe, küçük deneylerle başla, şampiyon/aday kuralı |
| Rust'ta ML/geometri geliştirme hızı | Orta | Prototip Python'da (`ml/`), üretim Rust'ta; ONNX köprüsü |
| wgpu sürücü/platform farklılıkları | Orta | CPU yedek yolu, platform matrisi testleri |
| KVKK/regülasyon | Yüksek | Tasarımda gizlilik, avukat kontrolü, doğru konumlandırma |
| Ekip içi anlaşmazlık / kurucu ayrılığı | Yüksek | Kurucu sözleşmesi, vesting, fikri mülkiyet şirkette |
| Model ağırlıkları klinik makinesinden kopyalanır | Yüksek | İmzalı ve şifreli paket, lisansa bağlı anahtar, EULA; kalıcı avantaj kendi verimiz ve sürekli model güncellemesi |
| Klinik donanımları çok çeşitli; yavaş makinede kötü deneyim | Orta | Donanım ölçüm matrisi, asgari donanım şartı, önerilen donanım listesi, CPU yedek yolu |
| Klinikte veri kaybı (disk arızası, fidye yazılımı) | Yüksek | Zamanlanmış şifreli yedek, geri yükleme testi, sözleşmede yedek sorumluluğu |
| Klinik Wi-Fi'ı cihazları birbirinden yalıtıyor (misafir ağı, AP izolasyonu) | Orta | USB kablo yedek yolu, kurulum kılavuzunda ağ gereksinimi, klasörden içe aktarma |
| Personelin kişisel telefonunda hasta verisi kalır | Orta | Galeriye kaydetmeme, teslimden sonra silme, kliniğe ait cihaz önerisi, eşleştirme iptali |
| Mağaza incelemesi pilotu geciktirir | Düşük | Pilotta TestFlight / Play iç test; mağaza başvurusu Hafta 18'den önce |
| Kurulum ve destek yükü (sürücü, güncelleme, farklı sistemler) | Orta | Tek kurulum paketi, otomatik güncelleme, destek paketi, sınırlı desteklenen platform listesi |
| Kapsam şişmesi | Orta | Faz çıkış kriterleri, MVP listesine sadakat |

---

## 14. Açık kararlar (Faz 0'da kapanacak)

1. Şekil modeli: **FLAME 2023 Open** (doğrulama olumluysa) / ICT-FaceKit yedek
2. MVP'de desteklenen platformlar: Windows + macOS mu, yalnız Windows mu?
3. Çekim cihazı: personelin kişisel telefonu serbest mi, yalnız kliniğe ait cihaz mı? (öneri: kliniğe ait cihaz; önerilen cihaz listesi ORT-6 ile)
4. Asgari donanım; önerilen donanımı kliniğe biz mi temin ederiz (satış/kiralama)? (SAM-12 sonucuna göre — Faz 2'de kapanır)
5. Eğitim GPU'su ve bulut servisleri (lisans, güncelleme) için sağlayıcı ve bölge
6. İlk hedef pazar: yalnız Türkiye mi, AB de mi?
7. Referans tarama cihazı: satın alma mı, hizmet alımı mı?
8. Sentetik render: Blender mi, kendi renderer'ımız mı?
9. M1 omurgası: hangi ticari lisanslı önceden eğitilmiş model?
10. Fiyatlandırma modeli: makine/klinik başı abonelik mi, vaka başı mı, hibrit mi?
11. Marka/ürün adı ve alan adı

---

## 15. Ek: Nose Studio (Sakarya hackathon takımı) incelemesi

Aynı yarışmaya katılan başka bir takımın açık reposu (`github.com/mberke1597/sakarya-hackathon`) 9 Aralık 2026'da incelendi.

**Lisans durumu:** Repoda LICENSE dosyası yok → kod "tüm hakları saklı" kabul edilir, **hiçbir parçası kopyalanmaz.** Kendi README'leri de kullandıkları Pixel3DMM (CC-BY-NC 4.0), MICA, FLAME (standart) ve nvdiffrast nedeniyle projenin ticari kullanıma kapalı olduğunu yazıyor. Aşağıdakiler yalnızca **yöntem/fikir** düzeyinde alınmıştır ve büyük kısmı zaten yayımlanmış makalelere dayanır.

**Mimari özeti:** MediaPipe ile doğrulama ve otomatik açı etiketleme → PIPNet/facer ile kırpma ve yüz ayrıştırma → Pixel3DMM ile piksel başına normal ve UV tahmini → çok görüntülü FLAME fit'i → burun ince ayarı + saç hacmi → nvdiffrast ile çok bantlı doku → GLB + bölge dosyası → React Three Fiber arayüzü. Süre: hızlı mod ~51 sn, yüksek kalite ~171 sn (RTX 4050, 6 GB). Bizim hackathon sürümümüz (~8 sn) çok daha hızlıydı. Kaliteleri ise çıktıları görülmeden karşılaştırılamaz.

**Plana alınan fikirler:**

| Fikir | Plandaki yeri | Not |
|---|---|---|
| Yoğun ekran-uzayı öncüller (normal + UV) ile fit | §5.2, §6.2 M1 | En büyük kalite farkı. Pixel3DMM makalesinin yöntemi; ağırlıklar NC olduğundan kendi modelimiz |
| Burun ince ayarında silüet + **normal** kaybı, Laplacian düzenleme, smoothstep geçiş, ofset üst sınırı | §5.3-1 | Ön/45° görünümlerde de çalışır; bizim eski "kontur yok → atlandı" sorunumuzu hedefler |
| Saç hacmi (yalnız dışa doğru, silüete uyan saçlı deri yer değiştirmesi) | §5.3-2 | FLAME kel kafa sorununu çözer |
| Doku: orijinal fotoğraftan örnekleme, ayrıştırma maskeli ağırlık, kazanç eşleme, çok bantlı harmanlama, gözler yalnız önden, görülmeyen bölgede saç/cilt rengi + push-pull | §5.4 | |
| Bazal fotoğrafın landmark kaldırma + PnP-RANSAC + odak ızgarasıyla hizalanması | §5.1 | Önce yalnız doku |
| Otomatik açı etiketleme ve yanlış slot düzeltme; MediaPipe'ın büyük açıda yaw'ı küçük ölçmesine dikkat | §5.1 | |
| Videodan açı boşluklarını en keskin karelerle doldurma; yön meta verisi; ön kamera ayna uyarısı | §5.1 | |
| Derinlik tabanlı (VGGTFace benzeri) köşe ofseti, tek seyrek lineer çözüm | §5.3-3 | Kullanılacak derinlik modelinin ticari lisansı doğrulanmalı |
| Frontend'de delta normal yöntemi | §5.5 | Değer 0'da model bayt düzeyinde aynı kalır |
| Kontrol köşesi (ağırlık 1) ile kaydırıcı = gerçek mm garantisi | §5.5 | |
| Kişiye bağlı ölçüm noktaları, klinik açılar (nazofrontal, nazolabial) | §5.5 | |
| Açılışta model yükleme + ısınma, `hızlı`/`yüksek` kalite ön ayarı, sunucu hazırlık durumu | §5.2, §8.1, §9 | |
| Her ince ayarın önce/sonra metriğini kaydetme | §5.6 | |

**Bilgi notu:** FLAME 2023 Open'ın varlığı bu repodaki bir nottan ("yarışma raporu FLAME 2023 Open'ı önerir") fark edildi ve resmî FLAME sitesinden ayrıca doğrulandı (§4.3).

---

## 16. Clean room kuralları (herkes okuyup onaylar)

1. Eski hackathon reposu geliştirme sırasında açılmaz, klonlanmaz, referans alınmaz.
2. Eski repodan kod, yapılandırma, üretilmiş dosya (rig, precompute, `.npy`, fikstür), test verisi, doküman kopyalanmaz.
3. Başka takımların veya lisansı belirsiz projelerin kodu kopyalanmaz; yalnızca yayımlanmış yöntemler kendi kodumuzla uygulanır.
4. Hackathon gönüllü verisi, test modelleri, ekran kayıtları hiçbir şekilde kullanılmaz.
5. Ticari kullanıma kapalı modellerin ağırlıkları, ara çıktıları veya bunlardan üretilmiş veriler (örn. NC bir modelle etiketlenmiş görüntüler) eğitimde kullanılmaz.
6. Kullanılan her dış bileşen lisans kaydına girmeden repoya eklenmez.
7. Şüphe varsa sor, ekleme.

---

*Bu belge yaşayan bir belgedir. Değişiklikler PR ile yapılır, büyük kararlar ADR ile kaydedilir.*
