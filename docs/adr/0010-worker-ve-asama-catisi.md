# 0010 — Worker, aşama çatısı ve GPU semaforu (SAM-6)

- Durum: önerildi
- Tarih: 2026-12-12
- Karar verenler: Samet (SAM-6)

## Bağlam

Plan SAM-6 süreç içi kuyruk ve worker ister: zaman aşımı, iptal, yeniden deneme, yedek zinciri, GPU semaforu; kabul ölçütü sahte aşamalarla zincir testleridir. Kuyruk ([ADR 0006](0006-yerel-api.md), [ADR 0007](0007-kalici-is-deposu.md)) ve senkron `Stage` sözleşmesi ([ADR 0005](0005-sozlesmeler-v0.md)) hazırdı.

## Karar

1. **Katmanlar.** `naso-worker` yalnız `contracts` ve `queue`'ya bağlıdır; `naso-api`'ye bağlı değildir. GPU semaforu `naso-queue`'dadır. `PackagedOutput` `contracts`'a taşındı: paketleme aşaması üretir, worker kuyruğa teslim eder.
2. **Hat.** `Pipeline`, `Ingest < Perceive < Fit < Refine < Texture < Package` sırasında kesin artan adımlardır; son adım `Package` olmak zorundadır. Her adımda asıl aşama, sıralı yedekler ve bir `StepPolicy` bulunur; yanlış kurulum çalışmadan önce reddedilir.
3. **Deneme.** Her deneme kendi `CancelToken`'ını alır; kuyruğun iş belirteci aşamaya verilmez, çünkü zaman aşımı belirteci kalıcı olarak durdurur ve yedeğe geçilemezdi. Aşama `spawn_blocking` içinde, panik yakalanarak koşar. Başarısız denemenin çıktısı `Artifacts`'a karışmaz; önceki aşamaların çıktıları yedeğe aynen geçer.
4. **Süreler.** Her deneme için aşama süresi (varsayılan 5 dk, GPU beklemesi hariç) ve iş için toplam süre (varsayılan 20 dk, beklemeler dahil). Durdurma işbirliklidir. `stop_grace` (5 sn) içinde dönmeyen aşama terk edilir: iş hemen sonlandırılır, yineleme ve yedek denenmez, GPU izni aşama dönene kadar tutulur.
5. **Yineleme ve yedek.**

   | Aşamanın sonucu | Aynı gerçekleme yinelenir | Yedeğe geçilir |
   | --- | --- | --- |
   | `ModelUnavailable`, `GpuUnavailable`, `Timeout`, `Internal` | yalnız `retryable` ise | evet |
   | Girdi ve diğer kodlar (`NoFace`, `InvalidInput`, `MissingView`, …) | hayır | hayır |
   | Panik | hayır | evet |
   | Aşama süresi doldu, aşama `stop_grace` içinde döndü | hayır | evet |
   | Aşama terk edildi ya da iş süresi doldu | hayır | hayır |

   Aynı gerçekleme en çok `max_attempts` kez (varsayılan 2) denenir.
6. **Sonlandırma.** Kuyruk sonucu kabul etmezse iş `failed` (`internal`) olur; yalnız depo hatasında `retryable`. Kullanıcı iptali `cancelled` olur ve kapanışla çakışırsa öncelik alır. Uygulama kapanırken çalışan iş `failed` (`internal`, `retryable`) olur; alınmamış işler `queued` kalır. `cancelled` seçilmedi, çünkü kullanıcı iptal istemedi. Süreç çökerse ADR 0007'deki kurtarma geçerlidir.
7. **Eşzamanlılık.** Bir worker aynı anda tek iş yürütür. `needs_gpu` aşamaları ortak `GpuSemaphore`'dan izin alır (varsayılan 1); izin beklerken iptal, kapanış ve iş süresi gözlenir.

## Sonuçlar

- Aşama sahipleri (SER, GOR, SAM) uzun işlerde `ctx.cancel().check()` çağırmalı. Çağırmayan aşama terk edilse de iş parçacığını ve GPU iznini tutar; kalıcı çözüm süreci yeniden başlatmaktır. Tokio kapanırken bloklayan iş parçacıklarını beklediğinden ürün kabuğu `shutdown_timeout` kullanmalı.
- Panik mesajı varsayılan panik kancasıyla stderr'e yazılır; aşamalar panik mesajına hasta verisi koymamalı. Worker panik yükünü loglamaz.
- Süreci çökerten bir girdi kalıcı kuyrukta her açılışta yeniden denenir; iş başına deneme sayacı yok.
- Varsayılan süreler ölçüme dayanmıyor; SAM-12 donanım ölçümlerinden sonra ayarlanmalı.
- Model yükleme ve ısınma bu görevde yok (SAM-7).
- `naso-api-dev` hâlâ kendi sahte koşucusunu (`FakeRunner`) kullanır, çünkü `api` → `worker` bağımlılığı yoktur. Worker'lı birleştirme masaüstü kabuğunda (SAM-9) yapılacak.

## Değerlendirilen alternatifler

- Aşamaya kuyruğun belirtecini vermek: zaman aşımından sonra yedek denenemezdi.
- Aşamayı ayrı süreçte koşmak: gerçekten sonlandırılabilirdi, ancak çıktıların süreçler arası taşınmasını gerektirir; şimdilik gereksiz.
- Yalnız `retryable` bayrağıyla yinelemek: girdi hataları aynı girdiyle boşuna yinelenirdi.
- Kapanışta işi `running` bırakıp kurtarmaya güvenmek: bellek içi kuyrukta iş kaybolur.
