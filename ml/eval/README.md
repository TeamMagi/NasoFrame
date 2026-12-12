# Değerlendirme metrikleri

`ml.eval`, [ürün planındaki GOR-1 ve §5.6](../../docs/URUN_PLANI.md#56-ölçüm-altyapısı) için çevrimdışı Python API'sidir. Python 3.10+ ve `ml/facemodel` ile aynı NumPy bağımlılığını kullanır.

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
python -m unittest discover -s ml/eval/tests -v
```
