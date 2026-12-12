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

## Lisans ve sınırlar

FLAME doku uzayı kullanılmaz; cilt dokusu bütünüyle prosedüreldir. Gerçek model
için yalnız lisansı onaylanmış FLAME 2023 Open girdileri kullanılmalıdır.
İsteğe bağlı HDRI'ler CC0 olmalı; kaynak ve lisans kanıtları kullanımdan önce
[lisans kaydına](../../docs/LISANS_KAYDI.md) girilmelidir. Dosya adı ve özeti
manifeste girer; CLI lisansı dosyadan otomatik doğrulamaz. Test HDR'si sentetiktir.

v1'de saç, gözlük ve aksesuar yoktur; bunlar GOR-5 kapsamındadır. Rasterizer
yakın düzlemi kesen üçgenleri kırpmak yerine eler. NumPy CPU çizicisinin süresi
üçgen sayısıyla artar; küçük geliştirme modelinin ölçümü gerçek FLAME hızını
temsil etmez. Bu veri hattı gerçek fotoğraftaki geometri doğruluğunu kanıtlamaz.
