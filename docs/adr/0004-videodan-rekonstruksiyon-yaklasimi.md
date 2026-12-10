# 0004 — Kısa telefon videosundan rekonstrüksiyon yaklaşımı (SER-15)

- Durum: önerildi
- Tarih: 2026-12-10
- Karar verenler: Serhat (SER-15)

## Bağlam

SER-15, ~10–20 sn'lik elde çekilmiş telefon videosundan yüz geometrisi çıkarmayı ve sonucu FLAME topolojili şablona NICP ile kaydetmeyi hedefler (Plan §3.1, §4.2, SER-15 satırı; E4 kilometre taşı).

Kısıtlar:

- Ürün klinik PC'sinde (Windows/macOS) yerel çalışır; çalışma zamanı Rust, **Python yok** (Plan §3.1). Model inference `ort` ile ONNX; GPU hesabı `wgpu` (Vulkan/DX12/Metal). Klinik donanımı çeşitlidir: NVIDIA garantisi yok, Apple Silicon var.
- Lisans kuralı (Plan §4.1): izinli MIT, Apache-2.0, BSD-2/3, ISC, Zlib, MPL-2.0, CC0, CC-BY-4.0. NC, araştırma-only, AGPL ve belirsiz durum ret. Kayıtta **kod, ağırlık ve eğitim verisi** lisansı ayrı ayrı tutulur.
- Depoda hazır olanlar: `crates/mesh/src/registration/` içinde Amberg 2007 NICP (`nicp`, `NicpConfig` ile sertlik takvimi, `max_distance`, `normal_angle_deg`, `reject_boundary`, `NicpLandmark`, `rigid_align`; BVH en yakın nokta; seyrek CG çözücü; köşe sırası şablonla aynı kalır). SER-14 ile bazal fotoğraf hizalama (PnP-RANSAC, odak serbest LM) var; SER-10 ile fit v3 çalışıyor. Yani **kare başına yüz-modeli fit'inden kamera pozu** zaten üretilebilir.
- Yüz özellikleri: dokusuz/parlak cilt (SfM ve fotometrik MVS için zor), hafif baş/ifade kıpırdaması (katı-sahne varsayımını bozar), kısa ve çoğunlukla yarım-çember yörünge.

Bu belgedeki dış olgular 2026-12-10'da (erişim tarihi) web'den okundu; "doğrulanacak" işaretliler okunamadı veya kaynakta yazmıyor.

## Karar

Önerilen boru hattı (katmanlı; her katman bağımsız bırakılabilir):

