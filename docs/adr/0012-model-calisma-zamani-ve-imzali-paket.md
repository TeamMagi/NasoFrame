# 0012 — Model çalışma zamanı ve imzalı model paketi (SAM-7)

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Samet (SAM-7)

## Bağlam

Plan SAM-7 `ort` sarmalayıcısı ve model paketi yükleyicisi ister: manifest, sürüm, imza, ısınma; CUDA / DirectML / CoreML / CPU. Kabul ölçütü örnek bir ONNX modelinin üç platformda çalışmasıdır. Manifest sözleşmesi ([ADR 0005](0005-sozlesmeler-v0.md)) imzayı ayrı `manifest.sig` dosyasında ve zorunlu tutar; Görkem'in dışa aktarımı (`ml/export/package.py`) imzasız paket üretir.

## Karar

1. **ONNX Runtime çalışma anında yüklenir** (`ort` `load-dynamic`). Derleme sırasında ikili indirilmez; Microsoft'un resmî 1.31.0 sürümü sürüm ve SHA-256 sabitlenerek kullanılır. İndirmeli yol (`download-binaries`) izin listesinde olmayan bir lisans (CDLA-Permissive-2.0, derleme bağımlılığı) getiriyor ve üçüncü taraf CDN'e dayanıyordu. Kitaplık varsayılan adla aranmaz: Windows'un `System32` dizininde eski bir `onnxruntime.dll` vardır.
2. **İmza.** Ed25519; imzalanan `nasoframe/model-manifest/v1\0` öneki ve `manifest.json` baytlarıdır. İmza doğrulanmadan JSON ayrıştırılmaz. Model dosyasının boyutu ve SHA-256'sı manifestle eşleşmeli; oturum doğrulanan baytlardan açılır. Doğrulama ve imzalama `naso-license`'ta, imzalama aracı `naso-model-sign`'dadır.
3. **Sağlayıcı seçimi.** `Auto` kullanılabilen GPU sağlayıcısını dener, olmazsa CPU'ya geçer; açıkça istenen GPU sağlayıcısı kurulamazsa hata verilir. Kurulan GPU sağlayıcısının desteklemediği düğümler CPU'da koşar (ORT varsayılanı). Bunu kapatmak (`session.disable_cpu_ep_fallback`) gerçek modellerin çoğunda oturum kurulumunu reddettirirdi. CoreML macOS'ta açıktır. CUDA ve DirectML cargo özellikleri, kitaplıklarının lisansı ekipçe onaylanana dek varsayılan kapalıdır ([lisans kaydı](../LISANS_KAYDI.md)).
4. **API.** `ort` tipleri crate dışına sızmaz; aşamalar kendi tensör tipimizle çalışır. Hatalar worker'ın yineleme ve yedek kurallarına uygun `ErrorCode`'lara çevrilir ([ADR 0010](0010-worker-ve-asama-catisi.md)).

## Sonuçlar

- Geliştiricinin model testlerini koşması için ONNX Runtime 1.31.0'ı indirip `ORT_DYLIB_PATH` ile göstermesi gerekir; yoksa o testler atlanır. CI üç platformda indirip zorunlu koşar (`inference` işi).
- Kurulum paketi (SAM-9) resmî kitaplığı, `LICENSE` ve `ThirdPartyNotices.txt` ile birlikte taşımalı ve yolunu uygulamaya vermeli. SHA-256 sabitlemesi şu an yalnız CI'da; yükleyici 1.31 ve üstü her sürümü kabul eder, bu yüzden kurulum doğrulanmış dosyayı paketlemeli.
- Üretim imza anahtarı henüz üretilmedi: anahtar çevrimdışı saklanmalı, açık anahtar uygulamaya gömülmeli (SAM-9). Görkem'in paketleri yayımlanmadan önce `naso-model-sign` ile imzalanır.
- Paket şifreleme (SAM-18) bu görevde yok; `encrypted: true` paketler reddedilir.

## Değerlendirilen alternatifler

- `download-binaries`: kurulum gerektirmez, ama lisans istisnası ve derleme sırasında üçüncü taraf indirmesi ister.
- ONNX Runtime'ı statik bağlamak: her geliştirici ve CI için kaynak derlemesi gerekir.
- İmzayı yalnız `package.json` üzerinde tutmak: sözleşme imzayı manifest için istiyor; model dosyasının özeti zaten manifestte.
