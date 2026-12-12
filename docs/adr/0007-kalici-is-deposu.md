# 0007 — Kalıcı iş deposu (SAM-4)

Uygulama tarihi 2026-12-12. Önceki tasarım [ADR 0006](0006-yerel-api.md) içinde belgelenmiştir.

## Karar

- `naso-store`, SQLite şemasını `PRAGMA user_version` ile yönetir ve migration'ı bir işlem içinde uygular. Depo açıkken bir dosya kilidi ikinci kuyruk örneğini engeller. Bir işin başarılı durumu, sonuç JSON'u ve GLB aynı SQLite yazımında kaydedilir.
- Ürün planının izin verdiği uygulama düzeyinde şifreleme kullanılır. İş isteği, durum, iptal isteği, hata, geometri sonucu ve GLB yazılmadan önce XChaCha20-Poly1305 ile şifrelenir. SQLite yalnız rastgele iş kimliğini, giriş sırasını ve durum kodunu indeksler. Her şifreli kaydın bağlamına iş kimliği ve alan adı eklenir. [Ürün planı §4.2](../URUN_PLANI.md#42-aday-bileşenler-her-biri-eklenmeden-önce-yeniden-doğrulanacak)
- Her depo için 32 baytlık rastgele anahtar Windows Credential Manager veya macOS Keychain içinde tutulur. `com.nasoframe.jobs.v1` hizmetindeki kayıt, deponun gerçek dizin yolunun SHA-256 özetiyle bulunur. Mevcut veritabanının anahtarı bulunamazsa veya doğrulanamazsa açılış hata verir. Depo dizini taşınacaksa anahtar kaydının da taşınması gerekir. Yedekleme ve geri yükleme SAM-5 kapsamındadır.
- `naso-queue`, `naso-store` üzerinde çalışan `SqliteJobQueue` ile `JobQueue` ve `JobWorkSource` arayüzlerini uygular. Başarılı yazımdan sonra canlı ilerleme olayı yayımlanır. En çok 32 iş etkin olabilir ve terminal işler depoda saklanır. İstekler, sonuçlar ve GLB baytları ihtiyaç duyulduğunda okunur.
- Açılışta `running` kalan iş, kimliği ve FIFO sırası korunarak baştan işlenmek üzere `queued` olur. İptal isteği kaydedilmişse iş `cancelled` olur. Bu kurtarma tek SQLite işlemi içinde yapılır. Canlı ilerlemede ara olaylar bağlantı başına bellekte tutulur.
- Windows ve macOS'ta geliştirme sunucusu varsayılan olarak kalıcı kuyruğu açar. Linux ve WSL'deki geliştirme sunucusu bellek içi kuyruğu kullanır. Şifreli depoya yönelik sentetik testler doğrudan anahtar vererek aynı veri yolunu sınar. HTTP iş uçları depo hatasında `503` ve `Retry-After: 5` döndürür.

Çalıştırma ve depo konumları [yerel API kılavuzunda](../api/README.md) yer alır.
