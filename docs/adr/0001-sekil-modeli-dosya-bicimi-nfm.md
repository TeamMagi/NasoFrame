# 0001 — Şekil modeli dosya biçimi: `.nfm`

- Durum: önerildi
- Tarih: 2026-12-10
- Karar verenler: Serhat (SER-1)

## Bağlam

FLAME 2023 Open, Python `pickle` (`flame2023_Open.pkl`) olarak dağıtılıyor. Çalışma zamanında Python yok (plan §3.1). Rust'ta pickle okumak hem güvensiz (rastgele nesne kurulumu) hem kırılgan (chumpy/scipy nesneleri). Gerçek dosya henüz indirilmedi; kodun sentetik modelle geliştirilip test edilmesi gerekiyor.

## Karar

- Kendi basit ikili biçimimiz `.nfm`: `NASOFM01` sihirli baytı, uzunluk önekli JSON başlık (dizi adı, dtype, shape, offset), 8 bayta hizalı ham little-endian veri.
- Zorunlu diziler: `v_template`, `faces`, `shapedirs`, `exprdirs`, `posedirs`, `j_regressor`, `parents`, `weights`; isteğe bağlı landmark gömmesi. Başlıkta `source` ve `license` alanları.
- Çeviri yalnız çevrimdışı: `ml/facemodel/flame_to_nfm.py` (pkl → nfm). Rust yalnız `.nfm` okur (`naso_facemodel::FaceModel::load`), her alanı doğrular, bozuk dosyada panik yok.
- LBS doğruluğu: bağımsız numpy referansı (`ml/facemodel/lbs.py`) ile parite testi (< 1e-9 m).
- Sentetik model (`naso_facemodel::synthetic::tiny_model`) aynı yapıdadır; gerçek dosya gelince yalnız dosya değişir.

## Sonuçlar

- Rust tarafında pickle bağımlılığı yok; dosya biçimi küçük ve denetlenebilir.
- `.nfm` FLAME türevi veri taşıdığından lisans ve atıf yükümlülükleri (CC-BY-4.0) geçerlidir; FLAME verisi şifreli model paketine konmaz (bkz. `docs/LISANS_KAYDI.md` notları).
- Gerçek model dosyası Git dışında (`models/flame/`); yapılacaklar `models/README.md`.

## Değerlendirilen alternatifler

- `.npz` (zip + npy): Rust'ta zip ve npy ayrıştırıcı bağımlılığı gerekir.
- safetensors: uygun ama ek bağımlılık; JSON başlık + ham veri yaklaşımı aynı fikri bağımlılıksız sağlıyor.
- Rust'ta pickle okuma: güvenlik ve chumpy uyumluluğu nedeniyle reddedildi.
