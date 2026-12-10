# Rig sözleşmesi (`schema_version: 1`)

Bu dizin, burun araçlarının (kontrol köşeleri, ağırlıklar, pivotlar, eksenler) ve kişiye bağlı ölçüm noktalarının tanımlandığı rig dosyasını belgeler. Kod: `crates/facemodel/src/rig/`. Rust, WASM ve frontend aynı dosyayı okur.

## Durum

Gerçek FLAME 2023 Open **model dosyası** (`models/flame/flame2023_open.nfm`) repoda yok (Git dışı). Bu dizindeki `flame2023_open.rig.json`, o modelden üretilmiş gerçek sözleşmedir; `synthetic_tiny42.rig.json` ise `tiny_model(42)` ve `synthetic_tiny42.topology.json` için üretilmiş örnek fikstürdür. Sentetik dosya gerçek model için geçerli değildir.

Fikstürü yeniden üretmek için:

```
cargo run -p naso-facemodel --example write_rig -- docs/contracts/rig/synthetic_tiny42.rig.json
```

`tests/rig.rs` fikstürün bu çıktıyla birebir aynı olduğunu doğrular (determinizm).

## Gerçek model: FLAME 2023 Open

`flame2023_open.rig.json`, FLAME 2023 Open şablonundan (5023 köşe, 9976 yüz) `Rig::build_from_anatomy` ile üretilmiştir; ölçüm noktaları ve araç ağırlıkları gerçek şablona göre seçilir.

- **Lisans:** CC-BY-4.0. Atıf: Li, Bolkart, Black, Li, Romero, "Learning a model of facial shape and expression from 4D scans", SIGGRAPH Asia 2017; <https://flame.is.tue.mpg.de>.
- **Yeniden üretim:**

  ```
  cargo run --release -p naso-facemodel --example flame_report -- models/flame/flame2023_open.nfm --out <dizin>
  ```

  Ardından `<dizin>/rig.json` bu dizine `flame2023_open.rig.json` olarak kopyalanır. Rig, aynı çalıştırmada üretilen `flame2023_open.topology.json` ile eşleşir.
- **Doğrulama:** `template_hash` (`632527ca26eb64ae`) modelin şablonunu doğrular; model değişirse dosya geçersizdir ve yeniden üretilmelidir. Model dosyasının kendisi repoda yoktur.
- `tests/flame_contracts.rs` dosyayı her zaman okur; model varsa `validate_against` ve aynı içeriğin yeniden üretildiğini (determinizm) denetler.

## Birimler ve eksen kuralı

- Dosyada konumlar **barycentric**'tir (şablon yüzü + ağırlıklar); mutlak koordinat yoktur.
- İç geometri **metre**. Araç değerleri (`apply_tool`, `min`/`max`) **mm** veya **derece**; arayüz ve değişiklik JSON'u mm/derecedir (o JSON bu modülde üretilmez).
- Eksen kuralı topoloji sözleşmesiyle aynıdır: sağ el sistemi, **+Y yukarı, +Z ileri, +X kişinin solu**. Bu yüzden `alar_left.x > alar_right.x`.

## Köşe sırası kuralı

Köşe indeksleri şablon köşe sırasına göredir; hiçbir işlem köşeleri yeniden sıralamaz/birleştirmez. `apply_tool` çıktısı girdiyle aynı uzunlukta ve sıradadır, yalnız aracın kontrol köşeleri değişir. Dikiş bölünmüş (UV) mesh için deformasyon N şablon köşesinde hesaplanır; bölünmüş köşe `j` için `source_vertex[j]` kullanılır (bkz. topoloji sözleşmesi).

## Alanlar

| Alan | Anlam |
|---|---|
| `schema_version` | Her zaman `1`. |
| `template_hash` | `naso_facemodel::topology::template_hash` değeri (FNV-1a 64, 16 hane hex). Şablon değişirse dosya geçersizdir. |
| `landmarks` | Ad → `{face, bary, vertices}`. `face`: şablon yüz indeksi; `bary`: üç ağırlık (≥0, toplam 1); `vertices`: o yüzün köşe indeksleri (`faces[face]`; Rig yüz tablosu taşımadığı için tekrar edilir, `validate_against` modelle eşleştiğini denetler). Konum = `bary[0]·v[vertices[0]] + bary[1]·v[vertices[1]] + bary[2]·v[vertices[2]]`. |
| `tools[]` | Araç tanımları (aşağıda). Sıra v1'de: `dorsal_hump`, `tip_projection`, `tip_rotation`, `alar_width`, `bridge_width`, `nose_length`. |
| `tools[].name` | Araç adı (benzersiz). |
| `tools[].unit` | `"mm"` veya `"deg"`. |
| `tools[].min` / `max` | Değer sınırları (birimiyle); `min < 0 < max`. Sınır dışı değer `apply_tool`'da hatadır. |
| `tools[].vertices` | Kontrol köşeleri: artan sıralı, tekrarsız, `< N`. |
| `tools[].weights` | Köşe başına ağırlık `[0, 1]`; `vertices` ile aynı uzunluk. Çekirdek köşeler 1, dışa doğru smoothstep ile düşer. |
| `tools[].pivot` | `{"landmark": "<ad>"}` veya `"centroid"` (kontrol köşelerinin ağırlıklı merkezi). Yalnız dönüş araçlarında kullanılır. |
| `tools[].axis` | `{"between": {"from","to"}}` (noktadan noktaya birim vektör), `{"fixed": [x,y,z]}`, `"normal"`, `"lateral_x"`. |

