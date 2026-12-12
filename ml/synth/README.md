# GOR-4 — Sentetik veri hattı v1

Yalnız sentetik geometri, prosedürel cilt ve ortam ışığı kullanarak RGB ve yoğun
geometri etiketleri üretir. CPU üzerinde NumPy, SciPy ve Pillow kullanır;
Blender veya yeni bağımlılık gerektirmez. API sözleşmesi: [SPEC.md](SPEC.md).

## Kullanım

Repo kökünde geliştirme modelini ve topolojisini oluşturun:

```powershell
cargo run -p naso-facemodel --example write_synthetic -- data/synth-model/tiny42.nfm
cargo run -p naso-facemodel --example write_topology -- data/synth-model/tiny42.topology.json
python -m ml.synth.pipeline --nfm data/synth-model/tiny42.nfm --topology data/synth-model/tiny42.topology.json --store data/synth --samples 64 --seed 42 --width 256 --height 256 --verify --m1-fixture data/synth-m1.bin
```

Gerçek FLAME 2023 Open varlıkları geldiğinde `--nfm` ve `--topology` yollarını
aynı sözleşmeyle hazırlanmış dosyalara yöneltin. Kamera, parametre hedefini
değerlendirilmiş ve burun çeşitliliği uygulanmış ağın kutu merkezine göre yorumlar;
modelin dünya orijini kadrajı değiştirmez. Son CLI satırı yayımlanan sürüm yoludur.
`--verify` bu sürümün yapılandırmasını, envanterini ve bütün dosya özetlerini denetler.

İsteğe bağlı CC0 Radiance RGBE ortamları `--hdr x.hdr y.hdr` ile verilir
(`--hdr` tekrarlanabilir). Örneklerin yarısı (tek sayıda aşağı yuvarlanır), tek
indekslerde bu listeden rastgele seçilen HDR'nin SH katsayılarını kullanır.
Diğer örneklerde prosedürel SH kullanılır. Doku ve ışık için `sh_seed`den ayrı
deterministik rastgelelik akışları türetilir.

```python
from pathlib import Path
from ml.synth import SynthConfig, generate_dataset, verify_dataset
from ml.synth.pipeline import export_m1_fixture

config = SynthConfig(
    nfm_path=Path("data/synth-model/tiny42.nfm"),
    topology_path=Path("data/synth-model/tiny42.topology.json"),
)
snapshot = generate_dataset(Path("data/synth"), config)
manifest = verify_dataset(snapshot, config)
export_m1_fixture(snapshot, Path("data/synth-m1.bin"))
```

`SynthConfig` ayrıca `tex_size=512` ve `val_modulus=5` alır. Sıfır tabanlı
`index % val_modulus == 0` örnekleri doğrulamaya ayrılır (64 örnekte 51 eğitim,
13 doğrulama). Her satırın `source` değeri `synthetic`, `consent_ref` değeri `null`dur.
M1 dışa aktarımı her iki bölmede de en az bir örnek ve her karede ön plan ister.

## Çıktı düzeni

```text
<store>/<version>/
  manifest.json
  samples.jsonl
  frames/synthetic-00000/
    rgb.jpg
    labels.npz
  ...
```

`manifest.json` model/topoloji kimliği, boyut, tohum, bölme sayıları ve alfabetik
`files` listesinde SHA-256 ile bayt uzunluklarını tutar. `config` alanında doku
boyutu, bölme modülü, NFM/topoloji dosyalarının SHA-256 özetleri ve HDR
adları/özetleri bulunur. Girdi dosyalarının mutlak yolları kaydedilmez.
`samples.jsonl` örnek parametrelerini, kamerayı, ışığı, landmark koordinatları ve
görünürlüğünü, çıktı yollarını ve özetlerini taşır. Kameranın arkasındaki geçersiz
landmark koordinatları JSON'da `null`, görünürlükleri `false` olur.

`labels.npz` sabit sırada `cam_normal` (H×W×3), `uv` (H×W×2), `depth` (H×W,
metre), `mask` (H×W, uint8 {0,1}) ve `region_seg` (H×W, uint8) içerir. İlk üçü
float32'dir. Arka plan etiketleri sıfırdır. Bölge kimlikleri topoloji bölge
adlarının alfabetik sırasındaki indeks + 1'dir. Kamera eksenleri sağ/aşağı/ileri;
kameraya dönük ön yüz normalinin z bileşeni negatiftir. SH gölgelendirmesi dünya
normallerini ve roughness kontrollü hafif Blinn–Phong speküleri kullanır.
Perspektif siluetlerinde görünür bir yüzey normalinin z bileşeni pozitif olabilir;
normaller geometriden geldiği gibi korunur. SPEC'in testi ön planda çoğunlukla
negatif z bekler; bütün pikseller için negatif z garantisi verilmez.

