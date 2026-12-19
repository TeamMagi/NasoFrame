# Serhat — Geometri: ilerleme durumu

Son güncelleme: 2026-12-10. Dal: `develop`. Kaynak görev listesi: [URUN_PLANI.md §11.3](../URUN_PLANI.md).

**Önemli:** Gerçek FLAME 2023 Open dosyaları henüz eklenmedi. Tüm geometri kodu aynı yapıdaki **sentetik model** (`naso_facemodel::synthetic::tiny_model`, ~222 köşe) ile geliştirildi ve test edildi. Aşağıdaki sayılar sentetik veriye aittir; gerçek modelle yeniden ölçülmeleri gerekir. Gerçek model gelince yapılacaklar: [`models/README.md`](../../models/README.md) → "YAPILACAK".

## Görev durumu

| Kod | Görev | Durum | Crate / dosya | Öne çıkan ölçüm (sentetik) |
|---|---|---|---|---|
| ORT-3 | FLAME 2023 Open lisans doğrulama | Lisans okundu; indirme + yazılı teyit bekliyor | `docs/LISANS_KAYDI.md`, ADR 0003 | Ticari kullanım: evet (Open model); FLAME verisi şifrelenmez |
| SER-1 | FLAME yükleyici, LBS | v1 tamam (sentetik) | `facemodel`, `ml/facemodel` | Rust ↔ numpy parite < 1e-9 m |
| SER-2 | Topoloji, UV, bölgeler, eksen | v1 tamam (sentetik) | `facemodel::topology`, `docs/contracts/topology/` | UV dikiş bölme, source_vertex eşlemesi |
| SER-3 | Sentetik fit fikstürleri | tamam | `fit::synthetic` | deterministik |
| SER-4 | Render (CPU + wgpu) | tamam | `render` (`gpu` özelliği) | GPU↔CPU silüet farkı %0, derinlik ≤ 7.5e-5 m |
| SER-5 | GLB okuma/yazma | tamam | `glb` | round-trip < 1e-5 m |
| SER-6 | fit v1 (tek görüntü landmark) | tamam | `fit::landmark_fit`, `fit::pnp` | 1 px gürültü: 0.5–1.3 mm |
| SER-7 | Ölçek (iris/IPD, estimated) | tamam | `fit::scale` | gürültüsüz s 1e-6 |
| SER-8 | fit v2 (çok görüntü + silüet) | tamam | `fit::multiview`, `fit::silhouette` | seyrek landmark: 1.30 → 0.64 mm (silüetle) |
| SER-9 | Rig / bölge dosyası | v1 tamam (sentetik) | `facemodel::rig`, `docs/contracts/rig/` | 12 nokta, 6 araç, 6 ölçüm |
| SER-10 | fit v3 (yoğun UV + normal) | tamam (kusursuz haritalarla) | `fit::dense` | seyrek senaryo: 0.64 → 0.011 mm |
| SER-11 | Burun ince ayarı | tamam | `refine::nose` | ofset hatası 0.217 → 0.000 mm |
| SER-12 | Saç hacmi | tamam | `refine::hair` | silüet rms −%64, yüz yer değiştirmesi 0 |
| SER-13 | NICP tarama kaydı | çekirdek tamam | `mesh::registration` | farklı topoloji: 4.85 → 0.038 mm |
| SER-14 | Bazal foto hizalama | tamam | `fit::baseline` | %25 aykırı: fx hatası %1.15; gerekçeli atlama |
| SER-15 | Videodan rekonstrüksiyon | Sentetikte tamam (paket 1–7, [plan](../plan/SER-15.md)): girdi sözleşmesi, sentetik video, kare seçimi, kare başı poz, wgpu plane-sweep (CPU paritesi), fotometrik poz iyileştirme + görünürlük karışımı, `VideoReconStage`. Kalan: host bağlantısı (Fit aşaması bekleniyor), gerçek video + referans tarama ile kabul | ADR 0004, `refine::recon` | sentetik ablasyon: burun 0.99 → 0.43–0.59 mm, ön yüz 1.09 → 0.72–0.81 mm; poz gürültüsünde tüm yüz 0.49 mm; GPU stereo 5–6× hızlı |
| SER-16 | Burun yoğunlaştırma + rig | tamam | `mesh::subdivide`, `facemodel::densify` | landmark konumu korunur (1e-12) |
| SER-17 | Derinlik tabanlı detay (ops.) | tamam (geometri kısmı) | `refine::depth` | derinlik rms −%93 |

## Açık işler ve riskler

