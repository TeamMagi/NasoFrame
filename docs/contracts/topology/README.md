# Topoloji sözleşmesi (`schema_version: 1`)

Bu dizin, şablon yüz modelinin topolojisini (eksenler, bölgeler, UV bölmesi, referans köşeler) tanımlayan JSON sözleşmesini belgeler. Kod: `crates/facemodel/src/topology/`. Rust, WASM ve frontend aynı dosyayı okur.

## Durum

Gerçek FLAME 2023 Open **model dosyası** (`models/flame/flame2023_open.nfm`) repoda yok (Git dışı). Bu dizindeki `flame2023_open.topology.json`, o modelden üretilmiş gerçek sözleşmedir; `synthetic_tiny42.topology.json` ise `tiny_model(42)` için üretilmiş örnek fikstürdür.

Fikstürü yeniden üretmek için:

```
cargo run -p naso-facemodel --example write_topology -- docs/contracts/topology/synthetic_tiny42.topology.json
```

`tests/topology.rs` fikstürün bu çıktıyla birebir aynı olduğunu doğrular (determinizm).

## Gerçek model: FLAME 2023 Open

`flame2023_open.topology.json`, FLAME 2023 Open şablonundan (5023 köşe, 9976 yüz) `regions_from_geometry`, `cylindrical_uv_split` ve `TopologyFile::build` ile üretilmiştir. `scalp` bölgesi alın saç çizgisinden kafa tepesi, arka kafa ve şakaklar üzerinden ense hizasına iner; yüz, göz ve boyunla örtüşmez.

- **Lisans:** CC-BY-4.0. Atıf: Li, Bolkart, Black, Li, Romero, "Learning a model of facial shape and expression from 4D scans", SIGGRAPH Asia 2017; <https://flame.is.tue.mpg.de>.
- **Yeniden üretim:**

  ```
  cargo run --release -p naso-facemodel --example flame_report -- models/flame/flame2023_open.nfm --out <dizin>
  ```

  Ardından `<dizin>/topology.json` bu dizine `flame2023_open.topology.json` olarak kopyalanır.
- **Doğrulama:** `model.template_hash` (`632527ca26eb64ae`) modelin şablonunu doğrular; model değişirse dosya geçersizdir ve yeniden üretilmelidir. Model dosyasının kendisi repoda yoktur.
- `tests/flame_contracts.rs` dosyayı her zaman okur; model varsa `validate_against` ve aynı içeriğin yeniden üretildiğini (determinizm) denetler.

## Eksen kuralı

Birim **metre**. Sağ el sistemi: **+Y yukarı, +Z ileri (yüzün baktığı yön), +X kişinin solu**. `check_axes` şunları doğrular: burun ucu en büyük z değerlerinin ilk %2'sinde, çene burun ucunun altında, sol göz x > sağ göz x, kafa yüksekliği 0.1–0.4 m.

## Alanlar

| Alan | Anlam |
|---|---|
| `schema_version` | Her zaman `1`. |
| `model.source` | Modelin kaynağı (`.nfm` başlığı). |
| `model.vertex_count` / `face_count` | Şablon köşe `N` ve yüz `F` sayısı. |
| `model.template_hash` | Şablonun FNV-1a 64 özeti (16 hane küçük harf hex). Girdi: `v_template` f64 little-endian baytları (köşe sırasıyla), ardından `faces` u32 little-endian baytları. |
| `axes` | `{up:"+Y", forward:"+Z", left:"+X", unit:"m"}`. |
| `regions` | Bölge adı → artan sıralı, tekrarsız köşe indeksleri (`< N`). Adlar: `nose`, `lips`, `left_eye`, `right_eye`, `scalp`, `face`, `neck`. Kurallar: `nose ⊆ face`, `left_eye` ve `right_eye` ayrık. |
| `uv.method` | `cylindrical-v0`: Y ekseni etrafında silindirik projeksiyon, dikiş kafanın arkasında (−Z). `u = atan2(x, z)/(2π) + 0.5` (yüz önü u≈0.5), `v = 1 − normalize(y)` (glTF: v aşağı). |
| `uv.split_vertex_count` | Dikiş bölmesinden sonraki köşe sayısı `M ≥ N`. |
| `uv.source_vertex` | Uzunluk `M`. `i < N` için `i`; dikiş kopyaları için kaynak şablon köşesi. |
| `uv.uv` | Uzunluk `M`, her biri `[u, v]`, hepsi `[0,1]` içinde. Hiçbir üçgende `|Δu| > 0.5` yoktur. |
| `uv.faces` | Uzunluk `F`, bölünmüş köşe indeksleriyle üçgenler (yüz sırası şablonla aynı). |
| `reference_vertices` | `nose_tip`, `chin`, `left_eye`, `right_eye` şablon köşe indeksleri. |

## Köşe sırası kuralı (kutsal)

- Bölünmüş mesh'in **ilk N köşesi** şablonla aynı sırada ve aynı konumdadır; dikiş kopyaları **sona** eklenir.
- Frontend köşeleri **asla yeniden sıralamaz veya birleştirmez**. `mergeVertices` (Three.js vb.) **yasaktır**; indeksli geometri olduğu gibi kullanılır.
- Deformasyon, N şablon köşesi için hesaplanır; bölünmüş köşe `j` için konum `deformed[source_vertex[j]]` olarak alınır. Bu eşleme sözleşmedir.
- GLB'ye yazılan bölünmüş mesh'te köşe sırası ve UV korunur (testle doğrulanır).

## Sürümleme

Alan, birim veya anlam değişikliği = yeni `schema_version` + `docs/adr/` altında ADR. `schema_version`'u bilinmeyen okuyucu dosyayı reddeder (`validate_against`). Şablon (`template_hash`) değişirse dosya geçersizdir ve yeniden üretilmelidir.

## Yoğunlaştırma (SER-16)

Burun bölgesi yerel olarak yoğunlaştırılabilir (`naso_facemodel::densify::densify_nose`, alt bölümleme: `naso_mesh::subdivide_region`).

- **İlke: doğrusal.** Yeni köşeler orijinal köşelerin sabit doğrusal birleşimidir; yoğun mesh = `U · v` (`U` seyrek "upsample" matrisi, satır ağırlık toplamı 1). Parametrik model (FLAME) orijinal `N` köşede değerlendirilir, sonra `U` uygulanır; fit ve rig orijinal uzayda kalır.
- **Köşe sırası kutsaldır:** yoğun meshin **ilk N köşesi** orijinalle aynı sıra ve konumdadır (`U`'nun ilk N satırı birim); yeni köşeler **sona** eklenir. Hiçbir köşe yeniden sıralanmaz veya silinmez.
- Yoğunlaşan yüzler: `nose` bölgesi + 1 halka. Seçili yüzler 1→4; bölge sınırında T-birleşimi olmasın diye komşu yüzler 1→2 / 1→3 geçiş üçgenlemesiyle bölünür (kırmızı-yeşil). Kapalı mesh kapalı kalır.
- Bölgeler: yeni köşenin tüm kaynak köşeleri bir bölgedeyse köşe o bölgeye girer.
- **Upsample satırlarının taşınması:** şimdilik dosyada tutulmaz, kodda deterministik üretilir (`densify_nose`, aynı girdi → aynı sonuç). Dosya biçimi gerekirse sonraki `schema_version` + ADR ile eklenir; v1 dosyaları değişmez.