RGB ve yoğun haritalar aynı radyal bozulmadan geçer; maske ve bölgeler nearest,
diğerleri bilinear örneklenir. Siluette UV/derinlik, bozulmuş kapsama ağırlığına
bölünerek sıfır arka planın etkisinden arındırılır, normaller yeniden birimlenir.
Landmark görünürlüğü görüntü sınırını, maskeyi ve `z <= depth + 0.002 m` koşulunu
birlikte denetler. Piksel merkezi `(col+0.5,row+0.5)`tir.

`NASOM1V1` dosyasında başlık little-endian eğitim/doğrulama adedi, yükseklik ve
genişliği taşır. Önce eğitim, ardından doğrulama kareleri gelir; piksel başına
9 little-endian float32 kanal RGB [0,1], XYZ normal, UV, maske sırasındadır.
[M1 okuyucusuyla](../train/m1.py) uyumluluk test edilir.

## Determinizm ve doğrulama

Her örnek `sample_generator(seed, index)` akışını kullanır. Kanonik JSON
`sort_keys=True`, `separators=(",", ":")`, son satır sonu ve sonlu değerlerle yazılır.
Sürüm, `version` alanı olmayan manifestin bu baytlarının SHA-256 özetidir.
NPZ sıkıştırmasız ZIP, sabit üye sırası ve `1980-01-01 00:00:00` zamanını kullanır.
RGB, ISP'nin ilk JPEG kodlamasının baytlarıdır; çözülmüş RGB yeniden kodlanmaz.
Bayt döndüren ISP yardımcısının mevcut `camera.apply_phone_isp` ile piksel ve
rastgelelik akışı eşitliği sınanır.

Aynı girdiler ve yapılandırma aynı NumPy/SciPy/Pillow ortamında aynı sürümü ve
baytları üretir. Farklı kitaplık sürümlerinde bayt eşitliği garanti edilmez.
Üretim aynı depodaki geçici dizinde tamamlanır, sonra atomik rename ile yayımlanır;
var olan sürüm tekrar kullanılmadan önce doğrulanır. Doğrulama dosyaları yeniden
render etmez; kayıtlı içerik özetlerini, kanonik veriyi ve verilen girdi
yapılandırmasını karşılaştırır. Değişmiş, eksik veya fazladan dosya `ValueError` verir.

```powershell
python -m pytest ml/synth -q
python -m ruff check ml/synth
```

Testler `tiny42.nfm` fikstürü ve geçici topoloji kullanır; yerel fotoğraf veya
geliştirme verisi klasörlerine bağımlı değildir.

## GOR-5: v2, aksesuarlar ve shard üretimi

V2, [SPEC_V2.md](SPEC_V2.md) sözleşmesini uygular. API'de
`SynthConfig(..., version=2, workers=8, shard_size=1000)`, CLI'da
`--synth-version 2` (eşdeğeri `--version-v 2`) seçilir. Varsayılanlar
`version=1`, `workers=1`, `shard_size=1000`dir. V1'in çıktı biçimi ve baytları
korunur; işçi sayısı ve shard boyutu v1 çıktısını etkilemez. Tiny42 geliştirme
modeli/topolojisi, varsayılan boyut/doku, 64 örnek ve seed 42 için v1 sürümü:
`1738dc70acd6df629ed81f2ea9484a2f0c0f30afa09e120450d116bd31a8f3bc`.

Sahneler prosedürel saç kabuğu/tel dokusu, gözlük çerçevesi ve saydam cam,
şapka/bere/bant, kaş/kirpik dokusu ve kıyafet içerir. Nokta/alan ışıkları,
kamera konumunda flaş ve gölgeler; prosedürel arka plan, pozlama/renk,
hareket bulanıklığı ve 2B örtücüler örneklenir. Kamera pitch aralığı
[-50°, 25°], yaw aralığı [-95°, 95°]dir; yaklaşık %25 bazal görünüm üretilir.
`samples.jsonl`, v1 alanlarına ek olarak `params.pitch_deg`, `params.yaw_deg`,
`params.blur_sigma_px`, `params.exposure_gain`, `accessories`, `lighting.lights`,
`lighting.flash`, `lighting.params` ve `augment` alanlarını taşır. Landmarklar
değerlendirilmiş yüzün referans noktalarından hesaplanır.