1. **Gerçek FLAME 2023 Open (2026-12-10 eklendi):** `.nfm`'e çevrildi, Rust↔Python paritesi < 1e-9 m. Pakette UV/maske/landmark yok → `topology::detect_anatomy` (orta sagital profil analizi, clean room) ile landmark, bölge (`RegionSpec::from_anatomy`), referans köşe ve rig (`Rig::build_from_anatomy`) üretiliyor. Gerçek ortalama yüzde ölçümler: burun uzunluğu 41.7 mm, uç projeksiyonu 15.4 mm, alar 28.9 mm, nazolabial 115°, nazofrontal 151° (üst sınırda; FLAME ortalamasında burun kökü sığ), göz merkezleri arası 63.1 mm. Kalan: scalp bölgesi dar (210 köşe, saç hacmi için genişletilmeli); menton/stomion ±2–3 mm belirsiz; fit/refine zincirinin gerçek modelle yeniden ölçülmesi; topoloji/rig sözleşme dosyalarının gerçek model için yayımlanması (`flame_report --out`).
2. **Lisans teyidi:** ps-license@tue.mpg.de'den yazılı ticari kullanım teyidi (ADR 0003).
3. **Derinlik ağı (SER-17) ve SER-15 B yolu:** Depth Anything ağırlıklarının eğitim verisi lisansı doğrulanana kadar ürüne girmez (ADR 0004).
4. **Silüet terimi yanlılığı:** gürültüsüz durumda ~0.1 mm. İşaretli DT denendi, yanlılığı azaltmadı (olası neden: rasterizasyonun dışbükey kontur uçlarını kırpması); seçenek olarak duruyor, varsayılan işaretsiz. Alt-piksel kontur modeli ileride.
5. **Sentetik model:** dışa sargılı hale getirildi (2026-12-10, FLAME ile tutarlı). Kaba olduğu için ölçümler (özellikle rig ve burun) gerçek modelde yeniden ayarlanmalı.
6. **Entegrasyon:** `worker` (Samet) Stage arayüzüne bağlama; `perceive` (M1, Görkem) çıktısının `fit::DensePrior`'a verilmesi; UV sözleşmesi M1 ile ortak (silindirik dikiş v0).
7. **NICP hızı:** çözüldü — 5k şablon → 40k hedef release 1.2 s (`cargo run --release -p naso-mesh --example nicp_bench`).
8. **Sentetik model ölçeği:** göz merkezleri arası ~117 mm (insan ~63 mm); IPD önseli sentetikte yanlış ölçek verir. Gerçek FLAME'de göz merkezleri arası 63.1 mm → IPD önseli gerçek modelde tutarlı.
9. **API boşluğu:** `DensifiedModel` için dikiş bölünmüş (UV'li) mesh yardımcısı yok; `crates/refine/examples/geometry_pipeline.rs` içinde yerel çözüm var, `facemodel::densify`'a taşınmalı.
10. **Entegrasyon örneği:** `cargo run --release -p naso-refine --example geometry_pipeline -- <çıkış>` → GLB + rig + ölçümler + rapor (worker için referans).
11. **Ortam:** bozuk MinGW `dlltool` sorunu çözüldü (2026-12-10, eski `C:\MinGWin` PATH'ten çıkarıldı; GPU testleri geçici çözümsüz geçiyor).
12. **Gerçek FLAME ölçümü (2026-12-10, `docs/olcum/`):** v0'da fit 4.5 mm idi; kök nedenler: silindirik UV'de aynı UV'nin birden çok üçgene düşmesi (aday seçimi eklendi), belirsiz UV örneklerinde normal teriminin gerçeği cezalandırması (süzgeç), soğuk başlangıçta yerel minimum (normalsiz ısınma turları), Jacobian'da şekil-düzenleyici sütun hatası. v1 (mükemmel öncül, 1 px): fit 0.145 mm, burun 0.23 mm, ölçek oranı 1.0002, 5.2 s. Açık: (a) bozulmuş öncülde fit 4.5 mm / hizalı 2.4 mm — gürültüye dayanıklılık (normal ağırlığı, ısınma, Huber) incelenecek; (b) `estimate_scale` iris+nüfus IPD önseli gerçek ölçeği %2.5 kaydırıyor (bireysel IPD ≠ 63 mm; metrik bilgi olmadan beklenen sınır — SAD-17 derinlik sensörü bunu çözer); (c) daha geniş tohum denemesi.

## Kalite kapısı

Her commit öncesi `cargo fmt`, `cargo clippy -D warnings`, `cargo test`; `cargo deny check` → advisories/bans/licenses/sources ok.
