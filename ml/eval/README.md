# GOR-8 referans set değerlendirmesi ve metrikler

`ml.eval`, [ürün planındaki GOR-1 ve §5.6](../../docs/URUN_PLANI.md#56-ölçüm-altyapısı) için çevrimdışı Python API'sidir. Python 3.10+ ve `ml/facemodel` ile aynı NumPy bağımlılığını kullanır.

GOR-8, §6.5'teki her koşu sonunda otomatik referans raporu ve şampiyon/aday
kapısını ekler. Gerçek pipeline E2'de gelene kadar aşağıdaki prosedürel set uçtan
uca akışı doğrular. Gerçek pipeline kalitesi veya klinik doğruluk kanıtı değildir.

## CLI

Repo kökünden, mevcut Python ortamında çalıştırın:

```powershell
python -m ml.eval make-synthetic --out .eval-demo
python -m ml.eval --manifest .eval-demo/manifest.json --predictions .eval-demo/predictions --out .eval-demo/reports --group-key sex --group-key age_band
```

`make-synthetic`: `--cases 6 --participants 3 --seed 0 --perturb-mm 0.5`
varsayılanlarıyla referans NPZ, Rust okuyucusuna uygun `face.glb`, burun maskesi
ve `measurements.json` üretir. Tamamen prosedürel yüz benzeri elipsoid yaması ve
burun çıkıntısı kullanır; dış veri okumaz. Bozulma, bütün köşelerde +Z yönünde
`perturb_mm / 1000` metre öteleme; mm ölçümlerinde `perturb_mm` mutlak hatadır.
Açılar değişmez. Aynı tohum/vaka/katılımcı sayılarıyla farklı bozulmalar aynı
referans seti ve kimlikleri kullanır. Üretilen dosyaları Git'e eklemeyin.

Var olan tahminler için `--predictions` kökü altında her vaka ayrı klasördedir:

```text
predictions/<case_id>/
  face.glb                       # gerekli; köşe koordinatları metre
  measurements.json              # gerekli; unit: mm_deg, after_nose_refine
  report.json                    # isteğe bağlı pipeline çıktısı
  rig_dense.json                 # isteğe bağlı
  nose_vertex_mask.npy           # isteğe bağlı Boolean (N,)
  views/<view_id>/mask.npy        # referansta maske varsa gerekli Boolean (H,W)
  views/<view_id>/landmarks_px.npy # referansta landmark varsa gerekli (N,2)
```

Burun referans maskesi varsa tahminde de maske gerekir. Tahmin maskesi yoksa
yalnız aynı köşe sayısı ve aynı yüz indeksleri/sırası durumunda referans maskesi
yeniden kullanılır; bu durumda köşe semantiğinin de eşleşmesi gerekir. Farklı
topolojide ayrı tahmin maskesi zorunludur. Önceden hizalanmış, aynı birim ve
eksenlerdeki mesh'ler beklenir; koşucu kayıt/hizalama yapmaz. Referansta bulunan
ölçüm, maske veya landmark'ın tahminde eksik olması vakayı başarısız yapar.

Pipeline çağırmak için `--predictions` yerine `--pipeline-cmd` kullanın:

```powershell
python -m ml.eval --manifest .eval-demo/manifest.json --pipeline-cmd '"C:\NasoFrame\geometry_pipeline.exe"' --out .eval-demo/candidate --timeout-s 600
```

Komut `shlex` tırnak kurallarıyla argümanlara ayrılır. Özellikle Windows'ta
backslash içeren çalıştırılabilir dosya yollarını içte çift tırnak içine alın.
Komuta her vaka için `[input_dir, out_case_dir]` eklenir; `shell=False` kullanılır.
Çıktı, rapor klasörü altındaki yeni geçici klasörde üretilip okunur ve koşu sonunda
silinir. Eski tahminler pipeline hatasını örtemez. Zaman aşımı/başarısız süreç/
bozuk çıktı o vakayı başarısız yapar; diğer vakalar değerlendirilir. Alt sürecin
stdout/stderr çıktısı saklanmaz veya rapora girmez. Komutun kendisi, model sürümü
ve girdileri gece koşusunda sabitlenmelidir.

```powershell
python -m ml.eval --manifest .eval-demo/manifest.json --predictions .eval-demo/predictions --out .eval-demo/candidate --champion data/eval/champion/report.json --training-participants training-participants.txt --tracking-uri http://127.0.0.1:5000
```

Eğitim katılımcı dosyası UTF-8, satır başına anonim katılımcı kodudur; boş satırlar
atlanır. Referans kişilerle kesişim girdi hatasıdır. `--group-key` tekrarlanabilir.
Python API: `run_evaluation(manifest_path, predictions_dir, out_dir, *,
pipeline_cmd=None, champion_report=None, training_participants=None, timeout_s=600,
tracking_uri=None, group_keys=()) -> (report, exit_code)`.
Pipeline modunda ikinci argüman `None` olmalıdır. Girdi/beklenmeyen hata durumunda
ilk dönüş değeri Türkçe `error` mesajı içeren sözlüktür.

| Çıkış kodu | Anlam |
|---|---|
| 0 | Kalite kapısı geçti. |
| 1 | Kapı kaldı; vaka hataları dahil rapor yazıldı. |
| 2 | Girdi, manifest/referans verisi, kişi ayrımı veya şampiyon uyumluluğu hatası. |
| 3 | Beklenmeyen hata veya MLflow kayıt hatası. MLflow hatasında yerel raporlar korunur. |

## Rapor ve terfi

Her tamamlanan değerlendirme `report.json`, `report.md`, `report.html` yazar.
JSON `schema_version=1`, sıralı anahtarlar ve sonlu sayılar kullanır. `report_id`,
bu alan dışındaki kanonik içeriğin SHA-256 özetinin ilk 16 onaltılık karakteridir;
UTC üretim zamanı da özete dahildir. HTML tek dosyadır; CSS gömülüdür, dış kaynak
ve JavaScript içermez; dinamik metinler kaçışlanır. Markdown ve HTML'de özet,
kapı kontrolleri, şampiyon farkları, gruplar ve en kötü beş vaka yer alır.
Başarısız vakalar önce; diğer vakalar burun hatasına, yoksa yüz hatasına göre
sıralanır (mm). Özetler önce kişi içindeki vakaların, sonra kişilerin ortalamasını
alır; `count` katkıda bulunan kişi sayısıdır.

Raporlarda yalnız anonim kimlikler, grup etiketleri, durum ve skaler metrikler
bulunur. Mesh, koordinat, görüntü, kaynak yolu veya rıza belgesi eklenmez. Gerçek
setlerde `participant_id` manifestteki anonim koduyla korunur. Manifestteki
kimlikler/grup etiketleri anonim olmalıdır; serbest kişisel bilgi girmeyin.
Doğrudan `build_report` kullananlar hata mesajlarını da veriden arındırmalıdır.
Pipeline adı çağrılan yürütülebilir dosyanın adı (hazır tahminlerde `pipeline`),
sürüm bu CLI'da `unknown` olur. Kesin model/pipeline sürümü bilinen API
kullanımlarında `build_report` parametreleriyle kaydedilebilir.

Varsayılan kapı: başarısız vaka yok; yüz Chamfer ortalaması ≤2 mm, burun ≤1 mm.
Şampiyon varsa aynı veri sürümü/split/sentetik niteliği, vaka/katılımcı/grup
eşleşmesi aranır. Metrikler mevcut `gate` ile karşılaştırılır; regresyon toleransı
mm için 0.05, derece/piksel için 0.2, silüet IoU hatası için 0.005'tir. Burun
Chamfer hatası **kesin olarak azalmalıdır**; eşit aday geçmez. Python çağrılarında
özel kapı yapılandırması için `GateConfig` ile `gate` kullanılabilir.

Şampiyon raporunu örneğin **`data/eval/champion/report.json`** altında, Git dışında
tutun. Bu dosya, aynı referans sette önceki kabul edilmiş koşunun JSON raporudur.
İlk koşu şampiyonsuz mutlak eşiklerle bir başlangıç raporu oluşturur. Aday
geçtiğinde raporu inceleyip bu konuma **elle terfi ettirin**; koşucu şampiyonu
otomatik değiştirmez. Aday çıktısını ayrı klasöre yazın; şampiyon klasörünü
`--out` olarak kullanmayın. Koşu geçmişi için her çalıştırmaya ayrı çıktı klasörü
verin; aynı `--out` üç rapor dosyasını yeniler.

## İsteğe bağlı MLflow

`--tracking-uri` yoksa MLflow import edilmez ve gerekli değildir. Varsa mevcut
ML altyapısı kalıbıyla `nasoframe-gor8-eval` deneyine özet istatistikler, kapı
sonucu ve **yalnız report.json/md/html** yüklenir. Ham çıktılar eklenmez.
Mevcut ortamda `mlflow` paketi bulunmalı; yoksa anlaşılır hata ve kod 3 döner.
Yeni bağımlılık eklenmez. `ml.infra.mlflow_session` izinli HTTP(S) host denetimi,
izole MLflow ortamı ve sunucu üzerinden artifact aktarımı kontrolü kullanılır.
Varsayılan izinli host `127.0.0.1`; kurum içi sunucular için
`NASOFRAME_MLFLOW_ALLOWED_HOSTS` kullanılır. Artifact konumu `mlflow-artifacts:/`
olmalıdır. Bu kontroller tracking ayarını kaynak koda gömmeden uygular.

## Gece koşusu

Zamanlayıcı gerçek pipeline E2 sonrası `--pipeline-cmd` ile yeni tahmin
üretebilir; aşağıdaki örnekler önceden hazırlanmış tahminleri değerlendirir.
Zamanlayıcı hesabının Python ortamını ve repo çalışma dizinini sabitleyin.
Görevleri aşağıdaki örnekleri kendi yollarınıza uyarlayıp kendiniz kaydedin.

Windows'ta örneğin repo dışında `C:\NasoFrameTasks\eval-nightly.cmd`:

```bat
@echo off
cd /d C:\NasoFrame
C:\NasoFrame\.venv\Scripts\python.exe -m ml.eval --manifest data\eval\reference\manifest.json --predictions data\eval\predictions --out data\eval\nightly --champion data\eval\champion\report.json --training-participants training-participants.txt
exit /b %ERRORLEVEL%
```

Görev Zamanlayıcı kaydı (yerel saatle 02:00; komutun çıkış kodu görev sonucudur):

```powershell
schtasks /Create /TN "NasoFrame GOR8 Gece" /SC DAILY /ST 02:00 /TR "C:\NasoFrameTasks\eval-nightly.cmd"
```

Linux cron (sunucunun yerel saatine göre; her gece ayrı rapor ve günlük):

```cron
0 2 * * * cd /srv/NasoFrame && /srv/NasoFrame/.venv/bin/python -m ml.eval --manifest data/eval/reference/manifest.json --predictions data/eval/predictions --out data/eval/nightly/$(date +\%F) --champion data/eval/champion/report.json --training-participants training-participants.txt >> /var/log/nasoframe-eval.log 2>&1
```

## Metrik API'si

| Fonksiyon | Girdi ve çıktı |
|---|---|
| `point_to_surface_distances_mm` | Metre cinsinden her noktanın hedef mesh'teki en yakın üçgene işaretsiz uzaklığı (mm). |
| `surface_errors` | İki hizalanmış mesh'in üçgen yüzeylerinden deterministik, alan ağırlıklı örneklem alır. Her yön için karesiz ortalama nokta-yüzey mesafesini ve iki yönün ortalamasını (`chamfer_mm`) döndürür. Varsayılan örnek sayısı yön başına 4096'dır. |
| `nose_measurements`, `nose_measurement_errors` | Metre cinsinden adlandırılmış 3B landmark konumlarından burun sırtı uzunluğu, uç çıkıklığı, kanat genişliği ve iki açıyı hesaplar. Ölçümler ve mutlak hataları mm veya derecedir. Sırt uzunluğu `nasion`–`pronasale` doğrusal mesafesidir (`nose_length_mm`). |
| `silhouette_errors` | Bir görünüme ait aynı boyutlu ikili maskelerden `1 − IoU` hesaplar. İsteğe bağlı `(x0, y0, x1, y1)` burun penceresinin hatasını da verir. Üst sınırlar hariçtir. Her iki maske boşsa hata sıfırdır. |
| `landmark_reprojection_errors` | Aynı görünüm ve piksel ızgarasındaki eşleşen izdüşüm ve referans noktalarından Öklid hatasının ortalamasını, RMS'ini ve kullanılan nokta sayısını verir. Mesafeler tam görüntünün uzun kenarı 1024 px olacak şekilde ölçeklenir. İsteğe bağlı Boolean görünürlük maskesi ölçüm dışı noktaları belirtir. |

Yüz ve burun yüzeylerini ayrı ölçmek için `surface_errors` fonksiyonuna her iki mesh için ilgili üçgen listelerini verin. Örneğin `surface_errors(pred_vertices, pred_faces[pred_nose], ref_vertices, ref_faces[ref_nose])` burun bölgesini karşılaştırır. Sıfır alanlı üçgenler atlanır. Her iki yüzey de en az bir pozitif alanlı üçgen içermelidir.

Burun landmark tanımları [rig sözleşmesindeki ölçümleri](../../docs/contracts/rig/README.md#ölçümler-measurements) izler. Görüntü metrikleri her görünüm için ayrı çağrılır. İzdüşüm noktaları mevcut [kamera sözleşmesine](../../docs/adr/0002-kamera-ve-eksen-kurali.md) göre hazırlanır. Eksik veya geçersiz ölçüm girdileri `ValueError` ile bildirilir.

Örnekleme, IoU ve piksel ölçekleme kuralları bu kütüphanenin GOR-1 varsayımlarıdır. Referans set protokolü ve kalite eşikleri ürün planında ORT-4 kapsamındadır.

Sentetik testleri repo kökünden çalıştırın.

```powershell
python -m pytest ml/eval -q
python -m ruff check ml/eval
```