`normal`: rig köşe/yüz topolojisi taşımadığı için gerçek köşe normali değil, **sırt profili normali**dir: sagittal düzlemde `nasion→pronasale` doğrusuna dik, dışa (öne/yukarı) bakan birim vektör. Kişinin ölçüm noktalarından türetilir.

## Ağırlık üretimi

Çekirdek köşelere (araca özgü seçim) 1 verilir; `nose` bölgesi + 2 halka (`ZONE_RINGS`) içinde, kenar uzunluklu Dijkstra mesafesiyle `1 − smoothstep(d / falloff)` ağırlığı hesaplanır, `falloff` dışında 0 olur ve köşe dosyaya girmez. Bölge dışına taşma yoktur; üretim deterministiktir.

## Araç anlamı (v1)

`value` sınırlar içinde mm/derecedir; `value = 0` köşeleri bayt düzeyinde aynı bırakır.

| Tür | Araçlar | Etki |
|---|---|---|
| Öteleme (mm) | `dorsal_hump` (`normal`), `tip_projection` (`fixed [0,0,1]`), `nose_length` (`between nasion→pronasale`) | Köşe `weight · value · 1e-3 · eksen` (m) kayar. Ağırlığı 1 olan köşe tam `value` mm gider. |
| Yanal (mm) | `alar_width`, `bridge_width` (`lateral_x`) | `value` toplam genişlik değişimidir; köşe, orta hatta (alar noktalarının ortası) göre tarafına göre X'te `±weight · value / 2` kayar. Orta hatta çok yakın köşelerde işaret yumuşakça sıfıra iner. |
| Dönüş (derece) | `tip_rotation` (`lateral_x`, pivot `subnasale`) | Köşe pivot etrafında X ekseninde `−weight · value` derece (sağ el kuralı) döner; yani **pozitif değer ucu yukarı (kranial) çevirir**. Pivot köşesi araç köşelerine girmez, sabit kalır. |

## Ölçüm noktaları (antropometrik tanım)

Zorunlu noktalar (`REQUIRED_LANDMARKS`): `glabella` (kaşlar arası en çıkık nokta), `nasion` (burun kökü, nazofrontal sütür), `rhinion` (kemik–kıkırdak birleşimi, sırtın alt ucu), `supratip` (uç üstü kırılma noktası), `pronasale` (burun ucunun en çıkık noktası), `columella` (burun ucu ile subnasale arası orta nokta), `subnasale` (kolümella–üst dudak birleşimi, pivot), `labrale_superius` (üst dudak kırmızısının üst sınırı, orta hat), `alar_left`/`alar_right` (kanat dış kenarının en yan noktası), `alar_crease_left`/`alar_crease_right` (kanat–yanak oluğu).

`glabella` ve `labrale_superius` burun noktaları değildir; nazofrontal ve nazolabiyal açı için gerekir.

## Ölçümler (`Measurements`)

| Alan | Tanım |
|---|---|
| `nose_length_mm` | `nasion`–`pronasale` uzaklığı |
| `tip_projection_mm` | `pronasale.z − subnasale.z` (+Z ileri) |
| `alar_width_mm` | `alar_left`–`alar_right` uzaklığı |
| `nasofrontal_angle_deg` | `nasion` köşeli `glabella`–`nasion`–`pronasale` açısı |
| `nasolabial_angle_deg` | `subnasale` köşeli `columella`–`subnasale`–`labrale_superius` açısı |
| `dorsal_deviation_mm` | `rhinion`un `nasion`–`pronasale` doğrusuna uzaklığı (≥ 0) |

Eksik nokta veya dejenere geometri `NaN` verir.

## Sürümleme

Alan, birim veya anlam değişikliği = yeni `schema_version` + `docs/adr/` altında ADR. `schema_version`'u bilinmeyen okuyucu dosyayı reddeder (`validate_against`). Şablon (`template_hash`) değişirse dosya geçersizdir ve yeniden üretilmelidir.

## Yoğunlaştırma (SER-16)

Rig, yoğunlaştırılmış mesh'e (`densify_nose`) taşınabilir; tüm yoğunlaştırma doğrusaldır (yoğun mesh = `U · v`, ilk N köşe korunur, yeni köşeler sonda; bkz. `docs/contracts/topology/README.md`).

- **Araçlar:** orijinal köşelerin ağırlıkları aynen kalır; yeni köşenin ağırlığı upsample ağırlıklarıyla kaynak ağırlıklarının enterpolasyonudur, ağırlığı > 0 olan yeni köşeler `vertices` listesine (sonda, artan sırada) eklenir. Bu yüzden öteleme araçlarında yoğun sonuç = `U ·` (orijinal sonuç) ve orijinal köşelerdeki etki orijinal rigle aynıdır. (`Centroid` pivotu yalnız yanal araçlarda kullanılır ve onlarda pivot etkisizdir.)
- **Ölçüm noktaları:** `SurfacePoint`, ebeveyn yüzün alt yüzlerinden noktayı içerene ve yeni barycentric'e taşınır; bölme doğrusal olduğu için konum değişmez (1e-12). Ölçümler orijinalle aynıdır.
- **`template_hash`:** yoğun şablona göre (`upsample(template)` köşeleri + yoğun yüzler, `template_hash` ile aynı FNV-1a 64 algoritması) yeniden hesaplanır; orijinal özet `DensifiedModel.base_hash` içinde durur. Yoğun rig `validate_against(FaceModel)` ile doğrulanamaz (yoğun `FaceModel` yok).
- Upsample satırları dosyada yoktur, kodda üretilir; dosya biçimi gerekirse sonraki sürüm + ADR.