`labels.npz`, v1 kanallarına `seg` ve `occlusion` ekler; ikisi de H×W uint8'dir.
`seg` sınıfları kök manifestin `seg_classes` listesinde aynı sırada bulunur:

| Kimlik | Sınıf | İçerik |
|---|---|---|
| 0 | background | Arka plan |
| 1 | skin | Diğer yüz/cilt pikselleri |
| 2 | nose | Burun |
| 3 | lips | Dudaklar |
| 4 | eye | Sol/sağ göz |
| 5 | eyebrow | Kaş UV maskesi (kirpikler yalnızca RGB dokuya boyanır) |
| 6 | hair | Saç |
| 7 | ear | Topolojide varsa sol/sağ kulak |
| 8 | glasses | Çerçeve ve cam |
| 9 | clothing | Kıyafet |
| 10 | occluder | Şapka/baş aksesuarları ve 2B örtücü; M2 eğitiminde ignore |

`occlusion = face_raw_mask & ~face_visible`: aksesuar ve 2B örtücülerden sonra
görünmeyen yüz pikselleri 1'dir. Bu piksellerde `mask`, normal, UV, derinlik
ve `region_seg` sıfırlanır. Saç alfası < 0.35 ise piksel elenir. Cam alfası
≤ 0.5 olduğunda arkasındaki yüz etiketleri korunur; > 0.5 olduğunda yüz
örtülmüş sayılır. Her iki durumda cam `seg=8`dir. Landmark görünürlüğü sahne
derinliği ve 2B örtücülerle sınanır. Geometri haritaları RGB ile aynı radyal
bozulmayı izler; radyal bozulmada kadraj dışı köşeler RGB'de prosedürel
arka plan dolgusuyla (`border_mode="nearest"`) doldurulurken geometri/etiket
haritaları 0 kalır. Hareket bulanıklığı yalnız RGB'ye uygulanır.

```text
<store>/<version>/
  manifest.json
  samples.jsonl
  shards/
    s0000/
      shard_manifest.json
      synthetic-000000/{rgb.jpg, labels.npz}
      ...
    s0001/
      shard_manifest.json
      ...
```

Örnek kimlikleri en az altı hanelidir. Shard manifestlerinin `files` listeleri,
köke göre dosya yollarını, SHA-256 ve bayt uzunluklarını tutar. Kök manifest
`schema_version=2`, `generator="nasoframe.gor5.synth.v2"`, `shard_size`,
`shards` özetleri (`shard_id`, `path`, `sample_count`, `sha256`, `bytes`) ve
`samples_sha256` içerir. Mevcut eğitim okuyucusuyla uyum için kök `files`
alanında yalnız `samples.jsonl` ve shard manifestleri listelenir; görüntü/etiket
envanteri burada tekrarlanmaz. `verify_dataset` tüm shard manifestlerini,
dosya özetlerini, örnek dizinini, bölmeleri ve eksik/fazladan dosyaları denetler.
`ml.train.synth_dataset.load_synth_snapshot` v2'yi mevcut API ile okur.
`export_m1_fixture`, ek kanalları dışa katmadan aynı 9 M1 kanalını üretir.

Her shard bir `ProcessPoolExecutor` görevidir. Windows spawn için işçi modül
düzeyindedir; yollar, yapılandırma, shard indeksi ve önceden hesaplanmış SH
`environments` öbekleri taşınır, model işçide yüklenir.
Ana süreç shard sonuçlarını indeks sırasıyla birleştirir. Her örneğin akışı
`sample_generator(seed, index)`, doku/ışık/aksesuar/saç alt akışları ise örneğin
`sh_seed` değerinden türetilir. İşçi sayısı manifeste girmez: aynı ortamda
`workers=1` ve `workers=2` aynı sürümü ve bütün dosyalarda aynı baytları üretir.
Shard boyutu düzeni değiştirdiğinden sürümü değiştirir. Kanonik JSON,
ilk JPEG baytları ve atomik yayın v1 yardımcılarını kullanır; v2 `labels.npz`
dosyaları sabit `1980-01-01 00:00:00` zaman damgasıyla `ZIP_DEFLATED`
(`compresslevel=1`) sıkıştırması kullanır (v1 `ZIP_STORED` kalır).

