# models

Model paketlerinin manifesti. Dosyaların kendisi Git dışında, sürümlü nesne depolamada tutulur.
Paket yapısı: `model_adi/surum/` → `.onnx`, giriş/çıkış şeması, ön işleme parametreleri, metrik raporu, model kartı (plan §6.5).

## YAPILACAK: FLAME 2023 Open dosyalarının eklenmesi (unutma!)

Kod şu an FLAME ile aynı yapıda **sentetik bir modelle** geliştiriliyor ve test ediliyor. Gerçek model gelince:

1. https://flame.is.tue.mpg.de adresinde kayıt olup lisansı kabul et, yalnız **FLAME2023Open.zip** indir (standart FLAME 2017/2019/2020/2023 ve doku modeli **indirilmez/kullanılmaz** — ticari kullanım yasak).
2. Zip'i `models/flame/` altına aç. Bu klasör Git dışında; **repoya commit'lenmez**.
3. `ml/` altındaki çevirme betiğiyle `flame2023_Open.pkl` → bizim ikili formatımıza çevir (Rust pickle okumaz).
4. SER-1 parite testini gerçek modelle çalıştır (Python referansı ↔ Rust yükleyici).
5. Paket içeriğini doğrula ve `docs/LISANS_KAYDI.md`'ye yaz: köşe sayısı (5023?), UV var mı, maskeler, landmark embedding, ifade tabanı. Doku/albedo dosyası çıkarsa kullanma.
6. Lisans metninin tarihli kopyasını `docs/lisanslar/` altına koy; ps-license@tue.mpg.de'den ticari kullanım teyidi al.
