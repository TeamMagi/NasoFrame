# SER-15 — Videodan rekonstrüksiyon: uygulama planı

- Tarih: 2026-12-15
- Yaklaşım: [ADR 0004](../adr/0004-videodan-rekonstruksiyon-yaklasimi.md) (A yolu: kendi plane-sweep/MVS + TSDF + MC + NICP)
- Durum belgesi: [ilerleme/serhat-geometri.md](../ilerleme/serhat-geometri.md)

## Tahmin

- Sentetikte tamam, GPU'lu, ürüne bağlı: **3–4 hafta**.
- Kabul ("referans sette iyileşme"): gerçek video + referans tarama gelince ~1 hafta. Takvimi veri belirler (GOR-2 ikinci tur).
- Plan kutusu: Hafta 21–28.

## Hazır (P1)

CPU plane-sweep stereo (`refine::recon::stereo`), TSDF füzyonu, marching cubes, ağ temizleme, NICP kayıt, uçtan uca `reconstruct_from_images`.

## İş paketleri

| # | Paket | Süre | Kabul |
|---|---|---|---|
| 1 | Girdi sözleşmesi: kare dizisi + iç parametre + yön (`contracts::recon`); PNG dizisinden yükleyici. Video çözme SAM-14'te, beklenmez | 1 gün | Tip + doğrulama + yükleyici testleri |
| 2 | Gerçekçi sentetik video üreteci (`render` ile): yarım çember yörünge, hareket bulanıklığı, gürültü, speküler, baş/ifade kıpırdaması | 3–4 gün | Bilinen gerçek ağla sentetik diziler |
| 3 | Kare seçimi: Laplacian varyansı bulanıklık puanı, açı kapsaması, baz çizgisi/örtüşme → 30–60 kare | 2–3 gün | Bulanık kareler elenir, açı boşluğu kalmaz |
| 4 | Kare başı poz: ortak kimlik/odak `fit_multiview`; ≤ ~0.5 px yeniden izdüşüm; hareket tutarlılık maskesi | 4–5 gün | Sentetikte poz hatası raporu |
| 5 | wgpu plane-sweep (WGSL, f32), CPU yedek, GPU↔CPU parite | 1–1,5 hf | Parite + süre (< 60 sn orta GPU) |
| 6 | Ablasyon/metrik: tek foto fit vs video vs öncülsüz video | 2–3 gün | Rapor |
| 7 | Ürüne bağlama: worker/job aşaması, ilerleme, hata kodları | 2–3 gün | Sahte hatta uçtan uca test |
| 8 | Gerçek veri: COLMAP yalnız çevrimdışı altın poz; referans taramayla mm ölçümü | veri gelince ~1 hf | SER-15 kabulü |
| ops. | PatchMatch (Galliani 2015 paralel yayılım, Bleyer 2011 eğik pencere) | +1–2 hf | Plane-sweep yetmezse |

Sıra: 1 → 2 → (3, 4) → 5 → 6 → 7; 8 veriyi bekler.

## Durum (2026-12-15)

Paket 1–7 sentetikte tamam (commit'ler: `SER-15 paket N`). Ek paket 6b: fotometrik poz iyileştirme + görünürlük karışımı (poz gürültüsünde tüm yüz 10.3 → 0.49 mm).

| Kol (release, 40 kare 160x120, mm rms) | Tüm yüz | Ön yüz | Burun |
|---|---|---|---|
| Yalnız öncül | 0.646 | 1.089 | 0.993 |
| Video + öncül | 0.547 | 0.805 | 0.586 |
| Video, öncülsüz | 0.486 | 0.754 | 0.500 |
| Video + poz gürültüsü | 0.489 | 0.721 | 0.428 |

Kalan: (1) host'a bağlama — Fit aşaması `VideoReconInputs` üretince `VideoReconStage` Fit ile Texture arasına eklenir; (2) paket 8 — gerçek video + referans tarama; (3) `fit` içinde sabit β seçeneği (poz kestirimindeki çapa görüntülerini kaldırır); (4) Mac/Metal'de GPU denemesi; (5) video+öncül kolunda burun 0.49 → 0.59 mm gerilemesi incelenecek.

## Riskler

1. Gerçek video/referans tarama yok (GOR-2 ikinci tur).
2. SAM-14 (video çözme) bitmedi — kare dizisi girdisiyle aşılır.
3. Dokusuz cilt/parlama — öncülsüz ablasyon zorunlu (paket 6).
4. Gerçek FLAME'de bozuk öncülle fit 4.5 mm — kare başı poz kalitesini etkiler (paket 4).

## Araştırma notları (2026-12-15)

- wgpu tabanlı hazır PatchMatch/MVS bulunamadı; kendimiz yazarız. WGSL'de f64 yok → maliyet f32, parite toleransı buna göre.
- Kare seçimi pratiği: Laplacian ile bulanıklık eleme, %60–80 örtüşme; yüz için kendi fit pozumuzla açı/baz seçimi.
- Brush: PLY dışa aktarma var, ağ çıkarma yok; yalnız önizleme/doku adayı (ADR 0004 değişmedi).

Kaynaklar: Galliani vd. ICCV 2015; Bleyer vd. BMVC 2011; Essex "Video frame extraction for 3D reconstruction"; github.com/ArthurBrussee/brush.
