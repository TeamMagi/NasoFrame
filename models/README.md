# models

Model paketlerinin manifesti. Dosyaların kendisi Git dışında, sürümlü nesne depolamada tutulur.
Paket yapısı: `model_adi/surum/` → `.onnx`, giriş/çıkış şeması, ön işleme parametreleri, metrik raporu, model kartı (plan §6.5).

## YAPILACAK: FLAME 2023 Open dosyalarının eklenmesi (unutma!)

Kod şu an FLAME ile aynı yapıda **sentetik bir modelle** geliştiriliyor ve test ediliyor. Gerçek model gelince:

> Not: `ml/facemodel/download_flame_open.ps1` betiği temiz oda (clean-room) indirme, `.nfm` dönüştürme, parite fikstürü üretimi ve Rust parite kontrollerini otomatikleştirir.

1. [x] (2026-12-10) https://flame.is.tue.mpg.de adresinde kayıt olup lisansı kabul et, yalnız **FLAME2023Open.zip** indir (standart FLAME 2017/2019/2020/2023 ve doku modeli **indirilmez/kullanılmaz** — ticari kullanım yasak).
2. [x] Zip'i `models/flame/` altına aç. Bu klasör Git dışında; **repoya commit'lenmez**.
3. [x] Çevir: `python ml/facemodel/flame_to_nfm.py models/flame/flame2023_Open.pkl --out models/flame/flame2023_open.nfm`
4. [x] Parite: `python ml/facemodel/make_parity_fixture.py models/flame/flame2023_open.nfm models/flame/flame2023_open_parity.json` ve `cargo test -p naso-facemodel --test parity` (< 1e-9 m).
5. [x] Paket içeriğini doğrula ve `docs/LISANS_KAYDI.md`'ye yaz: köşe sayısı (5023?), UV var mı, maskeler, landmark embedding, ifade tabanı. Doku/albedo dosyası çıkarsa kullanma.
6. [x] Lisans metninin tarihli kopyasını [docs/lisanslar/flame-2023-open-2026-12-12.txt](../docs/lisanslar/flame-2023-open-2026-12-12.txt) altına koy.
7. [ ] `ps-license@tue.mpg.de`'den ticari kullanım için yazılı teyit al.
8. [x] Topoloji (bölgeler, UV) ve rig'i gerçek modelde anatomik analizle üret; ölçümleri insan aralığında doğrula (`cargo run --release -p naso-facemodel --example flame_report`).
