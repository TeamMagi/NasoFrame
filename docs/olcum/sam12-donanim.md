# SAM-12 donanım ölçümleri

İlk ölçüm 2026-12-14 günü Intel Core i7-12650H üzerinde Ubuntu 26.04 WSL'de alındı. `hardware_bench` sentetik görüntüleri şifreli geçici `FileStore` üzerinden gerçek `IngestStage` aşamasına verir. Her kipte aynı üç 1920×1080 RGB PNG işlenir. İlk koşu ısınma içindir, sonraki beş koşu rapora alınır.

```powershell
cargo run --locked --release -p naso-host --example hardware_bench -- --mode fast --iterations 5 --warmups 1
cargo run --locked --release -p naso-host --example hardware_bench -- --mode high --iterations 5 --warmups 1
```

| Kip | Aşama | En düşük / ortanca / en yüksek süre | Örneklenen en yüksek süreç RSS |
|---|---|---:|---:|
| Hızlı | Girdi alımı | 36,44 / 36,60 / 37,50 ms | 29,88 MiB |
| Yüksek | Girdi alımı | 35,85 / 36,93 / 37,73 ms | 29,88 MiB |

Süre, aşamanın çağrısını kapsar. RSS, süreç belleğinin aşama öncesinde, sırasında 20 ms aralıklarla ve döndükten hemen sonra örneklenen değeridir. Bu aşamada iki kip aynı çözümleme yolunu kullanır. Tablodaki süreler yalnızca sentetik girdi alımına aittir.

Tam matris için E1 masaüstü hattına model oturtma, doku ve GLB paketleme bağlandıktan sonra CPU, Intel UHD, RTX 4060 ve Mac mini M4 üzerinde aynı senaryo çalıştırılacak. GPU ölçümlerinde gerçekten kullanılan adaptör belirlenecek. Sonuçlar ürün planının §9.1 bölümünü kesinleştirecek ADR'ye aktarılacak. [Donanım ve kabul planı](../URUN_PLANI.md)
