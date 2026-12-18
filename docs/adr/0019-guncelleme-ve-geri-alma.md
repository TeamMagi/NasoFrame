# ADR 0019 — İmzalı güncelleme, model geri alma ve onaylı çökme bildirimi

Durum önerildi. Görev SAM-17.

Güncelleme ve çökme bildirimi, ürün çalışırken hasta verisine dokunmaz. Masaüstü yalnız derlemede verilen HTTPS adresine ve imza anahtarlarına bağlanır. `NASO_UPDATE_BASE_URL` verilmezse ya da `https` değilse güncelleme menüsü hiç kurulmaz. Uygulama paketi imzası `NASO_UPDATE_PUBLIC_KEY` ile `tauri-plugin-updater` tarafından, model paketi imzası `NASO_MODEL_PUBLIC_KEY` ile `naso-license` tarafından doğrulanır.

**Kanallar.** `stable` ve `beta` kanalı vardır; `UpdateChannel` sözleşmesi `contracts/update.rs` içindedir (`UPDATE_SCHEMA_VERSION` 1). Sunucu yalnız mevcut sürümden kesinlikle yeni bir uygulama sürümü sunar. Sürüm numarası geri alınmaz; önceki çalışan içerik yeni bir sürüm numarasıyla yeniden yayımlanır. Kararlı kanalda ön sürüm numarası kabul edilmez.

**Güncelleme sunucusu** (`crates/update-server`) salt okunur bir katalogdur: 64 KiB'a kadar bir JSON kataloğu ve yayın dizinindeki imzalı model dosyaları. Ağda bir HTTPS vekilinin arkasında çalışır. Yollar: `/v1/app/{kanal}/{hedef}/{mimari}/{sürüm}` (Windows x86_64 ve macOS aarch64), `/v1/models/{kanal}`, `/models/{ad}/{sürüm}/{dosya}` ve `/v1/crashes`. Model dosyaları bağlantı izlemez, bilinen dosya adlarıyla ve en çok 512 MiB ile sınırlıdır. Her yanıt `no-store` ve `nosniff` taşır.

**Model paketi güncellemesi** (`ModelUpdateCache`). Yüz bulucu ile landmark modeli birbirine bağlı olduğundan çift olarak kurulur. Çift, iki Ed25519 imzası, ONNX özeti ve algılama sözleşmesi doğrulanmadan etkinleşmez ve etkinleştirme tek bir durum dosyası yazımıyla olur. Yarım indirme ya da bozuk paket etkin çifti bozmaz. Sürüm düşürmek ve paketlenmiş sürümün altına inmek reddedilir. Bir önceki çift saklanır; geri alma onu güncel anahtarlarla yeniden doğrular. Geri alınan çift tekrar kurulmaz, yoksa güncelleme geri alma ile sonsuz döngüye girer. Açık oturumlar uygulama yeniden başlayana kadar eski modeli kullanır.

**Yerel kayıt ve çökme bildirimi** (`UpdateJournal`). Süreç başında `running.json` işareti yazılır, temiz kapanışta silinir. Açılışta işaret duruyorsa önceki oturum beklenmedik kapanmıştır ve bekleyen bildirim kaydedilir. `updates.log` en çok 32 KiB'dır; yalnız yedi sabit olay adı yazar (başlangıç, güncelleme bulundu, uygulama kuruldu, modeller hazırlandı, geri alındı, güncelleme başarısız, bildirim gönderildi). Serbest metin, yol, kullanıcı ya da hasta verisi yazılmaz. Bildirim, kullanıcı menüden açıkça onayladığında gönderilir ve yalnız `schema_version`, `app_version`, `platform` alanlarını taşır (en çok 1 KiB). Sunucu bildirimi saklamaz; yalnız platformu ve sürümün ana, ikincil, yama numaralarını günlüğe yazar.

**Açık kalanlar.**
- Uygulama paketinin kendisi için sürüm geri alma yoktur; geri dönüş, önceki içeriğin yeni numarayla yayımlanmasıdır. Model çiftinin geri alması testle doğrulanmıştır.
- Üretim imza anahtarlarının üretilmesi, Windows ve macOS'ta gerçek bir güncelleme paketiyle uçtan uca kurulum ve güncelleme sunucusunun HTTPS vekiliyle yayına alınması yapılmadı.
- Çökme bildirimi sunucuda kalıcı saklanmıyor; saklama ve inceleme süreci ürün kararıdır.
- Sunucuya yazma ucu yoktur; katalog ve model dosyalarının yayımlanması dağıtım operatörünün işidir.
