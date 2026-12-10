# 0002 — Kamera modeli ve eksen kuralı

- Durum: önerildi
- Tarih: 2026-12-10
- Karar verenler: Serhat (SER-2, SER-4, SER-6)

## Bağlam

Geometri, render ve fit aynı koordinat kurallarını paylaşmalı; plan §3.4 eksen kuralının tek yerde yazılı ve testle doğrulanmış olmasını istiyor.

## Karar

- **Model/dünya ekseni:** metre; +Y yukarı, +Z ileri (yüzün baktığı yön), +X kişinin solu (sağ el sistemi). Doğrulama: `naso_facemodel::topology::check_axes`.
- **Kamera:** OpenCV pinhole kuralı: +x sağ, +y aşağı, +z ileri. Dünya → kamera `p_c = R·p_w + t`; piksel `u = fx·x/z + cx`, `v = fy·y/z + cy`; piksel merkezi `(i+0.5, j+0.5)`. Tip: `naso_render::Camera`.
- **Dönüş güncellemesi (fit):** sol pertürbasyon `R ← exp([δ]×)·R`.
- **UV:** glTF kuralı (v aşağı); `TriMesh.uvs` dönüşümsüz yazılır.
- **Rasterizasyon:** top-left fill rule, perspektif-doğru enterpolasyon; GPU yolu CPU ile parite testine tabidir.

## Sonuçlar

- Fit, render ve topoloji testleri aynı kuralı kullanır; işaret hataları testlerle yakalanır.
- Arayüz (Three.js, +Y yukarı, kamera −Z'ye bakar) dönüşümü frontend sözleşmesinde ayrıca belirtilmelidir.

## Değerlendirilen alternatifler

- OpenGL kamera kuralı (y yukarı, −z ileri): fotogrametri/PnP literatürü ve landmark verisi OpenCV kuralında olduğu için reddedildi.