100 bin örnek için, 8 işçi ve 100 shard ile:

```powershell
python -m ml.synth.pipeline --nfm data/synth-model/tiny42.nfm --topology data/synth-model/tiny42.topology.json --store data/synth-v2 --samples 100000 --seed 1 --synth-version 2 --workers 8 --shard-size 1000 --verify --resume-dir data/synth-v2-resume
```

300 bin örnek için `--samples 300000` kullanın (300 shard). Aynı anda en fazla
`min(workers, shard_sayısı)` üretim görevi çalışır. İsteğe bağlı `--resume-dir`
(API'de `generate_dataset(..., resume_dir=...)`) verilirse tamamlanmış shard'lar
`shard_manifest.json` özetleri ve `sXXXX.jsonl` satırlarıyla doğrulanıp atlanır,
yarım kalan shard'lar temizlenip yalnızca eksikler üretilir; çıkan sürüm özeti ve
baytları kesintisiz koşuyla birebir aynıdır.

### Ölçülen hız

Ölçüm komutu (256×256 görüntü, 512×512 doku):

```powershell
python -m ml.synth.pipeline --nfm data/synth-model/tiny42.nfm --topology data/synth-model/tiny42.topology.json --store C:/Users/user/AppData/Local/Temp/synthv2 --samples 200 --seed 1 --synth-version 2 --workers 8
```

12 Aralık 2026 ölçümü: **200 örnek / 65,29 saniye = 3,06 örnek/sn**.
Süre, CLI başlangıcından atomik yayının tamamlanmasına kadar duvar saatidir.
Ortam: Windows, 16 mantıksal CPU, Python 3.11.8, NumPy 1.26.4,
SciPy 1.15.3, Pillow 12.1.1; sentetik tiny42 modeli.
Not: Bu `200 örnek / 65,29 s` tiny42 ölçümü, `b7c1197` commit'indeki NumPy
rasterizer vektörleştirmesi, ayrılabilir Gauss-Legendre HDRI projeksiyonu ve
`ZIP_DEFLATED` NPZ sıkıştırmasından **önce** kaydedilmiştir.

Varsayılan `shard_size=1000` nedeniyle bu komut yalnız **bir shard** oluşturur;
`workers=8` verilse de üretim tek işçide gerçekleşir. Bu hızın doğrusal
uzatımıyla, paralel hızlanma varsaymadan **100 bin ≈ 9,1 saat,
300 bin ≈ 27,2 saat** tahmin edilir. Yukarıdaki büyük üretim komutu 100–300
shard ile sekiz işçiyi kullanabilir; paralel hızlanma bu ölçümde sınanmadığından
bu komut için daha kısa bir süre garantisi verilmez. SPEC'teki 16 çekirdek için
0,3–0,6 saat hedefi bu ölçümün sonucu değildir. Gerçek FLAME üçgen sayısı,
disk ve CPU yükü süreyi değiştirir.

## Lisans ve sınırlar

FLAME doku uzayı kullanılmaz; cilt dokusu bütünüyle prosedüreldir. Gerçek model
için yalnız lisansı onaylanmış FLAME 2023 Open girdileri kullanılmalıdır.
İsteğe bağlı HDRI'ler CC0 olmalı; 16 adet Poly Haven CC0 HDRI'yi indirip
SHA-256 manifestiyle kaydetmek için `ml/synth/download_hdri_cc0.ps1`
betiği kullanılabilir. Kaynak ve lisans kanıtları kullanımdan önce
[lisans kaydına](../../docs/LISANS_KAYDI.md) girilmelidir. Dosya adı ve özeti
manifeste girer; CLI lisansı dosyadan otomatik doğrulamaz. Test HDR'si sentetiktir.

V1'de saç, gözlük ve aksesuar yoktur; v2 bunları GOR-5 kapsamında ekler. Rasterizer
yakın düzlemi kesen üçgenleri kırpmak yerine eler. NumPy CPU çizicisinin süresi
üçgen sayısıyla artar; küçük geliştirme modelinin ölçümü gerçek FLAME hızını
temsil etmez. Bu veri hattı gerçek fotoğraftaki geometri doğruluğunu kanıtlamaz.
