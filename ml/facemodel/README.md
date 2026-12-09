# ml/facemodel — `.nfm` referansı

Bu klasör, Rust tarafındaki `crates/facemodel` (`naso-facemodel`) yükleyicisi ve
LBS değerlendiricisi için **çevrimdışı Python referansıdır**. Ürün çalışma
zamanında Python yoktur; buradaki kod yalnız model çevirme ve parite testi
fikstürü üretmek için kullanılır.

| Dosya | İçerik |
|---|---|
| `nfm.py` | `.nfm` ikili biçimini okuyucu/yazıcı (numpy) |
| `lbs.py` | FLAME/SMPL standardı LBS'nin bağımsız numpy uygulaması |
| `flame_to_nfm.py` | `flame2023_Open.pkl` → `.nfm` çevirici (gerçek dosya gerekir) |
| `make_parity_fixture.py` | Bir `.nfm`den Rust parite testi için JSON fikstür üretir |

Numpy dışında bağımlılık yoktur. `flame_to_nfm.py` yalnız gerçek FLAME paketi
geldiğinde çalışır; paket chumpy/scipy nesneleri içeriyorsa bu iki paket de
gerekir (çevirme anında, ürün çalışma zamanında değil).

## `.nfm` biçimi

Little-endian:

```
[0..8)            magic b"NASOFM01"
[8..12)           u32 json_len
[12..12+json_len) UTF-8 JSON başlık
...               sıfır dolgu; veri bölümü 8 bayta hizalı başlar
sonra             dizilerin ham baytları
```

Başlık: `{"format_version":1, "source":"<str>", "license":"<str>",
"arrays":{"<ad>":{"dtype":"f32"|"f64"|"u32"|"i32","shape":[...],
"offset":<veri bölümü başından bayt>,"nbytes":<n>}}}`

Zorunlu diziler (N köşe, F yüz, J eklem, S şekil, E ifade, P = 9·(J−1)):

- `v_template` [N,3]
- `faces` u32 [F,3]
- `shapedirs` [N,3,S]
- `exprdirs` [N,3,E]
- `posedirs` [N,3,P]
- `j_regressor` [J,N] (yoğun)
- `parents` i32 [J] (kök −1, `parents[i] < i`)
- `weights` [N,J]

İsteğe bağlı: `lmk_faces_idx` u32 [L], `lmk_bary_coords` [L,3].

## FLAME 2023 Open gelince yapılacaklar

`models/README.md` → "YAPILACAK" bölümü geçerlidir. Özet:

1. FLAME 2023 Open paketini `models/flame/` altına aç (Git dışı, commit'lenmez).
2. Çevir:
   ```bash
   python ml/facemodel/flame_to_nfm.py models/flame/flame2023_Open.pkl \
       --out models/flame/flame2023_open.nfm
   ```
3. Parite fikstürünü üret ve Rust testini gerçek modelle çalıştır:
   ```bash
   python ml/facemodel/make_parity_fixture.py models/flame/flame2023_open.nfm \
       crates/facemodel/tests/fixtures/flame_parity.json
   ```
   (Gerçek model fikstürü repoya girmez; yalnız sentetik `tiny42` fikstürü
   commit'lenir.)
4. Paket içeriğini (köşe sayısı, ifade tabanı, landmark gömme, UV/maske) doğrula
   ve `docs/LISANS_KAYDI.md`'ye işle; lisans metnini `docs/lisanslar/` altına koy.

## Parite fikstürü (sentetik)

```bash
cargo run -p naso-facemodel --example write_synthetic -- crates/facemodel/tests/fixtures/tiny42.nfm
python ml/facemodel/make_parity_fixture.py crates/facemodel/tests/fixtures/tiny42.nfm \
    crates/facemodel/tests/fixtures/tiny42_parity.json
```

`tests/parity.rs` bu iki dosyayı okur; her parametre setinde köşe ve eklem
farkı 1e-9 m'nin altında olmalıdır. Sentetik model deterministiktir: aynı tohum
aynı `.nfm` baytlarını üretir.