1. **Poz:** Birincil kaynak, kendi yüz-modeli kare başı fit'imiz (SER-14/SER-10 altyapısı; her kare için FLAME + kamera, odak ortak). Bu, kafa-sabit bir çerçevede çalıştığı için baş hareketini de otomatik çözer (kamera yerine baş hareket ediyor olsa bile göreli poz aynıdır). İsteğe bağlı doğrulama/iyileştirme: COLMAP (BSD-3) ile SfM, **yalnız çevrimdışı karşılaştırma aracı olarak** ve ürüne gömülmeden; ürün içinde SfM gerekirse kendi Rust bundle adjustment'ımız (zaten LM çözücü var) poz iyileştirmesi yapar.
2. **Yoğun geometri (öncelik sırası):**
   - **A (birincil prototip):** Kendi wgpu tabanlı çok görüntülü derinlik: kare başı kısa-baz-çizgili plane-sweep / PatchMatch stereo (yüz bölgesi maskesi + FLAME fit'inden gelen derinlik aralığı öncülü) → derinlik haritası füzyonu (TSDF veya yüzeysel nokta füzyonu, kendi Rust kodu) → marching cubes ile ağ. Hiçbir dış kod/ağırlık gerektirmez; lisans riski sıfır; Windows/macOS/GPU-bağımsız (wgpu).
   - **B (hızlandırıcı, koşullu):** Apache-2.0 ağırlıklı bir tek-/çok-görüntülü derinlik modeli (Depth Anything 3 Small/Base veya Depth Anything V2 Small, MapAnything-apache) ONNX ile derinlik/normal öncülü olarak kullanılır; A'nın eşleştirme maliyetine zayıf ön bilgi sağlar. **Eğitim verisi denetimi tamamlanmadan ürüne girmez** (tabloya bkz.).
   - **C (yalnız doku/görünüm, isteğe bağlı):** Brush (Rust, Apache-2.0) ile 3DGS; geometri kaynağı olarak değil, görsel doğrulama ve doku için. Yüz geometrisi için güvenilmez (floaters, yüzey belirsizliği); 2DGS/mesh çıkarma Brush'ta yok (doğrulanacak).
3. **Ağ çıkarma:** Füzyon sonrası marching cubes (kendi Rust kodu) → temizleme (yüz bölgesi kırpma, en büyük bileşen, Laplacian düzgünleştirme).
4. **Kayıt:** Mevcut `nicp` ile FLAME şablonu → füzyon ağına. Başlangıç: fit'ten gelen FLAME + poz (rigid_align ile sağlamlaştırılır); landmark olarak fit'in köşe-hedef çiftleri (`NicpLandmark`); kenar/delik köşeleri `reject_boundary` + `max_distance` + `normal_angle_deg` ile ayıklanır. Sonuç şablon köşe sırasıyla döner (SER-15 çıktısı). Kalite metriği: `residual_rms`, `inlier_ratio`, referans setteki mm hatası (SER-15 "referans sette iyileşme" kriteri).

Faz planı:

| Faz | İş | Çıkış ölçütü |
|---|---|---|
| P0 (1 hf) | Lisans kaydı girişleri; COLMAP'i yalnız çevrimdışı "altın poz" olarak 10 örnek videoda çalıştır; bizim kare-fit pozlarıyla karşılaştır | Poz hatası ölçüldü; hangi poz kaynağı yeterli karar verildi |
| P1 (2–3 hf) | Video → kare seçimi (bulanıklık/örtüşme) → poz (kendi fit) → A: wgpu derinlik + TSDF + MC (CPU yedekli) | Referans videolarda ağ üretimi, süre bütçesi (hedef <60 sn, orta GPU) |
| P2 (1–2 hf) | NICP kaydı + metrikler; tek-foto fit'e karşı mm iyileşmesi | Referans sette iyileşme (SER-15 kabul) |
| P3 (koşullu) | B: derinlik öncülü ONNX; eğitim verisi denetimi geçerse | Ablasyon: öncülsüz vs öncüllü |
| P4 (koşullu) | C: Brush ile doku/önizleme | Yalnız ürün değeri varsa |

Prototiplenmesi gerekenler: (a) kare başı fit pozlarının MVS için yeterli doğruluğu (≤ ~0.5 px yeniden izdüşüm); (b) dokusuz yanak/alın bölgelerinde derinlik tamamlama (FLAME öncülü + düzgünlük); (c) baş/ifade hareketinin tutarlılık maskesiyle atılması; (d) süre/bellek bütçesi 8 GB GPU ve Apple Silicon'da; (e) NICP'in dolu/gürültülü füzyon ağında kenar davranışı (burun kanadı, göz çevresi).

## Sonuçlar

Olumlu:
- Çekirdek hat (poz, füzyon, ağ, NICP) tamamen kendi Rust koduyla; lisans, Python, CUDA ve platform riski yok.
- Mevcut yatırımlar (SER-10/14 fit, NICP, LM/CG çözücüler) yeniden kullanılır.
- Dış bileşen eklemek hâlâ mümkün; her biri lisans kaydı ve CI denetimine tabidir.

Olumsuz / riskler:
- MVS'i kendimiz yazmak geliştirme maliyeti getirir (PatchMatch/plane-sweep + füzyon, tahmini 4–6 hf kıdemli iş); COLMAP/OpenMVS kalitesine ulaşamama riski.
- Yüz için fotometrik MVS zayıf: dokusuz bölgeler, speküler parlama, gözler, saç. FLAME öncülü olmadan delikli ağ çıkar; kayıt sonuçları öncüle yaslanıp "videonun katkısı"nı gizleyebilir (ölçüm tasarımı: öncülsüz karşılaştırma yapılmalı).
- Baş hareketi ve ifade; 10–20 sn'de hasta kıpırdarsa katı-sahne varsayımı bozulur.
- Video HEVC/H.264 çözme: işletim sistemi çözücüleri (Plan §4.2) — platformlar arası kare farkı doğrulanacak.
- Öğrenilmiş modellerin eğitim verisi lisansı belirsizliği (B yolu için engel).

Açık sorular:
- Hastaya video çekim protokolü (yörünge, hız, ışık) ve çekim uygulamasında gerçek zamanlı kalite denetimi (SER-ilgili çekim işleri).
- COLMAP'i ticari ürünün **içine** koymak lisans açısından uygun (BSD-3) ama dense kısmı CUDA'ya bağlı; yine de ürüne gömülmesi önerilmiyor (aşağıda). İstenirse yalnız NVIDIA'lı "güçlü istasyon" seçeneği olarak ayrı ADR.
- DA3/MapAnything Apache ağırlıklarının eğitim verisi isimleri ve lisansları (doğrulanacak).
- Meta "VGGT License" metninin tıbbi-uygulama maddesi (aşağıda): hukuki görüş gerekirse bile varsayılan ret.
- Mac'te wgpu/Metal'de PatchMatch performansı (doğrulanacak).

## Değerlendirilen alternatifler

Karşılaştırma (erişim tarihi hepsi için 2026-12-10):

| Bileşen | Kod lisansı | Ağırlık lisansı / eğitim verisi | Rust / Python | Platform | Karar |
|---|---|---|---|---|---|
| COLMAP (SfM + MVS) — [github.com/colmap/colmap](https://github.com/colmap/colmap) | BSD (yeni BSD; BSD-3) | Öğrenilmiş ağırlık yok (klasik) | C++/CUDA; pycolmap Python bağları; Rust yok | Windows/Linux/macOS; yoğun stereo (`patch_match_stereo`) **CUDA** (veya AMD HIP kaynak derlemesiyle); macOS'ta GPU yok ([install](https://colmap.github.io/install.html), eski kaynaklarda "dense requires CUDA" hatası) | **Yalnız çevrimdışı referans/doğrulama**; ürün çalışma zamanına gömülmez (NVIDIA bağımlılığı, C++ ikilisi) |
| GLOMAP — [github.com/colmap/glomap](https://github.com/colmap/glomap) | BSD-3-Clause (ETH Zürih) | Yok | C++ | — | Depo **9 Mart 2026'da arşivlendi**, COLMAP'e "global mapper" olarak taşındı; ayrı kullanılmaz, gerekirse COLMAP içindeki sürüm |
| Brush — [github.com/ArthurBrussee/brush](https://github.com/ArthurBrussee/brush) | Apache-2.0 | Yok (eğitim sırasında öğrenilir) | **Rust** (Burn + WebGPU) | Windows/macOS/Linux, Android, tarayıcı; girdi COLMAP/Nerfstudio formatı | Opsiyonel (C yolu, doku/önizleme). Geometri için seçilmez: mesh çıkarma yok (doğrulanacak), sürüm/yayın etiketi okunamadı (doğrulanacak), poz girdisi ister |
| gsplat — [github.com/nerfstudio-project/gsplat](https://github.com/nerfstudio-project/gsplat) | Apache-2.0 | Yok | Python + CUDA (PyTorch 2.7+) | Linux/Windows, NVIDIA; macOS yok | **Ret (teknik)**: Python/CUDA çalışma zamanı kuralına aykırı; yalnız çevrimdışı deney aracı olabilir |
| VGGT — [github.com/facebookresearch/vggt](https://github.com/facebookresearch/vggt), [HF Commercial](https://huggingface.co/facebook/VGGT-1B-Commercial) | "VGGT License" (özel; Temmuz 2025), ticari kullanıma izin, askeri hariç | VGGT-1B: **ticari değil**; VGGT-1B-Commercial: başvuru/kapılı erişim, "vggt-aup-license", eğitim verisi sayfada **belirtilmemiş** | Python/PyTorch, CUDA beklenir; ~1B param | NVIDIA ağırlıklı | **RET.** Lisans izin listesinde yok (özel Meta lisansı). AUP "lisanssız tıp uygulaması", "askeri", "zararın ifşası" gibi maddeler içerir; klinik ürün için hukuki belirsizlik. Redistribüsyonda aynı sözleşmenin devri zorunlu. Eğitim verisi belirsiz (kağıtta Co3D gibi NC veri olasılığı → doğrulanacak). "Belirsiz = ret" |
| MapAnything — [github.com/facebookresearch/map-anything](https://github.com/facebookresearch/map-anything), [HF apache](https://huggingface.co/facebook/map-anything-apache) | Apache-2.0 | `map-anything-apache`: Apache-2.0; `map-anything`: **CC-BY-NC 4.0**. 13 eğitim verisi listeli (ScanNet++, BlendedMVS, MegaDepth, DL3DV vb.) ama lisansları ve hangi ağırlığın hangi veriyle eğitildiği **yazmıyor** | Python/PyTorch; ~1B param, ONNX'e çevrilebilirliği doğrulanacak | CUDA önerilir | **Şartlı / doğrulanacak.** Yalnız `-apache` ağırlık; eğitim verisi lisans denetimi (ör. ScanNet++ ve DL3DV koşulları şüpheli) tamamlanmadan ret. Plan kuralı: eğitim verisi lisansı kayıtta zorunlu |
| Depth Anything 3 — [github.com/ByteDance-Seed/Depth-Anything-3](https://github.com/ByteDance-Seed/Depth-Anything-3), [da3-small](https://huggingface.co/depth-anything/da3-small) | Apache-2.0 | Small, Base, Metric-Large, Mono-Large: Apache-2.0; Large/Giant/Nested: **CC-BY-NC 4.0**. Eğitim: "yalnız kamuya açık akademik veri setleri" — adlar yok | Python/PyTorch; çıktı derinlik + güven + **kamera pozu + iç parametre**; topluluk ONNX/CoreML dönüşümleri var (lisans her dönüşümde ayrı doğrulanmalı) | ONNX ile CPU/GPU olası | **Şartlı (B yolu aday).** Yalnız Small/Base; "akademik veri" muhtemelen NC veri içerir → eğitim verisi denetimi şart (doğrulanacak). Poz çıktısını yüz fit'iyle karşılaştırmak P3'te denenir |
| Depth Anything V2 — [github.com/DepthAnything/Depth-Anything-V2](https://github.com/DepthAnything/Depth-Anything-V2) | Apache-2.0 | **Small: Apache-2.0**; Base/Large/Giant: CC-BY-NC-4.0. Eğitim verisi (sentetik + sözde etiketli gerçek) sayfada yok → doğrulanacak | Python → ONNX; ort ile çalışır | ONNX Runtime her yerde | Plan'da zaten aday. Tek görüntü göreli derinlik: MVS'in yerini tutmaz, yalnız zayıf öncül. Metrik varyant lisansı doğrulanacak |
| Gaussian splat orijinal Inria 3DGS | Araştırma/NC | — | Python + CUDA | NVIDIA | **Ret** (NC) |
| DUSt3R / MASt3R | CC-BY-NC | CC-BY-NC | Python | — | **Ret** (NC; plan §4.2) |
| OpenMVS — [github.com/cdcseacave/openMVS](https://github.com/cdcseacave/openMVS) | **AGPL-3.0** | — | C++ | — | **Ret** (AGPL; plan §4.1) |
| Kendi wgpu MVS + TSDF + marching cubes | Bize ait | Yok | **Rust + wgpu** | Windows/macOS, her GPU | **Seçildi** (A yolu) |

Kırmızı bayraklar:

1. **VGGT**: Ticari sürüm var ama özel lisans (izin listesinde yok), ağırlıklar kapılı, AUP'de "lisanssız tıp uygulaması" gibi ifadeler (tıbbi alanda belirsizlik) ve eğitim verisi belirsiz. Kullanılmaz.
2. **MapAnything / Depth Anything 3 / Depth Anything V2**: Kod ve "küçük" ağırlıklar Apache-2.0 olsa da aynı repoda **aynı addaki bazı ağırlıklar CC-BY-NC**; yanlış checkpoint indirmek NC ihlalidir. Üstelik ağırlık Apache olsa da **eğitim verisi lisansı** (DA3 "akademik veri", MapAnything 13 veri seti) doğrulanmadı; Plan §4.1 eğitim verisini kayda zorunlu kıldığı için "doğrulanacak" = ürüne girmez.
3. **COLMAP**: Lisans (BSD) temiz; engel teknik (CUDA/C++). GLOMAP arşivlendi.
4. **OpenMVS**: AGPL → ret. Hukuki görüş bile istenmiyor; alternatifimiz var.
5. HF'deki üçüncü taraf ONNX/CoreML dönüşümleri kendi lisans başlığıyla gelir; resmi karttaki lisansla eşleştiği ve kaynağı doğrulandığı sürece kullanılabilir (doğrulanacak), aksi hâlde ağırlığı kendimiz dönüştürürüz.

Reddedilen yaklaşımlar (özet): ürüne COLMAP dense gömmek (NVIDIA bağımlılığı); gsplat ile Python/CUDA eğitim (çalışma zamanı kuralı); Gaussian splat'tan doğrudan yüzey (yüz için güvenilmez, ağ çıkarma zayıf); öğrenilmiş feed-forward poz (VGGT/DA3/MapAnything) birincil poz kaynağı olarak (lisans/veri belirsizliği + bizim yüz fit'imiz zaten daha sıkı poz veriyor); kameradan bağımsız SfM'i tek poz kaynağı yapmak (dokusuz yüzde kırılgan).

## Kaynaklar (erişim 2026-12-10)

- https://github.com/colmap/colmap, https://colmap.github.io/install.html
- https://github.com/colmap/glomap (arşivlendi 2026-03-09)
- https://github.com/ArthurBrussee/brush
- https://github.com/nerfstudio-project/gsplat
- https://github.com/facebookresearch/vggt, https://raw.githubusercontent.com/facebookresearch/vggt/main/LICENSE.txt, https://huggingface.co/facebook/VGGT-1B-Commercial
- https://github.com/facebookresearch/map-anything, https://huggingface.co/facebook/map-anything-apache
- https://github.com/ByteDance-Seed/Depth-Anything-3, https://huggingface.co/depth-anything/da3-small
- https://github.com/DepthAnything/Depth-Anything-V2
- https://github.com/cdcseacave/openMVS
