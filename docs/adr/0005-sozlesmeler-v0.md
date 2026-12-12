# 0005 — Sözleşmeler v0

- Durum: önerildi — ORT-2 atölyesinde onaylanacak
- Tarih: 2026-12-10
- Karar verenler: Samet (SAM-2)

## Bağlam

NasoFrame bileşenleri arasında taşınan veriler ve hata bilgileri için ortak, sürümlenebilir sözleşmeler gerekir. Sözleşmeler Rust tarafında `crates/contracts` içinde tanımlanır; örnek JSON fikstürleri `docs/contracts/` altında tutulur.

## Karar

1. Stage, senkron ve object-safe bir trait olacaktır. Veriler, tip anahtarlı `Artifacts` ile taşınır. Stage kendi çıktısını döndürür; worker bu çıktıyı yalnız başarı durumunda birleştirir. İptal ve zaman aşımı, işbirlikli `CancelToken` ile yürütülür.
2. İç hata (`StageError`; `detail` yalnızca log içindir) ile arayüze gönderilen `ErrorInfo` ayrı tiplerdir; böylece hassas ayrıntılar arayüze sızmaz.
3. Her üst düzey JSON sözleşmesinde `schema_version: u32` bulunur ve değeri `1`'dir. `validate()` bilinmeyen sürümü ve sonlu olmayan (NaN, sonsuz) sayıları reddeder; JSON bunları taşıyamadığı için üreten taraf yazmadan önce `validate()` çağırır.
4. TypeScript tipleri, yalnızca geliştirme bağımlılığı olan `ts-rs` ile `cargo test` sırasında `crates/contracts/bindings/` altına üretilir. Web ve mobile bu tipleri buradan tüketir; CI güncelliği denetler.
5. `GeometryResult`, GLB köşelerinden rig köşelerine eşlemeyi taşır.
6. Açı işaretleri sağ el kuralını izler: `yaw+` yüzü kişinin soluna, `pitch+` aşağıya, `roll+` başı sağ omuza döndürür. `left_profile` için `yaw ≈ -90°`'dir.
7. Model paketi imzası ayrı `manifest.sig` dosyasında tutulur.
8. Rig ve topoloji tipleri şimdilik `facemodel` içinde kalır; bu tipler için yalnız TypeScript üretimi eklenir.
9. `ErrorCode`, yerel API'nin (SAM-3) 404 ve 409 yanıtlarının gövdesi için `not_found` ve `conflict` kodlarını da taşır (v0 içinde, 2026-12-12'de eklendi). Web tarafında `ErrorCode` üzerinde kapsamlı kontrol yapan kodun yeni üyeleri de karşılaması gerekir.

### Açık maddeler — ORT-2 atölyesinde karara bağlanacak

- Rig/topoloji veri tiplerinin `contracts`'a taşınıp taşınmaması: [MIMARI.md](../MIMARI.md)'ye göre `nose` ile `facemodel` aynı katmandadır ve `nose`, `facemodel`'a bağımlı olamaz; `facemodel::rig::apply` ile nose araçlarının yinelenmesi riski vardır.
- Simetri düzeltme aracı (plan §5.5) yüzde ile uygulanır; rig'deki birim şu an yalnız mm ve derece.
- `facemodel` ölçümlerindeki `NaN` değerinin JSON'da `null` yazılması ve `f64` olarak geri okunamaması (Serhat'a bildirilecek).
- Ölçek kaynağına derinlik sensörü seçeneğinin eklenmesi (SAD-17).
- MediaPipe landmark'larının FLAME yüzeyine eşlenmesinin sahibi.

## Sonuçlar

Bu kararlar aşama arayüzlerini, hata gizliliğini ve JSON sürümlemesini ortaklaştırır. TypeScript bağları Rust tiplerinden üretilir ve CI tarafından doğrulanır. Rig/topoloji tiplerinin sahipliği ile listelenen açık maddeler ORT-2 atölyesinde kesinleştirilecektir.

## Değerlendirilen alternatifler

- Async trait: reddedildi; ek bağımlılık gerektirir, aşamalar CPU/GPU ağırlıklıdır.
- JSON Schema'dan TypeScript üretimi: reddedildi; ek bir npm aracı gerektirir.
