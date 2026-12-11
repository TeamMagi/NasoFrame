# Yerel fotoğraf seti ve M1 eğitim provası

## Fotoğraf seti

`photo_manifest.py`, kişi başına bir klasör içeren yerel JPEG setini eğitim, doğrulama ve ayrılmış test olarak indeksler. Aynı kişinin tüm kareleri tek gruba girer. Araç JPEG imzasını ve dosya özetlerini kontrol eder, byte düzeyindeki kopyaları reddeder. Manifest, girdi köküne göre dosya yollarını içerir. `ml/data/` ve `data/` Git dışında tutulur.

```powershell
python -m ml.train.photo_manifest --root ml/data --out data/photo-pilot/manifest-v1.json
```

Araç yeniden çalıştırıldığında aynı girdiden aynı ayrımı üretir. Değişen veri seti için yeni çıktı adı kullanılır.

## M1 prototipi

`m1_fixture` mevcut Rust fit fikstürünü ve CPU çizicisini kullanır. 8 yapay kimlik ve 3 ayrı doğrulama kimliği için üçer görünüm üretir. RGB hafif prosedürel gölgelendirme içerir. Etiketler kamera uzayında yüzey normali, şablon UV’si ve ön plan maskesidir. Fikstür biçimi `NASOM1V1` başlığından sonra little-endian `u32` eğitim adedi, doğrulama adedi, yükseklik ve genişlik alanlarını, ardından piksel başına 9 little-endian `f32` kanalını içerir. Kanal sırası RGB, XYZ normal, UV ve maskedir.

Eğitim NumPy ve PyTorch kullanır. Dışa aktarma `onnx` ve karşılaştırma `onnxruntime` paketlerini de kullanır. Sınanan sürümler [lisans kaydında](../../docs/LISANS_KAYDI.md) bulunur.

```powershell
cargo run --locked -p naso-fit --example m1_fixture -- data/m1/synthetic-v1.bin
python -m ml.train.m1 --fixture data/m1/synthetic-v1.bin --out data/m1/smoke-v1.pt
python -m ml.export.m1 --checkpoint data/m1/smoke-v1.pt --fixture data/m1/synthetic-v1.bin --out data/m1/smoke-v1.onnx
python -m unittest discover -s ml/train/tests -v
```

ONNX girişi `rgb` adında `[1, 3, 48, 48]` boyutlu, `[0,1]` aralığında `float32` tensördür. `normal` kamera uzayındaki birim vektörü, `uv` şablon koordinatını, `confidence` ön plan olasılığını verir. Çıktılar sırasıyla 3, 2 ve 1 kanallıdır. Normal ve UV kayıpları yalnız ön plan piksellerinde hesaplanır.

Bu prototipte sentetik doğrulama kaybı 1,0583’ten 0,2853’e indi. Dokuz sentetik doğrulama karesinde PyTorch ve ONNX Runtime arasındaki en büyük mutlak çıktı farkı `5,1e-7` oldu.

Model ağırlıkları yalnızca sentetik veriden öğrenildi. Gerçek fotoğraflarda geometri doğruluğu ölçmek için şablona bağlı UV ve normal hedefleri gerekiyor. GOR-4’ün tam sentetik üretimi hedef FLAME 2023 Open şablonuna, GOR-6 ise o veriyle eğitim ve Rust çalışma zamanı entegrasyonuna bağlı.
